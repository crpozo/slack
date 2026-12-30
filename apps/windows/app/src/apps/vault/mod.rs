//! The Vault (`/app/vault`): the team's passwords and keys. Closed until the PIN is right; then
//! the list of what this person may see, to reveal, copy, change, share and delete. The web's
//! `VaultView.tsx`.
//!
//! What is open is kept in [`lock`], for fifteen minutes and for all of the app; the list and
//! any password revealed go with the page, or as soon as it closes.

#[cfg_attr(target_os = "linux", path = "clipboard_linux.rs")]
mod clipboard;
mod form;
#[cfg_attr(target_os = "linux", path = "hello_linux.rs")]
mod hello;
mod lock;
mod password;
mod pin;
mod share;

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, ClickEvent, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window,
    div, px, uniform_list,
};
use gpui_base::Scrollbar;
use gpui_base::input::{InputEvent, InputState};
use slack_core::api::normalize_for_search;
use slack_core::apps::vault::{Refused, Secret, Why, find, newest_first};
use slack_core::model::dm_members;

use super::{AppEvent, Host, Page};
use crate::assets::{Icon, icon};
use crate::chat::ChatEvent;
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, Picked, Select};
use crate::ui::{open_link, tip};
use form::{FormEvent, ResetPin, SecretForm};
use lock::{Lock, LockEvent};
use password::{Password, launch};
use pin::Door;

pub use password::SecretCard;
pub use share::ShareFromVault;

const ROW: f32 = 64.;

/// `Host::ask`, for what the Vault answers: its refusals say more than an error.
fn ask<V: 'static, T: Send + 'static>(
    host: &Host,
    work: impl Future<Output = Result<T, Refused>> + Send + 'static,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, Result<T, Refused>, &mut Context<V>) + 'static,
) {
    host.ask(async move { Ok(work.await) }, cx, |this, answer, cx| {
        if let Ok(answer) = answer {
            then(this, answer, cx);
        }
    });
}

/// The same, for what then needs the window.
fn ask_in<V: 'static, T: Send + 'static>(
    host: &Host,
    work: impl Future<Output = Result<T, Refused>> + Send + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, Result<T, Refused>, &mut Window, &mut Context<V>) + 'static,
) {
    let work = async move { Ok(work.await) };
    host.ask_in(work, window, cx, |this, answer, window, cx| {
        if let Ok(answer) = answer {
            then(this, answer, window, cx);
        }
    });
}

/// `#project`, or `@Ana`.
fn label_of(host: &Host, channel_id: &str, cx: &App) -> String {
    let label = host.chat.read(cx).store.label_of(channel_id);
    match dm_members(channel_id) {
        Some(_) => format!("@{label}"),
        None => format!("#{label}"),
    }
}

/// How many columns fit, by the width of the window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    /// The user is only copied, and the link is an icon.
    Narrow,
    /// The project goes under the name.
    Middle,
    Wide,
}

impl Room {
    fn of(window: &Window) -> Self {
        let width = window.viewport_size().width;
        match () {
            () if width < px(960.) => Self::Narrow,
            () if width < px(1240.) => Self::Middle,
            () => Self::Wide,
        }
    }

    fn user(self) -> f32 {
        if self == Self::Wide { 200. } else { 150. }
    }

    fn password(self) -> f32 {
        if self == Self::Narrow { 210. } else { 260. }
    }

    fn actions(self) -> f32 {
        if self == Self::Narrow { 128. } else { 68. }
    }
}

const PROJECT: f32 = 150.;
const LINK: f32 = 92.;

fn column(width: f32) -> Div {
    div().flex_none().w(px(width)).min_w_0()
}

pub struct Vault {
    host: Host,
    lock: Entity<Lock>,
    /// While it is closed.
    door: Option<Entity<Door>>,
    query: Entity<InputState>,
    project: Entity<Select>,
    /// The newest first.
    secrets: Vec<Secret>,
    /// The ones that match, by their place in `secrets`.
    found: Vec<usize>,
    /// What the channel of each is called.
    labels: HashMap<String, String>,
    passwords: HashMap<String, (Entity<Password>, Subscription)>,
    loading: bool,
    error: Option<String>,
    sheet: Option<(AnyView, Subscription)>,
    /// It is a new secret being written: that can be saved with the Vault closed.
    creating: bool,
    /// About to be: it is asked first.
    deleting: Option<Secret>,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 5],
}

