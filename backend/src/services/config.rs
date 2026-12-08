use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use arc_swap::ArcSwap;
use bcrypt::{hash, verify, DEFAULT_COST};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::error::{AppError, Result};
use crate::models::AppConfig;
use crate::platform::resolve_auth_token;
use crate::utils::constant_time_eq;

const MIN_PASSWORD_BYTES: usize = 6;
const MAX_BCRYPT_PASSWORD_BYTES: usize = 72;
const MAX_USERNAME_CHARS: usize = 64;

#[derive(Clone)]
pub struct ConfigService {
    config: Arc<ArcSwap<AppConfig>>,
    config_path: PathBuf,
    write_lock: Arc<Mutex<()>>,
    auth_token_from_file: bool,
}

impl ConfigService {
    pub fn new(config_path: PathBuf) -> Result<Self> {
        let mut config: AppConfig = read_config(&config_path)?;

        let (auth_token, auth_token_from_file) = resolve_auth_token(&config.zerotier)?;
        config.zerotier.auth_token = auth_token;

        validate_config(&config)?;

        Ok(Self {
            config: Arc::new(ArcSwap::new(Arc::new(config))),
            config_path,
            write_lock: Arc::new(Mutex::new(())),
            auth_token_from_file,
        })
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn get_config(&self) -> Arc<AppConfig> {
        self.config.load_full()
    }

    /// Verify both username and password without blocking the async runtime.
    pub async fn verify_user(&self, username: &str, password: &str) -> Result<bool> {
        let config = self.get_config();
        let expected_username = config.info.username.clone();
        let expected_hash = config.info.password.clone();
        let provided_username = username.to_string();
        let provided_password = password.to_string();

        tokio::task::spawn_blocking(move || {
            let username_ok =
                constant_time_eq(provided_username.as_bytes(), expected_username.as_bytes());
            let password_ok = verify_password_constant_time(&provided_password, &expected_hash);
            username_ok && password_ok
        })
        .await
        .map_err(|_| AppError::InternalServerError("Credential verification failed".to_string()))
    }

    /// Verify only the current administrator password without blocking the async runtime.
    pub async fn verify_current_password(&self, password: &str) -> Result<bool> {
        let expected_hash = self.get_config().info.password.clone();
        let provided_password = password.to_string();

        tokio::task::spawn_blocking(move || {
            verify_password_constant_time(&provided_password, &expected_hash)
        })
        .await
        .map_err(|_| AppError::InternalServerError("Password verification failed".to_string()))
    }

    /// Verify an API key in constant time across all configured keys.
    pub fn verify_api_key(&self, api_key: &str) -> bool {
        if api_key.is_empty() {
            return false;
        }

        let config = self.get_config();
        let mut matched = false;
        for configured_key in &config.api_keys {
            if !configured_key.is_empty() {
                matched |= constant_time_eq(configured_key.as_bytes(), api_key.as_bytes());
            }
        }
        matched
    }

    /// Validate, hash, and atomically persist updated administrator credentials.
    /// Returns the new bcrypt password hash on success.
    pub async fn update_user_info(&self, username: &str, password: &str) -> Result<String> {
        let username = validate_username(username)?;
        validate_password(password)?;

        let _guard = self.write_lock.lock().await;

        let password_owned = password.to_string();
        let new_password_hash = tokio::task::spawn_blocking(move || hash_password(&password_owned))
            .await
            .map_err(|_| AppError::InternalServerError("Failed to hash password".to_string()))??;

        let mut config = (*self.get_config()).clone();
        config.info.username = username.to_string();
        config.info.password = new_password_hash.clone();

        let config_json = if self.auth_token_from_file {
            let mut on_disk = config.clone();
            on_disk.zerotier.auth_token = String::new();
            serde_json::to_string_pretty(&on_disk)?
        } else {
            serde_json::to_string_pretty(&config)?
        };
        let config_path = self.config_path.clone();

        tokio::task::spawn_blocking(move || write_config_atomically(&config_path, &config_json))
            .await
            .map_err(|_| {
                AppError::InternalServerError("Failed to write config file".to_string())
            })??;

        self.config.store(Arc::new(config));
        Ok(new_password_hash)
    }
}

pub fn reset_credentials_in_file(
    config_path: &Path,
    username: Option<&str>,
    password: &str,
) -> Result<String> {
    let username = username.map(validate_username).transpose()?;
    validate_password(password)?;

    let mut config: Value = read_config(config_path)?;
    let info = config
        .get_mut("info")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| AppError::ConfigError("Configuration 'info' must be an object".into()))?;

