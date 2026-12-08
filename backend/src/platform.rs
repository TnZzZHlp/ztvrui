use std::env;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::error::{AppError, Result};
use crate::models::ZeroTierConfig;

const CONFIG_FILE: &str = "ztvrui/config.json";

fn config_paths(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    xdg_config_dirs: Option<&OsStr>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = xdg_config_home.map(Path::new).filter(|p| p.is_absolute()) {
        paths.push(dir.join(CONFIG_FILE));
    } else if let Some(dir) = home.filter(|p| !p.is_empty()) {
        paths.push(Path::new(dir).join(".config").join(CONFIG_FILE));
    }

    let dirs = xdg_config_dirs
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| OsStr::new("/etc/xdg"));
    #[cfg(not(windows))]
    let system_dirs = env::split_paths(dirs);
    #[cfg(windows)]
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    #[cfg(windows)]
    let wide_dirs: Vec<_> = dirs.encode_wide().collect();
    #[cfg(windows)]
    let system_dirs = wide_dirs
        .split(|&unit| unit == u16::from(b':'))
        .map(|dir| PathBuf::from(std::ffi::OsString::from_wide(dir)));
    paths.extend(
        system_dirs
            .filter(|p| p.is_absolute())
            .map(|p| p.join(CONFIG_FILE)),
    );
    #[cfg(unix)]
    {
        let system_fallback = PathBuf::from("/etc").join(CONFIG_FILE);
        if !paths.contains(&system_fallback) {
            paths.push(system_fallback);
        }
    }
    paths
}

fn default_config_paths() -> Vec<PathBuf> {
    config_paths(
        env::var_os("XDG_CONFIG_HOME").as_deref(),
        env::var_os("HOME").as_deref(),
        env::var_os("XDG_CONFIG_DIRS").as_deref(),
    )
}

pub fn resolve_config_path(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return if path.is_file() {
            Ok(path)
        } else {
            Err(AppError::ConfigError(format!(
                "Specified config file was not found: {}",
                path.display()
            )))
        };
    }
    find_config_file(default_config_paths())
}

fn find_config_file(paths: Vec<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = paths.iter().find(|path| path.is_file()) {
        return Ok(path.clone());
    }

    let searched = if paths.is_empty() {
        "no valid XDG paths".to_string()
    } else {
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(AppError::ConfigError(format!(
        "No config file found (searched: {searched}). Create a config file in an XDG location or pass --config <PATH>."
    )))
}

fn zerotier_home_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ZeroTier/One")
    } else if cfg!(target_os = "windows") {
        PathBuf::from(r"C:\ProgramData\ZeroTier\One")
    } else if cfg!(target_os = "freebsd") {
        PathBuf::from("/var/db/zerotier-one")
    } else {
        PathBuf::from("/var/lib/zerotier-one")
    }
}

fn default_auth_token_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        let home = PathBuf::from(home);
        if cfg!(target_os = "macos") {
            paths.push(home.join("Library/Application Support/ZeroTier/authtoken.secret"));
        } else if !cfg!(target_os = "windows") {
            paths.push(home.join(".zeroTierOneAuthToken"));
        }
    }
    paths.push(zerotier_home_dir().join("authtoken.secret"));
    paths
}

fn read_token_file(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path).map(|s| s.trim().to_string())
}

