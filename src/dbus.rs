use std::collections::HashMap;

use zbus::Connection;
use zbus::zvariant::Value;

use crate::agent::AgentInterface;
use crate::error::Result;

pub const POLKIT_BUS_NAME: &str = "org.freedesktop.PolicyKit1";
pub const POLKIT_AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
pub const POLKIT_AUTHORITY_INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";

pub async fn system_connection() -> Result<Connection> {
    let connection = zbus::connection::Builder::system()?.build().await?;
    Ok(connection)
}

pub async fn export_agent(
    connection: &Connection,
    object_path: &str,
    agent: AgentInterface,
) -> Result<()> {
    connection.object_server().at(object_path, agent).await?;
    Ok(())
}

pub async fn remove_agent(connection: &Connection, object_path: &str) -> Result<()> {
    connection
        .object_server()
        .remove::<AgentInterface, _>(object_path)
        .await?;
    Ok(())
}

pub async fn register_agent(
    connection: &Connection,
    session_id: &str,
    locale: &str,
    object_path: &str,
) -> Result<()> {
    let mut details: HashMap<&str, Value<'_>> = HashMap::new();
    details.insert("session-id", Value::from(session_id));
    let subject = ("unix-session", details);

    connection
        .call_method(
            Some(POLKIT_BUS_NAME),
            POLKIT_AUTHORITY_PATH,
            Some(POLKIT_AUTHORITY_INTERFACE),
            "RegisterAuthenticationAgent",
            &(subject, locale, object_path),
        )
        .await?;
    Ok(())
}

pub async fn unregister_agent(
    connection: &Connection,
    session_id: &str,
    object_path: &str,
) -> Result<()> {
    let mut details: HashMap<&str, Value<'_>> = HashMap::new();
    details.insert("session-id", Value::from(session_id));
    let subject = ("unix-session", details);

    connection
        .call_method(
            Some(POLKIT_BUS_NAME),
            POLKIT_AUTHORITY_PATH,
            Some(POLKIT_AUTHORITY_INTERFACE),
            "UnregisterAuthenticationAgent",
            &(subject, object_path),
        )
        .await?;
    Ok(())
}

pub fn is_already_registered(error: &crate::error::Error) -> bool {
    match error {
        crate::error::Error::Dbus(zbus::Error::MethodError(_, detail, _)) => detail
            .as_deref()
            .is_some_and(|detail| detail.contains("already exists")),
        _ => false,
    }
}

/// Return polkitd's unique bus name, or `None` when polkitd is not running.
pub async fn polkitd_owner(connection: &Connection) -> Result<Option<String>> {
    let reply = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(POLKIT_BUS_NAME),
        )
        .await;
    match reply {
        Ok(reply) => {
            let owner: String = reply.body().deserialize()?;
            Ok(Some(owner))
        }
        Err(zbus::Error::MethodError(_, _, _)) => Ok(None),
        Err(err) => Err(err.into()),
    }
}
