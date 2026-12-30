//! The apps beside the chat: boards, the calendar, the Vault… One at a time takes the place
//! of the conversation, and it exists only while it is open: closing it frees all of it.

pub mod assistant;
pub mod calendar;
pub mod insights;
pub mod music;
pub mod news;
pub mod notes;
pub mod sales;
pub mod skills;
pub mod tasks;
pub mod team;
pub mod vault;

use std::future::Future;

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, EventEmitter, Render, Subscription, Window,
};
use serde_json::Value;
use slack_core::Background;
use slack_core::api::{Api, ApiError};
use slack_core::model::Attachment;

use crate::chat::Chat;
use crate::ui::images::Images;

/// What an app works with.
#[derive(Clone)]
pub struct Host {
    pub chat: Entity<Chat>,
    pub images: Entity<Images>,
    pub api: Api,
    pub background: Background,
}

impl Host {
    /// Does `work` on the background thread and goes on in the view, if it still exists.
    pub fn ask<V: 'static, T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, ApiError>> + Send + 'static,
        cx: &mut Context<V>,
        then: impl FnOnce(&mut V, Result<T, ApiError>, &mut Context<V>) + 'static,
    ) {
        let answer = self.background.run(work);
        cx.spawn(async move |this, cx| {
            // Dropped only when the app is closing.
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| then(this, answer, cx));
        })
        .detach();
    }

    /// The same, for what then needs the window: a field's text, the focus.
    pub fn ask_in<V: 'static, T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, ApiError>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
        then: impl FnOnce(&mut V, Result<T, ApiError>, &mut Window, &mut Context<V>) + 'static,
    ) {
        let answer = self.background.run(work);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update_in(cx, |this, window, cx| then(this, answer, window, cx));
        })
        .detach();
    }

    pub fn me<'a>(&self, cx: &'a App) -> &'a str {
        &self.chat.read(cx).store.me().user_id
    }

    pub fn name_of(&self, user_id: &str, cx: &App) -> String {
        self.chat.read(cx).store.name_of(user_id)
    }

    pub fn is_admin(&self, cx: &App) -> bool {
        self.chat.read(cx).store.me().role == slack_core::model::Role::Admin
    }
}

/// What an app, or a sheet, asks of the window.
#[derive(Clone, Debug)]
pub enum AppEvent {
    /// Something short to say.
    Toast(String),
    /// Another place of this app, by the web's address: `/app/<channel>`, `/app/tasks/<board>`.
    Go(String),
    /// Shows a file as the chat does.
    View(Attachment),
    /// Only of a sheet: it is done.
    Close,
}

/// Something of an app over the conversation.
pub trait Sheet: Render + EventEmitter<AppEvent> {
    /// Escape. True: it had something of its own to close, and stays.
    fn leaving(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        false
    }
}

/// A page of its own in the place of the conversation.
pub trait Page: Render + EventEmitter<AppEvent> {
    /// Another address of the same app, in its parts: `["tasks", "b_1"]`.
    fn go(&mut self, _path: &[String], _window: &mut Window, _cx: &mut Context<Self>) {}