    let new_password_hash = hash_password(password)?;
    info.insert("password".into(), Value::String(new_password_hash.clone()));
    if let Some(username) = username {
        info.insert("username".into(), Value::String(username.to_string()));
    }

    write_config_atomically(config_path, &serde_json::to_string_pretty(&config)?)?;
    Ok(new_password_hash)
}

fn read_config<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let content = fs::read_to_string(path).map_err(|e| {
        AppError::ConfigError(format!(
            "Failed to read config file {}: {e}",
            path.display()
        ))
    })?;
    serde_json::from_str(&content).map_err(|e| {
        AppError::ConfigError(format!(
            "Failed to parse config file {}: {e}",
            path.display()
        ))
    })
}

fn validate_username(username: &str) -> Result<&str> {
    let username = username.trim();
    if username.is_empty() || username.chars().count() > MAX_USERNAME_CHARS {
        return Err(AppError::BadRequest(format!(
            "Username must be between 1 and {MAX_USERNAME_CHARS} characters"
        )));
    }
    Ok(username)
}

fn validate_password(password: &str) -> Result<()> {
    if !(MIN_PASSWORD_BYTES..=MAX_BCRYPT_PASSWORD_BYTES).contains(&password.len()) {
        return Err(AppError::BadRequest(format!(
            "Password must be between {MIN_PASSWORD_BYTES} and {MAX_BCRYPT_PASSWORD_BYTES} bytes"
        )));
    }
    Ok(())
}

fn hash_password(password: &str) -> Result<String> {
    hash(password, DEFAULT_COST)
        .map_err(|e| AppError::InternalServerError(format!("Failed to hash password: {e}")))
}

fn validate_config(config: &AppConfig) -> Result<()> {
    if config.listen.trim().is_empty() {
        return Err(AppError::ConfigError(
            "Configuration 'listen' address cannot be empty".to_string(),
        ));
    }
    if config.info.username.trim().is_empty() {
        return Err(AppError::ConfigError(
            "Configuration 'info.username' cannot be empty".to_string(),
        ));
    }
    if config.info.password.trim().is_empty() {
        return Err(AppError::ConfigError(
            "Configuration 'info.password' cannot be empty".to_string(),
        ));
    }
    if config.zerotier.auth_token.trim().is_empty() {
        return Err(AppError::ConfigError(
            "Configuration 'zerotier.auth_token' cannot be empty".to_string(),
        ));
    }
    let address = config.zerotier.address.trim();
    if !address.starts_with("http://") && !address.starts_with("https://") {
        return Err(AppError::ConfigError(
            "Configuration 'zerotier.address' must start with http:// or https://".to_string(),
        ));
    }
    Ok(())
}

fn verify_password_constant_time(password: &str, password_hash: &str) -> bool {
    if password.is_empty() || password.len() > MAX_BCRYPT_PASSWORD_BYTES {
        // Perform a dummy bcrypt verify so timing stays comparable
        let _ = verify("dummy_password_for_timing", password_hash);
        return false;
    }
    verify(password, password_hash).unwrap_or(false)
}