impl EventEmitter<AppEvent> for Vault {}

impl Page for Vault {
    fn reconnected(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
    }

    fn dismiss(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.sheet.take().is_some() || self.deleting.take().is_some() {
            cx.notify();
            return true;
        }
        let mut hidden = false;
        for (password, _) in self.passwords.values() {
            hidden |= password.update(cx, |password, cx| password.hide(cx));
        }
        hidden
    }
}

impl Vault {
    /// `path`: only `["vault"]`, as in the web.
    pub fn new(host: Host, _path: &[String], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let lock = Lock::of(&host, cx);
        let looks_for = "Search by name, username, website or channel…";
        let query = kit::input(looks_for, "", window, cx);
        let project = cx.new(|_| Select::new(vec![all_projects()], ""));
        let _subscriptions = [
            cx.subscribe_in(&lock, window, |this, _, event, window, cx| match event {
                LockEvent::Opened => {
                    this.door = None;
                    this.load(cx);
                }
                LockEvent::Closed => this.shut(window, cx),
            }),
            cx.subscribe(&query, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search(cx);
                }
            }),
            cx.subscribe(&project, |this, _, _: &Picked, cx| this.search(cx)),
            cx.subscribe(&host.chat, |this, _, event, cx| {
                if matches!(event, ChatEvent::Sidebar) {
                    this.name_channels(cx);
                }
            }),
            // Its time may have ended while the computer slept.
            cx.observe_window_activation(window, |this, _, cx| {
                this.lock.update(cx, |lock, cx| drop(lock.unlocked(cx)));
            }),
        ];
        let mut this = Self {
            host,
            lock,
            door: None,
            query,
            project,
            secrets: Vec::new(),
            found: Vec::new(),
            labels: HashMap::new(),
            passwords: HashMap::new(),
            loading: false,
            error: None,
            sheet: None,
            creating: false,
            deleting: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions,
        };
        let open = this.lock.update(cx, |lock, cx| lock.unlocked(cx));
        match open {
            Some(_) => this.load(cx),
            None => this.shut(window, cx),
        }
        this
    }

    // --- Open and closed -----------------------------------------------------------------

    /// Nothing of the Vault stays: neither on screen nor in memory. Only a new secret half
    /// written, which isn't in it yet.
    fn shut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.creating {
            self.sheet = None;
        }
        self.deleting = None;
        self.loading = false;
        self.error = None;
        self.take(Vec::new(), cx);
        let (host, lock) = (self.host.clone(), self.lock.clone());
        self.door = Some(cx.new(|cx| Door::new(host, lock, window, cx)));
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.lock.update(cx, |lock, cx| lock.unlocked(cx)) else {
            return;
        };
        self.loading = true;
        self.error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.vault_secrets(&open).await };
        ask(&self.host, work, cx, |this, answer, cx| {
            this.loading = false;
            match answer {
                // It closed while they came.
                Ok(_) if this.door.is_some() => {}
                Ok(secrets) => this.take(secrets, cx),
                Err(no) => this.refused(no, |this, says, _| this.error = Some(says), cx),
            }
            cx.notify();
        });
    }

    /// Closes it if that is what the server says; anything else, to `tell`.
    fn refused(
        &mut self,
        no: Refused,
        tell: impl FnOnce(&mut Self, String, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        match no.why {
            Some(Why::VaultLocked) => self.lock.update(cx, |lock, cx| lock.close(cx)),
            _ => tell(self, no.message, cx),
        }
    }

    // --- The list ------------------------------------------------------------------------

    fn take(&mut self, mut secrets: Vec<Secret>, cx: &mut Context<Self>) {
        newest_first(&mut secrets);
        self.secrets = secrets;
        let kept = &self.secrets;
        self.passwords
            .retain(|id, _| kept.iter().any(|secret| secret.secret_id == *id));
        for secret in &self.secrets {
            if let Some((password, _)) = self.passwords.get(&secret.secret_id) {
                password.update(cx, |password, _| password.rename(&secret.name));
                continue;
            }
            let (host, id, name) = (
                self.host.clone(),
                secret.secret_id.clone(),
                secret.name.clone(),
            );
            let password = cx.new(|cx| Password::new(host, id, name, false, cx));
            let says = cx.subscribe(&password, |_, _, event: &AppEvent, cx| {
                cx.emit(event.clone());
            });
            self.passwords
                .insert(secret.secret_id.clone(), (password, says));
        }
        self.labels.clear();
        self.name_channels(cx);
        self.search(cx);
    }

    /// The channels may be renamed, or not have come yet.
    fn name_channels(&mut self, cx: &mut Context<Self>) {
        let ids: BTreeSet<&String> = self.secrets.iter().map(|it| &it.channel_id).collect();
        let labels: HashMap<String, String> = ids
            .into_iter()
            .map(|id| (id.clone(), label_of(&self.host, id, cx)))
            .collect();
        if labels == self.labels {
            return;
        }
        let mut projects: Vec<(String, SharedString)> = labels
            .iter()
            .map(|(id, label)| (id.clone(), label.clone().into()))
            .collect();
        projects.sort_by_cached_key(|(_, label)| normalize_for_search(label));
        projects.insert(0, all_projects());
        let gone = !labels.contains_key(self.project.read(cx).value());
        self.labels = labels;
        self.project.update(cx, |project, cx| {
            project.set_options(projects, cx);
            if gone {
                project.set("", cx);
            }
        });
        self.search(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value();
        let project = self.project.read(cx).value();
        let label = |id: &str| self.labels.get(id).cloned().unwrap_or_default();
        let found = find(&self.secrets, &query, project, label);
        if found != self.found {
            self.found = found;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    // --- Changing it ---------------------------------------------------------------------

    fn open_form(&mut self, editing: Option<Secret>, window: &mut Window, cx: &mut Context<Self>) {
        let (host, lock) = (self.host.clone(), self.lock.clone());
        let creating = editing.is_none();
        let form = cx.new(|cx| SecretForm::new(host, lock, editing, window, cx));
        self.show(form, cx);
        self.creating = creating;
    }

    fn open_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let reset = cx.new(|cx| ResetPin::new(host, window, cx));
        self.show(reset, cx);
    }

    fn show<V: Render + EventEmitter<FormEvent>>(
        &mut self,
        view: Entity<V>,
        cx: &mut Context<Self>,
    ) {
        let events = cx.subscribe(&view, |this: &mut Self, _, event: &FormEvent, cx| {
            match event {
                FormEvent::Close => this.sheet = None,
                FormEvent::Toast(text) => cx.emit(AppEvent::Toast(text.clone())),
                FormEvent::Saved(secret, says) => {
                    this.sheet = None;
                    cx.emit(AppEvent::Toast(says.clone()));
                    // A new one can be saved with the Vault closed meanwhile.
                    if this.door.is_none() {
                        let mut secrets = std::mem::take(&mut this.secrets);
                        secrets.retain(|it| it.secret_id != secret.secret_id);
                        secrets.push(secret.clone());
                        this.take(secrets, cx);
                    }
                }
            }
            cx.notify();
        });
        self.sheet = Some((view.into(), events));
        self.creating = false;
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(secret) = self.deleting.take() else {
            return;
        };
        let Some(open) = self.lock.update(cx, |lock, cx| lock.unlocked(cx)) else {
            return;
        };
        let (api, id) = (self.host.api.clone(), secret.secret_id.clone());
        let work = async move { api.vault_delete(&id, &open).await };
        ask(&self.host, work, cx, move |this, answer, cx| match answer {
            Ok(()) => {
                let mut secrets = std::mem::take(&mut this.secrets);
                secrets.retain(|it| it.secret_id != secret.secret_id);
                this.take(secrets, cx);
                let says = format!("{} deleted from the Vault", secret.name);
                cx.emit(AppEvent::Toast(says));
            }
            Err(no) => this.refused(no, |_, says, cx| cx.emit(AppEvent::Toast(says)), cx),
        });
    }

    fn copy_user(&self, username: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(username));
        cx.emit(AppEvent::Toast("Copied the username".into()));
    }

    // --- Drawing -------------------------------------------------------------------------

    fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let room = Room::of(window);
        let me = self.host.chat.read(cx).store.me().clone();
        range
            .filter_map(|ix| {
                let secret = self.secrets.get(*self.found.get(ix)?)?;
                let mine = secret.is_for(&me.user_id, me.role);
                Some(self.row(ix, secret, mine, room, cx))
            })
            .collect()
    }

    fn row(
        &self,
        ix: usize,
        secret: &Secret,
        mine: bool,
        room: Room,
        cx: &Context<Self>,
    ) -> AnyElement {
        let project = self.labels.get(&secret.channel_id).cloned();
        let project = project.unwrap_or_default();
        let password = self.passwords.get(&secret.secret_id);
        let username = secret.username.clone().filter(|it| !it.is_empty());
        let website = secret.website.clone().filter(|it| !it.is_empty());
        let none = || kit::small("—");
        let copy_user = username.clone().map(|username| {
            let glyph = if room == Room::Narrow {
                Icon::User
            } else {
                Icon::Copy
            };
            kit::tool("copy-user", glyph, "Copy username")
                .on_click(cx.listener(move |this, _, _, cx| this.copy_user(username.clone(), cx)))
        });

        let mut row = div()
            .id(("secret", ix))
            .w_full()
            .h(px(ROW))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .border_t_1()
            .border_color(tint(theme::BORDER, 0.6))
            .child(name_of(secret, (room != Room::Wide).then_some(&project)));
        if room == Room::Wide {
            row = row.child(
                column(PROJECT).flex().child(
                    div()
                        .max_w_full()
                        .px_2()
                        .rounded_md()
                        .bg(color(theme::HOVER))
                        .child(kit::small(project.clone()).truncate()),
                ),
            );
        }
        // In little room it goes with the buttons.
        let (beside, among) = match room {
            Room::Narrow => (None, copy_user),
            _ => (copy_user, None),
        };
        if room != Room::Narrow {
            let user = match &username {
                Some(username) => div()
                    .min_w_0()
                    .truncate()
                    .font_family(crate::ui::MONO)
                    .text_size(px(13.))
                    .child(username.clone()),
                None => none(),
            };
            row = row.child(
                column(room.user())
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(user)
                    .children(beside),
            );
        }
        row = row.child(
            column(room.password()).children(password.map(|(password, _)| password.clone())),
        );
        let opens = match (room, website) {
            (Room::Narrow, Some(website)) => {
                let says = format!("Open {website}");
                Some(
                    kit::tool("launch", Icon::Link, says)
                        .on_click(move |_, _, cx| open_link(&website, cx)),
                )
            }
            (Room::Narrow, None) => None,
            (_, website) => {
                let link = match website {
                    Some(website) => launch(website).into_any_element(),
                    None => none().into_any_element(),
                };
                row = row.child(column(LINK).child(link));
                None
            }
        };
        let changes = mine.then(|| {
            let (edited, deleted) = (secret.clone(), secret.clone());
            [
                kit::tool("edit", Icon::Pencil, "Edit and share").on_click(cx.listener(
                    move |this, _, window, cx| this.open_form(Some(edited.clone()), window, cx),
                )),
                kit::tool("delete", Icon::Trash, "Delete").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.deleting = Some(deleted.clone());
                        cx.notify();
                    },
                )),
            ]
        });
        row.child(
            column(room.actions())
                .flex()
                .justify_end()
                .children(among)
                .children(opens)
                .children(changes.into_iter().flatten()),
        )
        .into_any_element()
    }

    fn heading(room: Room) -> Div {
        let named = |cell: Div, name: &'static str| {
            cell.text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(color(theme::MUTED))
                .child(name)
        };
        let (wide, narrow) = (room == Room::Wide, room == Room::Narrow);
        div()
            .flex_none()
            .h(px(34.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .child(named(div().flex_1().min_w_0(), "NAME"))
            .children(wide.then(|| named(column(PROJECT), "PROJECT")))
            .children((!narrow).then(|| named(column(room.user()), "USERNAME")))
            .child(named(column(room.password()), "PASSWORD"))
            .children((!narrow).then(|| named(column(LINK), "LINK")))
            .child(column(room.actions()))
    }

    fn list(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        if self.secrets.is_empty() {
            if self.loading {
                return kit::loading().into_any_element();
            }
            if let Some(error) = &self.error {
                return kit::empty(Icon::Alert, error.clone(), "")
                    .child(
                        kit::quiet("retry", "Retry")
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .into_any_element();
            }
            let more = "Create one, or type /secret Title Password in a channel.";
            return kit::empty(Icon::Lock, "No secrets yet.", more).into_any_element();
        }
        if self.found.is_empty() {
            return kit::empty(Icon::Search, "No secret matches the search.", "")
                .into_any_element();
        }
        kit::card()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(Self::heading(Room::of(window)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("secrets", self.found.len(), cx.processor(Self::rows))
                            .track_scroll(&self.scroll)
                            .size_full(),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .into_any_element()
    }

    fn contents(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        // Of what couldn't be brought again: what there was is still here.
        let stale = self.error.clone().filter(|_| !self.secrets.is_empty());
        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::small(
                "The team's passwords and API keys, encrypted with AWS KMS and shared per project",
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(kit::search(&self.query).flex_1().min_w_0())
                    .child(div().flex_none().w(px(210.)).child(self.project.clone())),
            )
            .children(stale.map(|error| div().text_color(color(theme::WARNING)).child(error)))
            .child(div().flex_1().min_h_0().child(self.list(window, cx)))
            .into_any_element()
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let header = kit::header(Icon::Lock, "Vault");
        if self.door.is_some() {
            return header;
        }
        let reset = self.host.is_admin(cx).then(|| {
            kit::quiet("reset-pin", "Reset a PIN")
                .on_click(cx.listener(|this, _, window, cx| this.open_reset(window, cx)))
        });
        header
            .children(reset)
            .child(
                kit::quiet("lock", "Lock").on_click(cx.listener(|this, _, _, cx| {
                    this.lock.update(cx, |lock, cx| lock.close(cx));
                })),
            )
            .child(
                kit::primary("create", "Create Secret")
                    .on_click(cx.listener(|this, _, window, cx| this.open_form(None, window, cx))),
            )
    }

    fn confirm(&self, secret: &Secret, window: &Window, cx: &Context<Self>) -> AnyElement {
        let text = format!(
            "Delete {} from the Vault? Nobody will be able to reveal it again, including from \
             cards in the chat.",
            secret.name
        );
        let view = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.deleting = None;
                cx.notify();
            });
        };
        let yes = cx.listener(|this, _: &ClickEvent, _, cx| this.delete(cx));
        kit::over(
            kit::confirm("Delete secret", text, "Delete", yes, close),
            window,
        )
    }
}

