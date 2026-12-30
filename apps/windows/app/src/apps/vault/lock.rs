//! What the PIN opens. As in the web, once is enough for fifteen minutes: for the page, for
//! what is shared from the chat and for the chat's cards. So it outlives the page, but it is
//! only the server's token, in memory, and it goes when its time is over, with the Lock
//! button, or when the person signs out.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, Global, Subscription, Task,
};
use slack_core::apps::vault::Unlocked;

use crate::apps::Host;
use crate::chat::{ChatEvent, now_ms};

pub enum LockEvent {
    Opened,
    /// Whoever has something of the Vault on screen, or in memory, lets go of it.
    Closed,
}

pub struct Lock {
    open: Option<Unlocked>,
    ends: Option<Task<()>>,
    /// Whose it is: another session starts with it closed.
    chat: EntityId,
    _leaving: Subscription,
}

struct Kept(Entity<Lock>);

impl Global for Kept {}

impl EventEmitter<LockEvent> for Lock {}

impl Lock {
    pub fn of(host: &Host, cx: &mut App) -> Entity<Self> {
        let kept = cx.try_global::<Kept>().map(|kept| kept.0.clone());
        if let Some(lock) = kept
            && lock.read(cx).chat == host.chat.entity_id()
        {
            return lock;
        }
        let lock = cx.new(|cx| Self {
            open: None,
            ends: None,
            chat: host.chat.entity_id(),
            _leaving: cx.subscribe(&host.chat, |this: &mut Self, _, event, cx| {
                if matches!(event, ChatEvent::SignOut | ChatEvent::SessionExpired) {
                    this.close(cx);
                }
            }),
        });
        cx.set_global(Kept(lock.clone()));
        lock
    }

    pub fn open(&mut self, unlocked: Unlocked, cx: &mut Context<Self>) {
        let left = u64::try_from(unlocked.expires_at - now_ms()).unwrap_or(0);
        self.ends = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(left))
                .await;
            let _ = this.update(cx, |this, cx| this.close(cx));
        }));
        self.open = Some(unlocked);
        cx.emit(LockEvent::Opened);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            self.ends = None;
            cx.emit(LockEvent::Closed);
        }
    }

    /// What to ask the server with, while it is open. A computer that slept through the end
    /// finds it here.
    pub fn unlocked(&mut self, cx: &mut Context<Self>) -> Option<Unlocked> {
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.expires_at <= now_ms())
        {
            self.close(cx);
        }
        self.open.clone()
    }
}
