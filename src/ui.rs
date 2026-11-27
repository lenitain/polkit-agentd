use std::time::Duration;

use std::process::Stdio;
use tokio::process::{Child, Command};

use crate::config::UiConfig;
use crate::error::{Error, Result};
use crate::ipc::{DaemonMessage, UiConnection, UiMessage, UiServer};

pub struct UiProcess {
    child: Child,
    connection: UiConnection,
    close_grace: Duration,
}

impl UiProcess {
    pub async fn start(config: &UiConfig, server: &UiServer) -> Result<Self> {
        let Some(program) = config.command.first() else {
            return Err(Error::Ui("ui.command is empty".to_owned()));
        };

        let mut child = Command::new(program)
            .args(&config.command[1..])
            .env("POLKIT_AGENTD_SOCKET", server.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| Error::Ui(format!("spawn {program}: {err}")))?;

        let connect_timeout = Duration::from_secs(config.connect_timeout_secs.max(1));
        let mut connection = match server.accept(connect_timeout).await {
            Ok(connection) => connection,
            Err(err) => {
                let _ = child.kill().await;
                return Err(err);
            }
        };

        let hello = tokio::time::timeout(connect_timeout, connection.recv())
            .await
            .map_err(|_| Error::Ui("timed out waiting for the UI hello".to_owned()))??;
        match hello {
            Some(UiMessage::Hello { version: 1, .. }) => {}
            Some(UiMessage::Hello { version, .. }) => {
                let _ = child.kill().await;
                return Err(Error::Ui(format!(
                    "UI protocol version {version} is not supported"
                )));
            }
            Some(other) => {
                let _ = child.kill().await;
                return Err(Error::Protocol(format!(
                    "expected hello as the first UI message, got {other:?}"
                )));
            }
            None => {
                let _ = child.kill().await;
                return Err(Error::Ui("UI closed the socket before hello".to_owned()));
            }
        }

        Ok(Self {
            child,
            connection,
            close_grace: Duration::from_secs(config.close_grace_secs.max(1)),
        })
    }

    pub async fn send(&mut self, message: &DaemonMessage) -> Result<()> {
        self.connection.send(message).await
    }

    pub async fn recv(&mut self) -> Result<Option<UiMessage>> {
        self.connection.recv().await
    }

    /// Send the final message (best effort), close the socket, and give the UI
    /// process a short grace period to exit before killing it.
    pub async fn finish(mut self, done: Option<DaemonMessage>) -> Result<()> {
        if let Some(done) = done {
            let _ = self.connection.send(&done).await;
        }
        self.connection.shutdown().await;
        match tokio::time::timeout(self.close_grace, self.child.wait()).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(Error::Ui(format!("wait for UI process: {err}"))),
            Err(_) => {
                let _ = self.child.kill().await;
                Ok(())
            }
        }
    }
}
