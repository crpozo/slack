//! Creating a board, sharing it and deleting it: the pop-ups of the web's `TaskManager.tsx`.

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::api::normalize_for_search;
use slack_core::apps::tasks::{Board, MAX_BOARD_NAME, looks_like_email};
use slack_core::model::{Role, UserProfile};

use super::form::keep_to;
use super::work::{Work, say};
use crate::apps::AppEvent;
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::{avatar, kit};

/// Closes the pop-up this belongs to.
fn closes<V: EventEmitter<AppEvent> + 'static>(
    cx: &Context<V>,
) -> impl Fn(&mut Window, &mut App) + Clone + 'static + use<V> {
    let view = cx.weak_entity();
    move |_, cx| {
        let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
    }
}

fn cancel<V: EventEmitter<AppEvent> + 'static>(label: &'static str, cx: &Context<V>) -> AnyElement {
    kit::quiet("cancel", label)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close)))
        .into_any_element()
}

// --- Creating ----------------------------------------------------------------------------

pub struct CreateBoard {
    work: Entity<Work>,
    name: Entity<InputState>,
    busy: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<AppEvent> for CreateBoard {}

impl CreateBoard {
    pub fn new(work: Entity<Work>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = kit::input("e.g. Website launch", "", window, cx);
        name.update(cx, |input, cx| input.focus(window, cx));
        let _typing = cx.subscribe_in(&name, window, |this, input, event, window, cx| {
            match event {
                InputEvent::Change => keep_to(input, MAX_BOARD_NAME, window, cx),
                InputEvent::PressEnter { .. } => this.create(cx),
                _ => return,
            }
            cx.notify();
        });
        Self {
            work,
            name,
            busy: false,
            error: None,
            scroll: ScrollHandle::new(),
            _typing,
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if self.busy || name.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let host = self.work.read(cx).host.clone();
        let api = host.api.clone();
        let asked = async move { api.create_board(&name).await };
        host.ask(asked, cx, |this, answer, cx| match answer {
            Ok(board) => {
                let path = super::path_of(&board.board_id);
                this.work.update(cx, |work, cx| {
                    work.boards.add_board(board);
                    cx.notify();
                });
                // Closing it, nobody would hear the rest.
                cx.emit(AppEvent::Go(path));
                cx.emit(AppEvent::Close);
            }
            Err(err) => {
                this.busy = false;
                this.error = Some(err.message);
                cx.notify();
            }
        });
    }
}

impl Render for CreateBoard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.name.read(cx).value().trim().is_empty();
        let label = if self.busy { "Creating…" } else { "Create" };
        let create = kit::off_if(self.busy || empty, kit::primary("create", label))
            .on_click(cx.listener(|this, _, _, cx| this.create(cx)));
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::field(
                "Name",
                kit::boxed().child(Input::new(&self.name)),
            ))
            .children(self.error.clone().map(|error| kit::told(error, false)));
        let buttons = vec![cancel("Cancel", cx), create.into_any_element()];
        kit::dialog("New board", 384., &self.scroll, body, buttons, closes(cx))
    }
}

// --- Sharing -----------------------------------------------------------------------------