pub fn resolve_auth_token(config: &ZeroTierConfig) -> Result<(String, bool)> {
    let inline = config.auth_token.trim();
    if !inline.is_empty() {
        return Ok((inline.to_string(), false));
    }

    if let Some(file) = config
        .auth_token_file
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
    {
        let token = read_token_file(Path::new(file)).map_err(|e| {
            AppError::ConfigError(format!(
                "Failed to read 'zerotier.auth_token_file' ({}): {}",
                file, e
            ))
        })?;
        if token.is_empty() {
            return Err(AppError::ConfigError(format!(
                "ZeroTier auth token file is empty: {}",
                file
            )));
        }
        return Ok((token, true));
    }

    let candidates = default_auth_token_paths();
    for path in &candidates {
        match read_token_file(path) {
            Ok(token) if !token.is_empty() => {
                tracing::info!("Loaded ZeroTier auth token from {}", path.display());
                return Ok((token, true));
            }
            Err(e) if e.kind() != ErrorKind::NotFound => {
                tracing::debug!(
                    "Failed to read ZeroTier auth token from {}: {}",
                    path.display(),
                    e
                );
            }
            _ => {}
        }
    }

    let tried = candidates
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(AppError::ConfigError(format!(
        "Configuration 'zerotier.auth_token' is empty and no readable authtoken.secret was found (tried: {})",
        tried
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_config_home_replaces_home_config() {
        let base = env::temp_dir();
        let xdg_home = base.join("xdg-home");
        let home = base.join("home");
        let mut expected = vec![xdg_home.join(CONFIG_FILE)];
        #[cfg(unix)]
        expected.push(PathBuf::from("/etc/ztvrui/config.json"));
        assert_eq!(
            config_paths(
                Some(xdg_home.as_os_str()),
                Some(home.as_os_str()),
                Some(OsStr::new("relative"))
            ),
            expected
        );
    }

    #[test]
    fn falls_back_to_home_config() {
        let home = env::temp_dir();
        for xdg_home in [None, Some(OsStr::new("")), Some(OsStr::new("relative"))] {
            let paths = config_paths(xdg_home, Some(home.as_os_str()), None);
            assert_eq!(paths[0], home.join(".config").join(CONFIG_FILE));
        }
    }

    #[test]
    fn xdg_config_dirs_keeps_only_absolute_paths_in_order() {
        #[cfg(not(windows))]
        let base = Path::new("/etc");
        #[cfg(windows)]
        let base = Path::new(r"\\server\share");
        let first = base.join("first");
        let second = base.join("second");
        let dirs = format!("{}::relative:{}", first.display(), second.display());
        let mut expected = vec![first.join(CONFIG_FILE), second.join(CONFIG_FILE)];
        #[cfg(unix)]
        expected.push(PathBuf::from("/etc/ztvrui/config.json"));
        assert_eq!(
            config_paths(None, Some(OsStr::new("")), Some(OsStr::new(&dirs))),
            expected
        );
    }

    #[cfg(unix)]
    #[test]
    fn unset_or_empty_xdg_config_dirs_uses_etc_xdg_then_etc_ztvrui() {
        for dirs in [None, Some(OsStr::new(""))] {
            assert_eq!(
                config_paths(None, None, dirs),
                [
                    PathBuf::from("/etc/xdg/ztvrui/config.json"),
                    PathBuf::from("/etc/ztvrui/config.json"),
                ]
            );
        }
    }

    #[test]
    fn uses_explicit_file_and_rejects_non_files() {
        let path = PathBuf::from(file!());
        assert_eq!(resolve_config_path(Some(path.clone())).unwrap(), path);

        let directory = env::temp_dir();
        for path in [&directory, &path.join("missing-config.json")] {
            assert!(matches!(
                resolve_config_path(Some(path.clone())),
                Err(AppError::ConfigError(message))
                    if message.contains("Specified config file was not found")
                        && message.contains(&path.display().to_string())
            ));
        }
    }

    #[test]
    fn selects_first_existing_file() {
        let first = PathBuf::from(file!());
        let second = PathBuf::from("Cargo.toml");
        assert_eq!(
            find_config_file(vec![env::temp_dir(), first.clone(), second]).unwrap(),
            first
        );
    }

    #[test]
    fn missing_config_lists_paths_and_override_hint() {
        let paths = config_paths(
            Some(OsStr::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/Cargo.toml"
            ))),
            None,
            Some(OsStr::new("relative")),
        );
        assert!(matches!(
            find_config_file(paths.clone()),
            Err(AppError::ConfigError(message))
                if message.contains(&paths[0].display().to_string())
                    && message.contains("Create a config file")
                    && message.contains("--config <PATH>")
        ));
    }

    fn zt_config(token: &str, file: Option<String>) -> ZeroTierConfig {
        ZeroTierConfig {
            auth_token: token.to_string(),
            auth_token_file: file,
            address: "http://127.0.0.1:9993".to_string(),
        }
    }

    #[test]
    fn inline_token_takes_precedence() {
        let (token, from_file) =
            resolve_auth_token(&zt_config(" inline ", Some("/nonexistent".into()))).unwrap();
        assert_eq!(token, "inline");
        assert!(!from_file);
    }

    #[test]
    fn reads_token_from_explicit_file() {
        let path =
            std::env::temp_dir().join(format!("ztvrui_test_authtoken_{}", std::process::id()));
        std::fs::write(&path, "secret-token\n").unwrap();
        let (token, from_file) =
            resolve_auth_token(&zt_config("", Some(path.to_string_lossy().to_string()))).unwrap();
        assert_eq!(token, "secret-token");
        assert!(from_file);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_explicit_file_is_an_error() {
        assert!(resolve_auth_token(&zt_config("", Some("/nonexistent/authtoken".into()))).is_err());
    }

    #[test]
    fn platform_home_dir_matches_target() {
        let home = zerotier_home_dir();
        #[cfg(target_os = "macos")]
        assert_eq!(
            home,
            PathBuf::from("/Library/Application Support/ZeroTier/One")
        );
        #[cfg(target_os = "linux")]
        assert_eq!(home, PathBuf::from("/var/lib/zerotier-one"));
        assert!(default_auth_token_paths().ends_with(&[home.join("authtoken.secret")]));
    }
}
