use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("config: {0}")]
    Config(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("dbus: {0}")]
    Dbus(#[from] zbus::Error),
    #[error("helper: {0}")]
    Helper(String),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("session: {0}")]
    Session(String),
    #[error("security: {0}")]
    Security(String),
    #[error("ui: {0}")]
    Ui(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Errors returned from the polkit authentication agent object.
///
/// polkitd maps `org.freedesktop.PolicyKit1.Error.Cancelled` to the
/// `POLKIT_ERROR_CANCELLED` condition it uses to distinguish a dismissed
/// dialog from an authentication failure.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error", impl_display = true)]
pub enum AuthError {
    Cancelled(String),
    Failed(String),
    #[zbus(error)]
    ZBus(zbus::Error),
}

impl AuthError {
    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::Cancelled(message.into())
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}