/// The owner shares the board: with the team, or with anyone by email. A new address becomes
/// an account from outside, which sees only what it is invited to.
pub struct ShareBoard {
    work: Entity<Work>,
    board_id: String,
    email: Entity<InputState>,
    query: Entity<InputState>,
    chosen: Vec<String>,
    /// Which of the two is being done.
    inviting: bool,
    sharing: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    people: ScrollHandle,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<AppEvent> for ShareBoard {}

impl ShareBoard {
    pub fn new(
        work: Entity<Work>,
        board_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let email = kit::input("client@company.com", "", window, cx);
        let query = kit::input("Search people…", "", window, cx);
        email.update(cx, |input, cx| input.focus(window, cx));
        let _subscriptions = [
            cx.observe(&work, |_, _, cx| cx.notify()),
            cx.subscribe_in(&email, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.invite(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&query, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            work,
            board_id,
            email,
            query,
            chosen: Vec::new(),
            inviting: false,
            sharing: false,
            error: None,
            scroll: ScrollHandle::new(),
            people: ScrollHandle::new(),
            _subscriptions,
        }
    }

    fn is_busy(&self) -> bool {
        self.inviting || self.sharing
    }

    fn invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().trim().to_owned();
        if self.is_busy() || !looks_like_email(&email) {
            return;
        }
        self.inviting = true;
        self.error = None;
        cx.notify();
        let host = self.work.read(cx).host.clone();
        let (api, id, to) = (host.api.clone(), self.board_id.clone(), email.clone());
        let asked = async move { api.invite_to_board(&id, &to).await };
        host.ask_in(asked, window, cx, move |this, answer, window, cx| {
            this.inviting = false;
            match answer {
                Ok((board, created)) => {
                    let said = match created {
                        true => format!(
                            "Invitation sent to {email}. They'll get an email with a temporary \
                             password."
                        ),
                        false => format!("{email} now has access to \"{}\".", board.name),
                    };
                    this.work.update(cx, |work, cx| {
                        work.boards.put_board(board);
                        say(&work.host, said, cx);
                        cx.notify();
                    });
                    this.email
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
                Err(err) => this.error = Some(err.message),
            }
            cx.notify();
        });
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() || self.chosen.is_empty() {
            return;
        }
        self.sharing = true;
        self.error = None;
        cx.notify();
        let host = self.work.read(cx).host.clone();
        let (api, id) = (host.api.clone(), self.board_id.clone());
        let people = self.chosen.clone();
        let asked = async move { api.add_to_board(&id, &people).await };
        host.ask(asked, cx, |this, answer, cx| match answer {
            Ok(board) => {
                this.work.update(cx, |work, cx| {
                    work.boards.put_board(board);
                    cx.notify();
                });
                cx.emit(AppEvent::Close);
            }
            Err(err) => {
                this.sharing = false;
                this.error = Some(err.message);
                cx.notify();
            }
        });
    }

    fn toggle(&mut self, user_id: &str, cx: &mut Context<Self>) {
        match self.chosen.iter().position(|id| id == user_id) {
            Some(at) => drop(self.chosen.remove(at)),
            None => self.chosen.push(user_id.to_owned()),
        }
        cx.notify();
    }

    /// Everyone but oneself, by name; whoever is already in can't be taken out here.
    fn list(&self, members: &[String], cx: &Context<Self>) -> AnyElement {
        let store = &self.work.read(cx).host.chat.read(cx).store;
        let me = &store.me().user_id;
        let mut everyone: Vec<&UserProfile> =
            store.users().filter(|it| it.user_id != *me).collect();
        everyone.sort_by_cached_key(|it| {
            let name = normalize_for_search(&it.display_name);
            (name, it.user_id.clone())
        });
        let nobody = match everyone.is_empty() {
            true => "Nobody else has signed in yet.",
            false => "No results.",
        };
        let asked = normalize_for_search(self.query.read(cx).value().trim());
        everyone.retain(|it| {
            normalize_for_search(&format!("{} {}", it.display_name, it.email)).contains(&asked)
        });
        let none = everyone.is_empty();
        let rows = everyone.into_iter().enumerate().map(|(ix, person)| {
            let inside = members.contains(&person.user_id);
            let on = inside || self.chosen.contains(&person.user_id);
            let (name, user_id) = (store.name_of(&person.user_id), person.user_id.clone());
            let about = match inside {
                true => "Already a member".to_owned(),
                false => person.email.clone(),
            };
            let row = div()
                .id(("person", ix))
                .px_3()
                .py(px(6.))
                .flex()
                .items_center()
                .gap_3()
                .child(avatar(&name, false, 28.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().min_w_0().truncate().child(name))
                                .children((person.role == Role::Guest).then(super::external)),
                        )
                        .child(kit::small(about).truncate()),
                )
                .child(mark(on).opacity(if inside { 0.5 } else { 1. }));
            match inside {
                true => row,
                false => row
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&user_id, cx))),
            }
        });
        div()
            .id("people")
            .max_h(px(224.))
            .overflow_y_scroll()
            .track_scroll(&self.people)
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .children(rows)
            .children(none.then(|| kit::small(nobody).p_3()))
            .into_any_element()
    }
}

