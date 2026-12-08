use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{oneshot, Mutex, RwLock};
use tokio::task::JoinHandle;

use crate::error::{AppError, Result};
use crate::services::ZeroTierService;

pub const ONLINE_THRESHOLD_MS: u64 = 3 * 60 * 1000;
const LAST_SEEN_FILE_NAME: &str = "last_seen.json";

const POLL_INTERVAL: Duration = Duration::from_secs(30);
const MIN_REFRESH_INTERVAL_MS: u64 = 5_000;
const PERSIST_INTERVAL_MS: u64 = 60_000;
const MAX_FUTURE_SKEW_MS: u64 = 24 * 60 * 60 * 1000;
const FILE_VERSION: u32 = 1;

#[derive(Debug, Default, Serialize, Deserialize)]
struct LastSeenFile {
    version: u32,
    nodes: HashMap<String, u64>,
}

#[derive(Default)]
struct Inner {
    nodes: HashMap<String, u64>,
    self_address: Option<String>,
    dirty: bool,
    last_poll_ms: u64,
    last_persist_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberLastSeen {
    pub last_seen: Option<u64>,
    pub online: bool,
}

#[derive(Clone)]
pub struct LastSeenService {
    zerotier: ZeroTierService,
    path: Arc<PathBuf>,
    inner: Arc<RwLock<Inner>>,
    poll_lock: Arc<Mutex<()>>,
    persist_lock: Arc<Mutex<()>>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn last_seen_path_for_config(config_path: &Path) -> PathBuf {
    match config_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(LAST_SEEN_FILE_NAME),
        _ => PathBuf::from(LAST_SEEN_FILE_NAME),
    }
}

fn is_node_id(id: &str) -> bool {
    id.len() == 10 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn json_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_f64().filter(|f| *f > 0.0).map(|f| f as u64))
}

fn extract_peer_last_receive(peers: &Value, now: u64) -> Vec<(String, u64)> {
    let Some(peers) = peers.as_array() else {
        return Vec::new();
    };

    peers
        .iter()
        .filter_map(|peer| {
            let address = peer.get("address")?.as_str()?.to_ascii_lowercase();
            if !is_node_id(&address) {
                return None;
            }
            let latest = peer
                .get("paths")?
                .as_array()?
                .iter()
                .filter_map(|path| path.get("lastReceive").and_then(json_u64))
                .filter(|ts| *ts > 0 && *ts <= now.saturating_add(MAX_FUTURE_SKEW_MS))
                .max()?;
            Some((address, latest))
        })
        .collect()
}

fn merge_observations(nodes: &mut HashMap<String, u64>, observations: Vec<(String, u64)>) -> bool {
    let mut changed = false;
    for (id, ts) in observations {
        let entry = nodes.entry(id).or_insert(0);
        if ts > *entry {
            *entry = ts;
            changed = true;
        }
    }
    changed
}

fn load_file(path: &Path) -> HashMap<String, u64> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(e) => {
            tracing::warn!("Failed to read {}: {}", path.display(), e);
            return HashMap::new();
        }
    };

    match serde_json::from_str::<LastSeenFile>(&content) {
        Ok(file) => file
            .nodes
            .into_iter()
            .filter(|(id, ts)| is_node_id(id) && *ts > 0)
            .map(|(id, ts)| (id.to_ascii_lowercase(), ts))
            .collect(),
        Err(e) => {
            tracing::warn!("Ignoring malformed {}: {}", path.display(), e);
            HashMap::new()
        }
    }
}

fn write_file_atomically(path: &Path, content: &str) -> Result<()> {
    let mut tmp_path = path.as_os_str().to_os_string();
    tmp_path.push(".tmp");

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let result = (|| {
        {
            let mut file = options.open(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp_path, path)
    })();

    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AppError::IoError(e));
    }
    Ok(())
}

