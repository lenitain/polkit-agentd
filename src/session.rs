use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use nix::unistd::{Uid, User};
use zbus::Connection;

use crate::error::{Error, Result};

pub fn is_root() -> bool {
    Uid::effective().is_root()
}

pub fn current_uid() -> u32 {
    Uid::effective().as_raw()
}

pub fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "C".to_owned())
}

pub fn username_for_uid(uid: u32) -> Option<String> {
    User::from_uid(Uid::from_raw(uid))
        .ok()
        .flatten()
        .map(|user| user.name)
}

pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("polkit-agentd-{}", current_uid())))
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join("polkit-agentd").join("ui.sock")
}

/// Create the directory that contains the UI socket with mode 0700.
pub fn ensure_socket_dir(path: &std::path::Path) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::Session(format!("socket path has no parent: {}", path.display())))?;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Resolve the logind session of the current process.
///
/// `XDG_SESSION_ID` is normally inherited from the session environment. A
/// systemd user service may not have it; in that case ask logind for the
/// session that owns the PID.
pub async fn current_session_id(conn: &Connection, override_id: Option<&str>) -> Result<String> {
    if let Some(id) = override_id
        && !id.is_empty()
    {
        return Ok(id.to_owned());
    }

    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && !id.is_empty()
    {
        return Ok(id);
    }

    let manager = zbus::Proxy::new(
        conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    .map_err(|err| Error::Session(format!("logind manager proxy: {err}")))?;

    let path: zbus::zvariant::OwnedObjectPath = manager
        .call("GetSessionByPID", &(std::process::id()))
        .await
        .map_err(|err| Error::Session(format!("GetSessionByPID: {err}")))?;

    let session = zbus::Proxy::new(
        conn,
        "org.freedesktop.login1",
        path.as_str(),
        "org.freedesktop.login1.Session",
    )
    .await
    .map_err(|err| Error::Session(format!("logind session proxy: {err}")))?;

    let id: String = session
        .get_property("Id")
        .await
        .map_err(|err| Error::Session(format!("logind session Id: {err}")))?;
    if id.is_empty() {
        return Err(Error::Session(
            "logind returned an empty session id".to_owned(),
        ));
    }
    Ok(id)
}
