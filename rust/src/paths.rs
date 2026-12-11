//! Where the program keeps its settings and its cache. The environment and the platform are arguments,
//! so that the Linux layout can be tested from Windows.

use std::path::{Path, PathBuf};

/// Environment lookup: a closure so tests do not touch the real environment.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn real_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

pub fn home_dir() -> PathBuf {
    real_env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

/// config.json: %APPDATA%\MapScraper on Windows, $XDG_CONFIG_HOME (default ~/.config)/MapScraper elsewhere.
pub fn config_file_for(env: Env, windows: bool, home: &Path) -> PathBuf {
    let base = if windows { env("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.to_path_buf()) } else { env("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config")) };
    base.join("MapScraper").join("config.json")
}

/// Workshop index and extracted workshop files: %LOCALAPPDATA%\MapScraper on Windows, $XDG_CACHE_HOME (default ~/.cache)/MapScraper elsewhere.
pub fn cache_dir_for(env: Env, windows: bool, home: &Path, tmp: &Path) -> PathBuf {
    let base = if windows {
        env("LOCALAPPDATA").or_else(|| env("APPDATA")).map(PathBuf::from).unwrap_or_else(|| tmp.to_path_buf())
    } else {
        env("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cache"))
    };
    base.join("MapScraper")
}

pub fn config_file() -> PathBuf {
    config_file_for(&real_env, cfg!(windows), &home_dir())
}

pub fn cache_dir() -> PathBuf {
    cache_dir_for(&real_env, cfg!(windows), &home_dir(), &std::env::temp_dir())
}
