//! The one WebSocket to API Gateway, on the background thread.

use std::sync::Arc;

use futures::channel::mpsc;

use crate::Background;
use crate::model::{ClientAction, ServerEvent};
use crate::session::TokenSource;

mod task;

use task::{Command, Task};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Open,
    Reconnecting,
}

#[derive(Clone, Debug)]
pub enum Update {
    Status(Status),
    /// The socket is open. After a reconnection, events sent meanwhile are lost:
    /// the interface reads its lists and the open conversation again.
    Opened {
        reconnected: bool,
    },
    Event(Box<ServerEvent>),
    /// Cognito refused the session: sign in again. The connection has stopped.
    SessionExpired,
}

/// Dropping it closes the connection.
pub struct Connection {
    /// The task ends when this does.
    commands: mpsc::UnboundedSender<Command>,
}

impl Connection {
    /// Connects and keeps connected. Updates arrive on the receiver, in order.
    pub fn open(
        background: &Background,
        ws_url: String,
        tokens: Arc<dyn TokenSource>,
    ) -> (Self, mpsc::UnboundedReceiver<Update>) {
        let (commands, orders) = mpsc::unbounded();
        let (updates, receiver) = mpsc::unbounded();
        let task = Task::new(ws_url, tokens, orders, updates);
        // Dropping its result doesn't cancel the task.
        drop(background.run(task.run()));
        (Self { commands }, receiver)
    }

    /// Sends now, or when the socket opens (see `ClientAction::queue_key`).
    pub fn send(&self, action: ClientAction) {
        self.command(Command::Send(action));
    }

    /// Whether the app is in front of the person. Told to the server at once and
    /// with every heartbeat: it decides whether their phone gets a push.
    /// Coming back to the front also proves the socket is alive.
    pub fn set_active(&self, active: bool) {
        self.command(Command::Active(active));
    }

    fn command(&self, command: Command) {
        // It only fails once the session has expired, and `Update` already said so.
        let _ = self.commands.unbounded_send(command);
    }
}