impl LastSeenService {
    pub fn new(zerotier: ZeroTierService, path: PathBuf) -> Self {
        let nodes = load_file(&path);
        tracing::info!(
            "Last seen cache: {} ({} nodes)",
            path.display(),
            nodes.len()
        );

        Self {
            zerotier,
            path: Arc::new(path),
            inner: Arc::new(RwLock::new(Inner {
                nodes,
                ..Inner::default()
            })),
            poll_lock: Arc::new(Mutex::new(())),
            persist_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn spawn_poller(&self, mut shutdown: oneshot::Receiver<()>) -> JoinHandle<()> {
        let service = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(POLL_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown => break,
                    _ = async {
                        ticker.tick().await;
                        service.refresh().await;
                    } => {}
                }
                service.persist(false).await;
            }
        })
    }

    pub async fn refresh(&self) {
        let Ok(_guard) = self.poll_lock.try_lock() else {
            return;
        };

        let needs_self_address = {
            let inner = self.inner.read().await;
            if now_ms().saturating_sub(inner.last_poll_ms) < MIN_REFRESH_INTERVAL_MS {
                return;
            }
            inner.self_address.is_none()
        };

        let self_address_request = async {
            if !needs_self_address {
                return None;
            }
            match self.zerotier.get_json("/status").await {
                Ok(status) => status
                    .get("address")
                    .and_then(Value::as_str)
                    .map(str::to_ascii_lowercase)
                    .filter(|a| is_node_id(a)),
                Err(e) => {
                    tracing::debug!("Last seen: failed to query /status: {}", e);
                    None
                }
            }
        };

        let (self_address, peers) =
            tokio::join!(self_address_request, self.zerotier.get_json("/peer"));
        let now = now_ms();
        let observations = match peers {
            Ok(peers) => Some(extract_peer_last_receive(&peers, now)),
            Err(e) => {
                tracing::debug!("Last seen: failed to query /peer: {}", e);
                None
            }
        };

        let mut inner = self.inner.write().await;
        inner.last_poll_ms = now;
        if self_address.is_some() {
            inner.self_address = self_address;
        }
        if let Some(observations) = observations {
            if merge_observations(&mut inner.nodes, observations) {
                inner.dirty = true;
            }
        }
    }

    pub async fn persist(&self, force: bool) {
        let _guard = self.persist_lock.lock().await;
        let snapshot = {
            let mut inner = self.inner.write().await;
            let now = now_ms();
            if !inner.dirty
                || (!force && now.saturating_sub(inner.last_persist_ms) < PERSIST_INTERVAL_MS)
            {
                return;
            }
            inner.dirty = false;
            inner.last_persist_ms = now;
            LastSeenFile {
                version: FILE_VERSION,
                nodes: inner.nodes.clone(),
            }
        };

        let path = Arc::clone(&self.path);
        let result = tokio::task::spawn_blocking(move || {
            let content = serde_json::to_string_pretty(&snapshot)?;
            write_file_atomically(&path, &content)
        })
        .await;
        match result {
            Ok(Ok(())) => return,
            Ok(Err(e)) => tracing::warn!("Failed to write {}: {}", self.path.display(), e),
            Err(e) => tracing::warn!("Last seen cache write task failed: {}", e),
        }
        self.inner.write().await.dirty = true;
    }

    pub async fn lookup(&self, member_ids: &[String], now: u64) -> HashMap<String, MemberLastSeen> {
        let inner = self.inner.read().await;
        member_ids
            .iter()
            .map(|id| {
                let id = id.to_ascii_lowercase();
                let info = if inner.self_address.as_deref() == Some(id.as_str()) {
                    MemberLastSeen {
                        last_seen: Some(now),
                        online: true,
                    }
                } else {
                    let last_seen = inner.nodes.get(&id).copied();
                    MemberLastSeen {
                        last_seen,
                        online: last_seen
                            .is_some_and(|ts| now.saturating_sub(ts) <= ONLINE_THRESHOLD_MS),
                    }
                };
                (id, info)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ZeroTierConfig;
    use serde_json::json;

    fn test_service(path: PathBuf) -> LastSeenService {
        LastSeenService::new(
            ZeroTierService::new(ZeroTierConfig {
                auth_token: "token".to_string(),
                auth_token_file: None,
                address: "http://127.0.0.1:1".to_string(),
            }),
            path,
        )
    }

    fn temp_path(suffix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "ztvrui_test_last_seen_{}_{}_{}.json",
            suffix,
            std::process::id(),
            now_ms()
        ))
    }

    #[test]
    fn extracts_latest_last_receive_per_peer() {
        let now = 1_765_000_000_000;
        let peers = json!([
            {
                "address": "ABCDEF0123",
                "paths": [
                    { "lastReceive": now - 5_000, "active": true },
                    { "lastReceive": now - 1_000, "active": false }
                ]
            },
            { "address": "1111111111", "paths": [] },
            { "address": "2222222222" },
            { "address": "not-a-node", "paths": [{ "lastReceive": now }] },
            { "address": "3333333333", "paths": [{ "lastReceive": now + MAX_FUTURE_SKEW_MS + 1 }] },
            { "address": "4444444444", "paths": [{ "lastReceive": 0 }] }
        ]);

        assert_eq!(
            extract_peer_last_receive(&peers, now),
            vec![("abcdef0123".to_string(), now - 1_000)]
        );
        assert!(extract_peer_last_receive(&json!({"error": "x"}), now).is_empty());
    }

    #[test]
    fn merge_keeps_newest_timestamp() {
        let mut nodes = HashMap::from([("abcdef0123".to_string(), 200)]);
        assert!(!merge_observations(
            &mut nodes,
            vec![("abcdef0123".to_string(), 100)]
        ));
        assert!(merge_observations(
            &mut nodes,
            vec![
                ("abcdef0123".to_string(), 300),
                ("1234567890".to_string(), 50)
            ]
        ));
        assert_eq!(nodes["abcdef0123"], 300);
        assert_eq!(nodes["1234567890"], 50);
    }

    #[test]
    fn cache_file_lives_next_to_config() {
        assert_eq!(
            last_seen_path_for_config(Path::new("/etc/ztvrui/config.json")),
            PathBuf::from("/etc/ztvrui/last_seen.json")
        );
        assert_eq!(
            last_seen_path_for_config(Path::new("config.json")),
            PathBuf::from("last_seen.json")
        );
    }

    #[tokio::test]
    async fn persists_and_reloads_cache_and_reports_status() {
        let path = temp_path("roundtrip");
        let now = now_ms();
        let service = test_service(path.clone());
        {
            let mut inner = service.inner.write().await;
            merge_observations(
                &mut inner.nodes,
                vec![
                    ("abcdef0123".to_string(), now - 1_000),
                    ("1234567890".to_string(), now - ONLINE_THRESHOLD_MS - 1),
                ],
            );
            inner.dirty = true;
        }
        service.persist(true).await;

        let reloaded = test_service(path.clone());
        let ids = vec![
            "ABCDEF0123".to_string(),
            "1234567890".to_string(),
            "ffffffffff".to_string(),
        ];
        let result = reloaded.lookup(&ids, now).await;
        assert_eq!(
            result["abcdef0123"],
            MemberLastSeen {
                last_seen: Some(now - 1_000),
                online: true
            }
        );
        assert_eq!(
            result["1234567890"],
            MemberLastSeen {
                last_seen: Some(now - ONLINE_THRESHOLD_MS - 1),
                online: false
            }
        );
        assert_eq!(
            result["ffffffffff"],
            MemberLastSeen {
                last_seen: None,
                online: false
            }
        );

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn reports_controller_as_online_without_peer_observation() {
        let service = test_service(temp_path("self_address"));
        service.inner.write().await.self_address = Some("abcdef0123".to_string());

        let now = now_ms();
        let result = service.lookup(&["ABCDEF0123".to_string()], now).await;
        assert_eq!(
            result["abcdef0123"],
            MemberLastSeen {
                last_seen: Some(now),
                online: true,
            }
        );
    }

    #[test]
    fn malformed_cache_file_is_ignored() {
        let path = temp_path("malformed");
        std::fs::write(&path, "{not json").unwrap();
        assert!(load_file(&path).is_empty());
        let _ = std::fs::remove_file(path);
    }
}
