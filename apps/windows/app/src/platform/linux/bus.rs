//! The one connection to the session's D-Bus. It has a thread of its own, asleep until there is
//! something to read.

use std::sync::OnceLock;

use zbus::Connection;

/// Never closed: the name that makes this the only copy goes with it.
static SESSION: OnceLock<Connection> = OnceLock::new();

pub async fn session() -> zbus::Result<Connection> {
    if let Some(connection) = SESSION.get() {
        return Ok(connection.clone());
    }
    let connection = Connection::session().await?;
    Ok(SESSION.get_or_init(|| connection).clone())
}
