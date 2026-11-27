use std::path::{Path, PathBuf};

use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::config::HelperConfig;
use crate::error::{Error, Result};

const DEFAULT_SOCKET: &str = "/run/polkit/agent-helper.socket";

const HELPER_PATHS: &[&str] = &[
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
    "/usr/local/lib/polkit-1/polkit-agent-helper-1",
    "/usr/local/libexec/polkit-agent-helper-1",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperEvent {
    Prompt { text: String, echo: bool },
    Info(String),
    Error(String),
    Success,
    Failure,
    Eof,
}

enum Inner {
    Socket {
        reader: BufReader<OwnedReadHalf>,
        writer: OwnedWriteHalf,
    },
    Child {
        child: Box<Child>,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
    },
}

pub struct HelperSession {
    inner: Inner,
}

impl HelperSession {
    pub async fn open(config: &HelperConfig, username: &str, cookie: &str) -> Result<Self> {
        let socket_path = config
            .socket
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET));

        if config.socket.is_some() || socket_path.exists() {
            match Self::open_socket(&socket_path, username, cookie).await {
                Ok(session) => return Ok(session),
                Err(err) if config.socket.is_some() => return Err(err),
                Err(err) => {
                    crate::log::warn(format!(
                        "cannot use helper socket {}: {err}; falling back to the setuid helper",
                        socket_path.display()
                    ));
                }
            }
        }

        Self::spawn(config.path.as_deref(), username, cookie).await
    }

    async fn open_socket(path: &Path, username: &str, cookie: &str) -> Result<Self> {
        let stream = UnixStream::connect(path)
            .await
            .map_err(|err| Error::Helper(format!("connect {}: {err}", path.display())))?;
        let (reader, mut writer) = stream.into_split();
        writer.write_all(username.as_bytes()).await?;
        writer.write_all(b"\n").await?;
        writer.write_all(cookie.as_bytes()).await?;
        writer.write_all(b"\n").await?;
        writer.flush().await?;
        Ok(Self {
            inner: Inner::Socket {
                reader: BufReader::new(reader),
                writer,
            },
        })
    }

    async fn spawn(path: Option<&Path>, username: &str, cookie: &str) -> Result<Self> {
        let path = match path {
            Some(path) => path.to_path_buf(),
            None => find_helper_path().ok_or_else(|| {
                Error::Helper("no helper socket and no polkit-agent-helper-1 found".to_owned())
            })?,
        };
        let mut child = Command::new(&path)
            .arg(username)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| Error::Helper(format!("spawn {}: {err}", path.display())))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::Helper("helper stdin is unavailable".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Helper("helper stdout is unavailable".to_owned()))?;

        // The helper reads the cookie from stdin so it never appears in argv
        // or the environment.
        stdin.write_all(cookie.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;

        Ok(Self {
            inner: Inner::Child {
                child: Box::new(child),
                stdin,
                stdout: BufReader::new(stdout),
            },
        })
    }

    pub async fn next_event(&mut self) -> Result<HelperEvent> {
        let line = match &mut self.inner {
            Inner::Socket { reader, .. } => read_line(reader).await?,
            Inner::Child { stdout, .. } => read_line(stdout).await?,
        };
        match line {
            Some(line) => parse_line(&line),
            None => Ok(HelperEvent::Eof),
        }
    }

    pub async fn respond(&mut self, value: &[u8]) -> Result<()> {
        if value.iter().any(|byte| *byte == b'\n' || *byte == b'\r') {
            return Err(Error::Protocol(
                "a PAM response cannot contain a newline".to_owned(),
            ));
        }
        match &mut self.inner {
            Inner::Socket { writer, .. } => {
                writer.write_all(value).await?;
                writer.write_all(b"\n").await?;
                writer.flush().await?;
            }
            Inner::Child { stdin, .. } => {
                stdin.write_all(value).await?;
                stdin.write_all(b"\n").await?;
                stdin.flush().await?;
            }
        }
        Ok(())
    }

    pub async fn cancel(self) {
        match self.inner {
            Inner::Socket { mut writer, .. } => {
                let _ = writer.shutdown().await;
            }
            Inner::Child { mut child, .. } => {
                let _ = child.kill().await;
            }
        }
    }
}