fn write_config_atomically(config_path: &Path, content: &str) -> Result<()> {
    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let (tmp_path, mut file) = loop {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut tmp_path = config_path.as_os_str().to_os_string();
        tmp_path.push(format!(".tmp.{}.{sequence}", std::process::id()));
        match options.open(&tmp_path) {
            Ok(file) => break (tmp_path, file),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    };

    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, config_path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result.map_err(AppError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{UserInfo, ZeroTierConfig};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_config_path(suffix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ztvrui_test_config_{}_{}.json", suffix, nanos))
    }

    fn write_sample_config(path: &Path, auth_token: &str, auth_token_file: Option<String>) {
        let config = AppConfig {
            info: UserInfo {
                username: "admin".to_string(),
                password: hash("password", 4).unwrap(),
            },
            listen: "127.0.0.1:7000".to_string(),
            api_keys: vec!["valid-api-key-123".to_string()],
            trusted_proxies: None,
            jwt_secret: None,
            zerotier: ZeroTierConfig {
                auth_token: auth_token.to_string(),
                auth_token_file,
                address: "http://127.0.0.1:9993".to_string(),
            },
        };
        std::fs::write(path, serde_json::to_string_pretty(&config).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn verify_user_api_keys_and_update_user_info() {
        let path = temp_config_path("update");
        write_sample_config(&path, "zt-token-abc", None);

        let service = ConfigService::new(path.clone()).unwrap();

        assert!(service.verify_user("admin", "password").await.unwrap());
        assert!(!service.verify_user("admin", "wrong").await.unwrap());
        assert!(!service.verify_user("other", "password").await.unwrap());

        assert!(service.verify_api_key("valid-api-key-123"));
        assert!(!service.verify_api_key(""));
        assert!(!service.verify_api_key("invalid-key"));

        // Reject too short or > 72 byte passwords
        assert!(matches!(
            service.update_user_info("newadmin", "12345").await,
            Err(AppError::BadRequest(_))
        ));
        let too_long = "a".repeat(73);
        assert!(matches!(
            service.update_user_info("newadmin", &too_long).await,
            Err(AppError::BadRequest(_))
        ));

        let new_hash = service
            .update_user_info(" newadmin ", "strongpass123")
            .await
            .unwrap();
        assert!(!new_hash.is_empty());
        assert!(service
            .verify_user("newadmin", "strongpass123")
            .await
            .unwrap());
        assert!(!service.verify_user("admin", "password").await.unwrap());
        assert!(service
            .verify_current_password("strongpass123")
            .await
            .unwrap());

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn resets_password_without_changing_username() {
        let path = temp_config_path("reset_password");
        write_sample_config(&path, "zt-token-abc", None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }

        let new_hash = reset_credentials_in_file(&path, None, "new-password").unwrap();
        let saved: AppConfig = read_config(&path).unwrap();
        assert_eq!(saved.info.username, "admin");
        assert_eq!(saved.info.password, new_hash);
        assert!(verify("new-password", &saved.info.password).unwrap());
        assert_eq!(saved.zerotier.auth_token, "zt-token-abc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn resets_username_and_preserves_unreadable_token_settings() {
        let path = temp_config_path("reset_username");
        let missing_token_path = path.with_extension("secret");
        let token_file = missing_token_path.to_str().unwrap();
        write_sample_config(&path, "", Some(token_file.into()));

        reset_credentials_in_file(&path, Some(" newadmin "), "new-password").unwrap();
        let saved: AppConfig = read_config(&path).unwrap();
        assert_eq!(saved.info.username, "newadmin");
        assert!(saved.zerotier.auth_token.is_empty());
        assert_eq!(saved.zerotier.auth_token_file.as_deref(), Some(token_file));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn rejects_invalid_credentials_without_changing_config() {
        let path = temp_config_path("invalid_credentials");
        write_sample_config(&path, "zt-token-abc", None);
        let original = fs::read(&path).unwrap();

        for (username, password) in [
            (Some("  "), "new-password"),
            (Some("x".repeat(65).as_str()), "new-password"),
            (None, "short"),
            (None, "é".repeat(37).as_str()),
        ] {
            assert!(matches!(
                reset_credentials_in_file(&path, username, password),
                Err(AppError::BadRequest(_))
            ));
        }
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn updating_user_info_does_not_persist_file_token() {
        let path = temp_config_path("update_with_file_token");
        let token_path = path.with_extension("secret");
        let token = "test-file-token";
        let token_file = token_path.to_str().unwrap();
        std::fs::write(&token_path, token).unwrap();
        write_sample_config(&path, "", Some(token_file.to_string()));
        let service = ConfigService::new(path.clone()).unwrap();

        service
            .update_user_info("newadmin", "strongpass123")
            .await
            .unwrap();

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains(token));
        let saved_config: AppConfig = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved_config.info.username, "newadmin");
        assert!(saved_config.zerotier.auth_token.is_empty());
        assert_eq!(
            saved_config.zerotier.auth_token_file.as_deref(),
            Some(token_file)
        );
        assert_eq!(service.get_config().zerotier.auth_token, token);
        let _ = std::fs::remove_file(token_path);
        let _ = std::fs::remove_file(path);
    }
}
