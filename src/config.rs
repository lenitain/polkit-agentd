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

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path.map(Path::to_path_buf).or_else(default_path) else {
            return Ok(Self::default());
        };
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|err| Error::Config(format!("cannot read {}: {err}", path.display())))?;
        toml::from_str(&text)
            .map_err(|err| Error::Config(format!("cannot parse {}: {err}", path.display())))
    }
}

pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("polkit-agentd").join("config.toml"))
}