async fn read_line<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = reader.read_until(b'\n', &mut line).await?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(Some(line))
}

pub fn parse_line(line: &[u8]) -> Result<HelperEvent> {
    if line == b"SUCCESS" {
        return Ok(HelperEvent::Success);
    }
    if line == b"FAILURE" {
        return Ok(HelperEvent::Failure);
    }
    if let Some(rest) = line.strip_prefix(b"PAM_PROMPT_ECHO_OFF ") {
        return Ok(HelperEvent::Prompt {
            text: unescape(rest),
            echo: false,
        });
    }
    if let Some(rest) = line.strip_prefix(b"PAM_PROMPT_ECHO_ON ") {
        return Ok(HelperEvent::Prompt {
            text: unescape(rest),
            echo: true,
        });
    }
    if let Some(rest) = line.strip_prefix(b"PAM_ERROR_MSG ") {
        return Ok(HelperEvent::Error(unescape(rest)));
    }
    if let Some(rest) = line.strip_prefix(b"PAM_TEXT_INFO ") {
        return Ok(HelperEvent::Info(unescape(rest)));
    }
    Err(Error::Protocol(format!(
        "unknown helper line: {}",
        String::from_utf8_lossy(line)
    )))
}

/// Unescape the subset of `g_strcompress` used by the helper.
pub fn unescape(input: &[u8]) -> String {
    let mut out = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        let byte = input[index];
        if byte != b'\\' {
            out.push(byte);
            index += 1;
            continue;
        }
        index += 1;
        if index >= input.len() {
            out.push(b'\\');
            break;
        }
        match input[index] {
            b'b' => {
                out.push(8);
                index += 1;
            }
            b'f' => {
                out.push(12);
                index += 1;
            }
            b'n' => {
                out.push(b'\n');
                index += 1;
            }
            b'r' => {
                out.push(b'\r');
                index += 1;
            }
            b't' => {
                out.push(b'\t');
                index += 1;
            }
            b'v' => {
                out.push(11);
                index += 1;
            }
            b'"' => {
                out.push(b'"');
                index += 1;
            }
            b'\\' => {
                out.push(b'\\');
                index += 1;
            }
            digit @ b'0'..=b'7' => {
                let mut value = (digit - b'0') as u16;
                let mut consumed = 1;
                while consumed < 3 {
                    let Some(next) = input.get(index + consumed) else {
                        break;
                    };
                    if !(b'0'..=b'7').contains(next) {
                        break;
                    }
                    value = value * 8 + (next - b'0') as u16;
                    consumed += 1;
                }
                out.push(value as u8);
                index += consumed;
            }
            other => {
                out.push(b'\\');
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn find_helper_path() -> Option<PathBuf> {
    HELPER_PATHS
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prompts() {
        assert_eq!(
            parse_line(b"PAM_PROMPT_ECHO_OFF Password: ").unwrap(),
            HelperEvent::Prompt {
                text: "Password: ".to_owned(),
                echo: false
            }
        );
        assert_eq!(
            parse_line(b"PAM_PROMPT_ECHO_ON login: ").unwrap(),
            HelperEvent::Prompt {
                text: "login: ".to_owned(),
                echo: true
            }
        );
        assert_eq!(
            parse_line(b"PAM_ERROR_MSG Sorry").unwrap(),
            HelperEvent::Error("Sorry".to_owned())
        );
        assert_eq!(
            parse_line(b"PAM_TEXT_INFO Hello").unwrap(),
            HelperEvent::Info("Hello".to_owned())
        );
        assert_eq!(parse_line(b"SUCCESS").unwrap(), HelperEvent::Success);
        assert_eq!(parse_line(b"FAILURE").unwrap(), HelperEvent::Failure);
    }

    #[test]
    fn unescapes_glib_style() {
        assert_eq!(unescape(b"a\\nb"), "a\nb");
        assert_eq!(unescape(b"a\\tb"), "a\tb");
        assert_eq!(unescape(b"a\\\"b"), "a\"b");
        assert_eq!(unescape(b"a\\\\b"), "a\\b");
        assert_eq!(unescape(b"a\\101b"), "aAb");
    }

    #[test]
    fn rejects_unknown_lines() {
        assert!(parse_line(b"WHAT").is_err());
    }
}
