use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub agent: AgentConfig,
    pub ui: UiConfig,
    pub helper: HelperConfig,
    pub log: LogConfig,
    pub security: SecurityConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub object_path: String,
    pub retry_interval_secs: u64,
    pub max_attempts: u32,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            object_path: "/org/polkit/Agent".to_owned(),
            retry_interval_secs: 30,
            max_attempts: 3,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub command: Vec<String>,
    pub connect_timeout_secs: u64,
    pub close_grace_secs: u64,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            command: vec![
                "nvim".to_owned(),
                "-c".to_owned(),
                "lua require('polkit').run()".to_owned(),
            ],
            connect_timeout_secs: 10,
            close_grace_secs: 3,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HelperConfig {
    /// Override the socket-activated helper socket. The default is
    /// `/run/polkit/agent-helper.socket`.
    pub socket: Option<PathBuf>,
    /// Override the setuid helper binary used when the socket is absent.
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    pub level: String,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SecurityConfig {
    /// Lock process memory with `mlockall` so passwords are not written to
    /// swap. This requires a raised hard `RLIMIT_MEMLOCK` before the daemon
    /// starts.
    pub lock_memory: bool,
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let (path, explicit) = match path {
            Some(path) => (path.to_path_buf(), true),
            None => match default_path() {
                Some(path) => (path, false),
                None => return Ok(Self::default()),
            },
        };

        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !explicit => {
                return Ok(Self::default());
            }
            Err(err) => {
                return Err(Error::Config(format!(
                    "cannot read {}: {err}",
                    path.display()
                )));
            }
        };
        toml::from_str(&text)
            .map_err(|err| Error::Config(format!("cannot parse {}: {err}", path.display())))
    }

    pub fn log_level(&self) -> Result<crate::log::Level> {
        self.log
            .level
            .parse()
            .map_err(|err| Error::Config(format!("log.level: {err}")))
    }
}

pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("polkit-agentd").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_missing_config_is_an_error() {
        let path =
            std::env::temp_dir().join(format!("polkit-agentd-missing-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let error = Config::load(Some(&path)).unwrap_err();
        assert!(matches!(error, Error::Config(_)));
    }

    #[test]
    fn rejects_unknown_log_level() {
        let config = Config {
            log: LogConfig {
                level: "verbose".to_owned(),
            },
            ..Config::default()
        };
        assert!(config.log_level().is_err());
    }

    #[test]
    fn accepts_documented_log_levels() {
        for level in ["error", "warn", "info", "debug", "trace"] {
            let config = Config {
                log: LogConfig {
                    level: level.to_owned(),
                },
                ..Config::default()
            };
            assert!(config.log_level().is_ok(), "{level}");
        }
    }
}