fn all_projects() -> (String, SharedString) {
    (String::new(), "All projects".into())
}

/// The name, who saved it and with how many it is shared; `project`, if it has no column.
fn name_of(secret: &Secret, project: Option<&String>) -> Div {
    let shared = match secret.allowed_user_ids.len() {
        0 => "only them".to_owned(),
        1 => "+1 person".to_owned(),
        others => format!("+{others} people"),
    };
    let by = secret.created_by_name.clone().unwrap_or_default();
    let about = match project {
        Some(project) => format!("{project} · {by} · {shared}"),
        None => format!("{by} · {shared}"),
    };
    let badge = div()
        .flex_none()
        .size(px(34.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .border_1()
        .border_color(tint(theme::PRIMARY, 0.4))
        .bg(tint(theme::PRIMARY, 0.15))
        .child(icon(Icon::Lock, 15.).text_color(color(theme::ACCENT)));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_3()
        .child(badge)
        .child(
            div()
                .id("name")
                .flex_1()
                .min_w_0()
                // A long one is cut.
                .tooltip(tip(secret.name.clone().into()))
                .child(
                    kit::strong(secret.name.clone())
                        .line_height(px(17.))
                        .line_clamp(2),
                )
                .child(kit::small(about).truncate()),
        )
}

impl Render for Vault {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.door {
            Some(door) => door.clone().into_any_element(),
            None => self.contents(window, cx),
        };
        let sheet = self.sheet.as_ref();
        let sheet = sheet.map(|(view, _)| kit::over(view.clone(), window));
        let deleting = self.deleting.as_ref();
        let deleting = deleting.map(|secret| self.confirm(secret, window, cx));
        kit::page(self.header(cx), body)
            .children(sheet)
            .children(deleting)
    }
}
