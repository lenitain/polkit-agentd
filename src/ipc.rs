use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::proc::ProcessInfo;
use crate::session;

const MAX_LINE: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionInfo {
    pub id: String,
    pub message: String,
    pub icon_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IdentityInfo {
    pub kind: String,
    pub uid: u32,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DoneResult {
    Success,
    Failure,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum DaemonMessage {
    AuthRequest {
        id: String,
        action: ActionInfo,
        details: BTreeMap<String, String>,
        caller: Option<ProcessInfo>,
        subject: Option<ProcessInfo>,
        identities: Vec<IdentityInfo>,
        attempt: u32,
        max_attempts: u32,
        pending: usize,
    },
    Prompt {
        id: String,
        text: String,
        echo: bool,
        attempt: u32,
        max_attempts: u32,
    },
    Info {
        id: String,
        text: String,
    },
    Error {
        id: String,
        text: String,
        attempt: u32,
        max_attempts: u32,
    },
    CancelRequest {
        id: String,
        reason: Option<String>,
    },
    Done {
        id: String,
        result: DoneResult,
        message: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiMessage {
    Hello {
        version: u32,
        pid: Option<u32>,
        #[serde(default)]
        mode: Option<String>,
    },
    SelectIdentity {
        id: String,
        uid: u32,
    },
    Respond {
        id: String,
        /// Base64 PAM response. `Zeroizing` clears the encoded secret on drop
        /// and keeps it out of `Debug` output.
        value: Zeroizing<String>,
    },
    Cancel {
        id: String,
    },
}

pub struct UiConnection {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    peer_uid: u32,
}

impl UiConnection {
    pub async fn from_stream(stream: UnixStream) -> Result<Self> {
        let cred = stream
            .peer_cred()
            .map_err(|err| Error::Ui(format!("peer credentials: {err}")))?;
        let peer_uid = cred.uid();
        if peer_uid != session::current_uid() {
            return Err(Error::Ui(format!(
                "rejecting UI peer uid {peer_uid}; expected {}",
                session::current_uid()
            )));
        }
        let (reader, writer) = stream.into_split();
        Ok(Self {
            reader: BufReader::new(reader),
            writer,
            peer_uid,
        })
    }

    pub fn peer_uid(&self) -> u32 {
        self.peer_uid
    }

    pub async fn send(&mut self, message: &DaemonMessage) -> Result<()> {
        let mut line = serde_json::to_vec(message)?;
        if line.len() > MAX_LINE {
            return Err(Error::Protocol(
                "outgoing UI message is too large".to_owned(),
            ));
        }
        line.push(b'\n');
        self.writer.write_all(&line).await?;
        self.writer.flush().await?;
        Ok(())
    }

    pub async fn recv(&mut self) -> Result<Option<UiMessage>> {
        // A line can carry a base64 password, so clear it after parsing.
        let mut line = Zeroizing::new(Vec::new());
        let read = self.reader.read_until(b'\n', &mut line).await?;
        if read == 0 {
            return Ok(None);
        }
        if line.len() > MAX_LINE {
            return Err(Error::Protocol(
                "incoming UI message is too large".to_owned(),
            ));
        }
        if line.last() != Some(&b'\n') {
            return Err(Error::Protocol(
                "incoming UI message is not newline-terminated".to_owned(),
            ));
        }
        line.pop();
        let message = serde_json::from_slice(&line)?;
        Ok(Some(message))
    }

    pub async fn shutdown(&mut self) {
        let _ = self.writer.shutdown().await;
    }
}

pub struct UiServer {
    listener: UnixListener,
    path: PathBuf,
    _lock: File,
}

impl UiServer {
    pub async fn bind(path: PathBuf) -> Result<Self> {
        session::ensure_socket_dir(&path)?;
        let lock_path = path.with_file_name("lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600))?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| Error::Ui("another polkit-agentd is already running".to_owned()))?;

        // The lock is held; any existing socket is stale.
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            listener,
            path,
            _lock: lock,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Accept one connection from the same uid. Connections from other uids
    /// are closed and ignored until the deadline.
    pub async fn accept(&self, timeout: Duration) -> Result<UiConnection> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Error::Ui(
                    "timed out waiting for the UI to connect".to_owned(),
                ));
            }
            let (stream, _) = tokio::time::timeout(remaining, self.listener.accept())
                .await
                .map_err(|_| Error::Ui("timed out waiting for the UI to connect".to_owned()))??;
            match UiConnection::from_stream(stream).await {
                Ok(connection) => return Ok(connection),
                Err(err) => {
                    crate::log::warn(format!("rejected UI connection: {err}"));
                }
            }
        }
    }
}

impl Drop for UiServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_auth_request() {
        let message = DaemonMessage::AuthRequest {
            id: "1-1".to_owned(),
            action: ActionInfo {
                id: "org.freedesktop.policykit.exec".to_owned(),
                message: "Authentication is required".to_owned(),
                icon_name: String::new(),
            },
            details: BTreeMap::new(),
            caller: None,
            subject: None,
            identities: vec![IdentityInfo {
                kind: "unix-user".to_owned(),
                uid: 1000,
                username: Some("lenitain".to_owned()),
            }],
            attempt: 1,
            max_attempts: 3,
            pending: 0,
        };
        let json = serde_json::to_string(&message).unwrap();
        assert!(json.contains("\"type\":\"auth_request\""));
        let parsed: DaemonMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, message);
    }

    #[test]
    fn round_trip_ui_messages() {
        let hello = UiMessage::Hello {
            version: 1,
            pid: Some(42),
            mode: Some("per_request".to_owned()),
        };
        let json = serde_json::to_string(&hello).unwrap();
        let parsed: UiMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, hello);
    }

    #[test]
    fn respond_keeps_the_wire_format_and_hides_the_secret_in_debug() {
        let respond = UiMessage::Respond {
            id: "1-1".to_owned(),
            value: Zeroizing::new("aHVudGVyMg==".to_owned()),
        };
        let json = serde_json::to_string(&respond).unwrap();
        assert!(json.contains("\"value\":\"aHVudGVyMg==\""));
        let parsed: UiMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, respond);
        assert!(!format!("{parsed:?}").contains("aHVudGVyMg=="));
    }
}