    /// What comes after the `?` of an address.
    fn asked(&mut self, _query: &str, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// An event of the server's that isn't the chat's: `board.updated`, `calendar.…`.
    fn heard(&mut self, _kind: &str, _event: &Value, _cx: &mut Context<Self>) {}

    /// The connection came back: what happened meanwhile wasn't heard.
    fn reconnected(&mut self, _cx: &mut Context<Self>) {}

    /// Escape. False: there was nothing to close.
    fn dismiss(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        false
    }
}

type Go = Box<dyn Fn(&[String], &mut Window, &mut App)>;
type Asked = Box<dyn Fn(&str, &mut Window, &mut App)>;
type Heard = Box<dyn Fn(&str, &Value, &mut App)>;

/// The page that is open.
pub struct Desk {
    /// `/app/tasks/b_1`
    pub path: String,
    pub view: AnyView,
    go: Go,
    asked: Asked,
    heard: Heard,
    reconnected: Box<dyn Fn(&mut App)>,
    dismiss: Box<dyn Fn(&mut Window, &mut App) -> bool>,
    _events: Subscription,
}

impl Desk {
    pub fn new<P: Page>(
        path: &str,
        page: Entity<P>,
        window: &mut Window,
        cx: &mut App,
        tell: impl Fn(&AppEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let _events = window.subscribe(&page, cx, move |_, event: &AppEvent, window, cx| {
            tell(event, window, cx)
        });
        let (go, heard, back, dismiss) = (page.clone(), page.clone(), page.clone(), page.clone());
        let asked = page.clone();
        Self {
            path: path.to_owned(),
            view: page.into(),
            go: Box::new(move |path, window, cx| {
                go.update(cx, |page, cx| page.go(path, window, cx))
            }),
            asked: Box::new(move |query, window, cx| {
                asked.update(cx, |page, cx| page.asked(query, window, cx))
            }),
            heard: Box::new(move |kind, event, cx| {
                heard.update(cx, |page, cx| page.heard(kind, event, cx))
            }),
            reconnected: Box::new(move |cx| back.update(cx, |page, cx| page.reconnected(cx))),
            dismiss: Box::new(move |window, cx| {
                dismiss.update(cx, |page, cx| page.dismiss(window, cx))
            }),
            _events,
        }
    }

    /// The page at `path`, or `None` if there is none here.
    pub fn open(
        path: &str,
        host: Host,
        window: &mut Window,
        cx: &mut App,
        tell: impl Fn(&AppEvent, &mut Window, &mut App) + 'static,
    ) -> Option<Self> {
        let parts = parts(path);
        match parts.first()?.as_str() {
            "tasks" => {
                let page = cx.new(|cx| tasks::Tasks::new(host, &parts, window, cx));
                Some(Self::new(path, page, window, cx, tell))
            }
            "calendar" => {
                let page = cx.new(|cx| calendar::Calendar::new(host, &parts, window, cx));
                Some(Self::new(path, page, window, cx, tell))
            }
            "notes" => {
                let page = cx.new(|cx| notes::Notes::new(host, &parts, window, cx));
                Some(Self::new(path, page, window, cx, tell))
            }
            "sales" => {
                let page = cx.new(|cx| sales::Sales::new(host, &parts, "", window, cx));
                Some(Self::new(path, page, window, cx, tell))
            }
            "skills" => {
                let page = cx.new(|cx| skills::Skills::new(host, &parts, window, cx));
                Some(Self::new(path, page, window, cx, tell))
            }
            "vault" => {
                let page = cx.new(|cx| vault::Vault::new(host, &parts, window, cx));
                Some(Self::new(path, page, window, cx, tell))
            }
            "insights" => {
                let page = cx.new(|cx| insights::Insights::new(host, &parts, window, cx));
                Some(Self::new(path, page, window, cx, tell))
            }
            _ => None,
        }
    }

    /// Whether `path` is another place of the same app.
    pub fn has(&self, path: &str) -> bool {
        parts(path).first() == parts(&self.path).first()
    }

    pub fn go(&mut self, path: &str, window: &mut Window, cx: &mut App) {
        self.path = path.to_owned();
        (self.go)(&parts(path), window, cx);
        self.ask(window, cx);
    }

    /// Tells the page what its address asks for, if anything.
    pub fn ask(&self, window: &mut Window, cx: &mut App) {
        if let Some((_, query)) = self.path.split_once('?') {
            (self.asked)(query, window, cx);
        }
    }

    pub fn heard(&self, kind: &str, event: &Value, cx: &mut App) {
        (self.heard)(kind, event, cx);
    }

    pub fn reconnected(&self, cx: &mut App) {
        (self.reconnected)(cx);
    }

    pub fn dismiss(&self, window: &mut Window, cx: &mut App) -> bool {
        (self.dismiss)(window, cx)
    }
}

/// `/app/tasks/b_1` → `["tasks", "b_1"]`
fn parts(path: &str) -> Vec<String> {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let path = path.strip_prefix("/app").unwrap_or(path);
    path.split('/')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_in_its_parts() {
        assert_eq!(parts("/app/tasks/b_1?task=t_2"), ["tasks", "b_1"]);
        assert_eq!(parts("/app/calendar"), ["calendar"]);
        assert!(parts("/app").is_empty());
    }
}