/// Chosen, or not.
fn mark(on: bool) -> gpui::Div {
    let mark = div()
        .flex_none()
        .size(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1();
    match on {
        true => mark
            .border_color(color(theme::PRIMARY))
            .bg(color(theme::PRIMARY))
            .child(icon(Icon::Check, 13.).text_color(color(theme::ON_ACCENT))),
        false => mark.border_color(color(theme::BORDER)),
    }
}

impl Render for ShareBoard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.work.read(cx).boards.board(&self.board_id).cloned();
        // Deleted meanwhile: the pop-up goes with its board.
        let board = board.unwrap_or_default();
        let valid = looks_like_email(self.email.read(cx).value().trim());
        let invite = match self.inviting {
            true => "Inviting…",
            false => "Invite",
        };
        let invite = kit::off_if(self.is_busy() || !valid, kit::primary("invite", invite))
            .on_click(cx.listener(|this, _, window, cx| this.invite(window, cx)));
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                kit::field(
                    "Invite by email",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            kit::boxed()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.email)),
                        )
                        .child(invite),
                )
                .child(kit::small(
                    "People outside the team join as externals: they see only the boards and \
                     private channels they're invited to, nothing else of the team's.",
                )),
            )
            .child(
                kit::field("Or add teammates", kit::search(&self.query))
                    .child(self.list(&board.members, cx)),
            )
            .children(self.error.clone().map(|error| kit::told(error, false)));
        let label = match (self.sharing, self.chosen.len()) {
            (true, _) => "Sharing…".to_owned(),
            (_, 0) => "Share".to_owned(),
            (_, count) => format!("Share ({count})"),
        };
        let off = self.is_busy() || self.chosen.is_empty();
        let share = kit::off_if(off, kit::primary("share", label))
            .on_click(cx.listener(|this, _, _, cx| this.share(cx)));
        kit::dialog(
            format!("Share \"{}\"", board.name),
            448.,
            &self.scroll,
            body,
            vec![cancel("Close", cx), share.into_any_element()],
            closes(cx),
        )
    }
}

// --- Deleting ----------------------------------------------------------------------------

/// It can't be undone, so it asks for the board's own name.
pub struct DeleteBoard {
    work: Entity<Work>,
    board: Board,
    typed: Entity<InputState>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<AppEvent> for DeleteBoard {}

impl DeleteBoard {
    pub fn new(
        work: Entity<Work>,
        board: Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let typed = kit::input("", "", window, cx);
        typed.update(cx, |input, cx| input.focus(window, cx));
        let _typing = cx.subscribe(&typed, |this, _, event, cx| match event {
            InputEvent::PressEnter { .. } => this.delete(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        Self {
            work,
            board,
            typed,
            scroll: ScrollHandle::new(),
            _typing,
        }
    }

    fn matches(&self, cx: &Context<Self>) -> bool {
        self.typed.read(cx).value().trim() == self.board.name
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if !self.matches(cx) {
            return;
        }
        cx.emit(AppEvent::Close);
        self.work
            .update(cx, |work, cx| work.delete_board(&self.board.board_id, cx));
    }
}

/// `1 task`, `3 tasks`
fn plural(count: usize, noun: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{s}")
}

impl Render for DeleteBoard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let work = self.work.read(cx);
        let store = &work.host.chat.read(cx).store;
        let board = &self.board;
        let theirs = (board.owner_id != store.me().user_id).then(|| store.name_of(&board.owner_id));
        let goes = match work.boards.tasks(&board.board_id) {
            Some(tasks) => {
                let files: usize = tasks.iter().map(|task| task.attachments.len()).sum();
                let files = match files {
                    0 => String::new(),
                    files => format!(" and {}", plural(files, "attached file")),
                };
                format!("{}{files}", plural(tasks.len(), "task"))
            }
            None => "All its tasks".to_owned(),
        };
        let linked = store
            .channels()
            .filter(|channel| channel.linked_board_id.as_ref() == Some(&board.board_id));
        let linked: Vec<String> = linked.map(|channel| format!("#{}", channel.name)).collect();
        let unlinked = (!linked.is_empty()).then(|| {
            let stay = if linked.len() == 1 {
                "it stays"
            } else {
                "they stay"
            };
            format!(
                "The link from {} ({stay}, without a board)",
                linked.join(", ")
            )
        });
        let item = |text: String| {
            div()
                .flex()
                .gap_2()
                .text_color(color(theme::MUTED))
                .child("•")
                .child(div().flex_1().min_w_0().child(text))
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .children(theirs.map(|owner| {
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(tint(theme::WARNING, 0.15))
                    .text_size(px(12.))
                    .child(format!("You're deleting {owner}'s board as an admin."))
            }))
            .child(format!(
                "{} and everything on it disappear for every member:",
                board.name
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(item(goes))
                    .children(unlinked.map(item)),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color(theme::DANGER))
                    .child("This can't be undone."),
            )
            .child(kit::field(
                format!("Type {} to confirm", board.name),
                kit::boxed().child(Input::new(&self.typed)),
            ));
        let delete = kit::off_if(
            !self.matches(cx),
            kit::danger("delete-board", "Delete board"),
        )
        .on_click(cx.listener(|this, _, _, cx| this.delete(cx)));
        let buttons = vec![cancel("Cancel", cx), delete.into_any_element()];
        kit::dialog(
            "Delete board",
            384.,
            &self.scroll,
            body,
            buttons,
            closes(cx),
        )
    }
}
