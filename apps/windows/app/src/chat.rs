//! The open session: the state, the connection and what ties them to the
//! window. Views listen to [`ChatEvent`] and draw only what each one names.

use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{Context, EventEmitter, Task};
use slack_core::Background;
use slack_core::model::{ClientAction, GENERAL_CHANNEL_ID, ListOp};
use slack_core::net::{Connection, Status, Update};
use slack_core::session::cache;
use slack_core::store::{Changed, Store};

/// How long a message may wait for the server before it shows as failed.
const SEND_TIMEOUT: Duration = Duration::from_secs(15);
/// Changes are written together: at most this long after the first one.
const SAVE_DELAY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatEvent {
    Sidebar,
    Conversation,
    /// Another conversation is open.
    Opened,
    Status,
    SessionExpired,
    SignOut,
}

pub struct Chat {
    pub store: Store,
    background: Background,
    connection: Option<Connection>,
    status: Status,
    /// The window is in front of the person.
    active: bool,
    /// The end of the open conversation is on screen.
    at_end: bool,
    sending: HashMap<String, Task<()>>,
    saving: Option<Task<()>>,
    _updates: Task<()>,
}

impl EventEmitter<ChatEvent> for Chat {}

pub fn now_ms() -> i64 {
    let now = time::OffsetDateTime::now_utc();
    (now.unix_timestamp_nanos() / 1_000_000) as i64
}

impl Chat {
    pub fn new(
        store: Store,
        background: Background,
        connection: Option<(Connection, UnboundedReceiver<Update>)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (connection, updates) = connection.unzip();
        let _updates = cx.spawn(async move |this, cx| {
            let Some(mut updates) = updates else { return };
            // Asleep until the server says something.
            while let Some(update) = updates.next().await {
                if this
                    .update(cx, |this, cx| this.on_update(update, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let status = match connection {
            Some(_) => Status::Connecting,
            None => Status::Open,
        };
        Self {
            store,
            background,
            connection,
            status,
            active: false,
            at_end: true,
            sending: HashMap::new(),
            saving: None,
            _updates,
        }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn open(&mut self, channel_id: &str, cx: &mut Context<Self>) {
        if self.store.active() == Some(channel_id) {
            return;
        }
        self.store.open(channel_id);
        self.at_end = true;
        self.load_newest();
        cx.emit(ChatEvent::Opened);
        cx.emit(ChatEvent::Sidebar);
        self.viewed(cx);
    }

    /// The conversation to start with: the first of the list, #general.
    pub fn open_first(&mut self, cx: &mut Context<Self>) {
        if self.store.active().is_none() && self.store.channel(GENERAL_CHANNEL_ID).is_some() {
            self.open(GENERAL_CHANNEL_ID, cx);
        }
    }

    pub fn load_older(&mut self) {
        if let Some(action) = self.store.load_older() {
            self.send(action);
        }
    }

    pub fn compose(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(action) = self.store.compose(text, now_ms()) else {
            return false;
        };
        self.transmit(action, cx);
        cx.emit(ChatEvent::Conversation);
        true
    }

    pub fn retry(&mut self, client_id: &str, cx: &mut Context<Self>) {
        if let Some(action) = self.store.retry(client_id) {
            self.transmit(action, cx);
            cx.emit(ChatEvent::Conversation);
        }
    }

    fn transmit(&mut self, action: ClientAction, cx: &mut Context<Self>) {
        let ClientAction::Message { client_id, .. } = &action else {
            return;
        };
        let id = client_id.clone();
        let timeout = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEND_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                this.sending.remove(&id);
                if this.store.fail(&id) {
                    cx.emit(ChatEvent::Conversation);
                }
            });
        });
        self.sending.insert(client_id.clone(), timeout);
        self.send(action);
    }

    fn send(&self, action: ClientAction) {
        if let Some(connection) = &self.connection {
            connection.send(action);
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if let Some(connection) = &self.connection {
            connection.set_active(active);
        }
        if active {
            self.viewed(cx);
        } else if self.saving.take().is_some() {
            self.save();
        }
    }

    pub fn set_at_end(&mut self, at_end: bool, cx: &mut Context<Self>) {
        if self.at_end != at_end {
            self.at_end = at_end;
            self.viewed(cx);
        }
    }

    fn viewing(&self) -> bool {
        self.active && self.at_end
    }

    fn viewed(&mut self, cx: &mut Context<Self>) {
        if !self.viewing() {
            return;
        }
        let (changed, action) = self.store.viewed();
        if let Some(action) = action {
            self.send(action);
        }
        self.tell(changed, cx);
    }

    fn load_newest(&mut self) {
        if self.status == Status::Open
            && let Some(action) = self.store.load_newest()
        {
            self.send(action);
        }
    }

    fn on_update(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Status(status) => {
                if self.status != status {
                    self.status = status;
                    cx.emit(ChatEvent::Status);
                }
            }
            Update::Opened { .. } => {
                self.status = Status::Open;
                self.store.reconnected();
                self.send(ClientAction::Channel { op: ListOp::List });
                self.send(ClientAction::User { op: ListOp::List });
                self.load_newest();
                cx.emit(ChatEvent::Status);
            }
            Update::Event(event) => {
                if let slack_core::model::ServerEvent::MessageNew { client_id, message } = &*event
                    && let Some(id) = client_id.as_ref().or(message.client_id.as_ref())
                {
                    self.sending.remove(id);
                }
                let changed = self.store.apply(*event, self.viewing());
                if changed.unknown_channel {
                    self.send(ClientAction::Channel { op: ListOp::List });
                }
                self.open_first(cx);
                self.tell(changed, cx);
                if changed.conversation {
                    self.viewed(cx);
                }
                if changed != Changed::default() {
                    self.save_soon(cx);
                }
            }
            Update::SessionExpired => cx.emit(ChatEvent::SessionExpired),
        }
    }

    fn tell(&self, changed: Changed, cx: &mut Context<Self>) {
        if changed.sidebar {
            cx.emit(ChatEvent::Sidebar);
        }
        if changed.conversation {
            cx.emit(ChatEvent::Conversation);
        }
    }

    // --- The copy on the device --------------------------------------------------

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() || self.connection.is_none() {
            return;
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |this, _| {
                this.saving = None;
                this.save();
            });
        }));
    }

    fn save(&self) {
        let user_id = self.store.me().user_id.clone();
        let snapshot = self.store.snapshot();
        drop(self.background.run(async move {
            if let Err(err) = cache::save(&user_id, &snapshot) {
                log::warn!("couldn't keep the local copy: {}", err.kind());
            }
        }));
    }

    /// Signing out: nothing of this person is written from now on.
    pub fn close(&mut self) {
        self.saving = None;
        self.connection = None;
    }

    /// The app is closing: nothing runs after this.
    pub fn save_now(&mut self) {
        if self.saving.take().is_some() {
            let _ = cache::save(&self.store.me().user_id, &self.store.snapshot());
        }
    }
}
