//! The Task Manager: the boards one has and is given, and one of them open. The web's
//! `TaskManager.tsx`. The same board is shown beside a project's conversation ([`BoardPane`]),
//! and a channel's hours are here too ([`TimeLog`]).

mod board;
mod client_hours;
mod details;
mod files;
mod form;
mod hours;
mod new_task;
mod pane;
mod sheets;
mod work;

use gpui::{
    AnyElement, AnyView, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use slack_core::apps::tasks::Board;
use slack_core::model::Role;

use crate::apps::{AppEvent, Host, Page};
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, Picked, Select};

use board::BoardView;
use sheets::CreateBoard;
use work::Work;

pub use form::keep_to;
pub use hours::TimeLog;
pub use pane::BoardPane;

/// With less window than this the list of boards is a field in the bar.
const WIDE: f32 = 1024.;

/// Where a board is, as in the web.
fn path_of(board_id: &str) -> String {
    format!("/app/tasks/{board_id}")
}

/// Someone from outside the team, who only sees what they are invited to.
fn external() -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(4.))
        .bg(tint(theme::WARNING, 0.2))
        .text_size(px(10.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(theme::WARNING))
        .child("EXTERNAL")
}

pub struct Tasks {
    host: Host,
    work: Entity<Work>,
    /// The one the address asks for. `None`: the first.
    wanted: Option<String>,
    board: Option<(Entity<BoardView>, Subscription)>,
    /// To choose a board in a narrow window.
    choice: Entity<Select>,
    sheet: Option<(AnyView, Subscription)>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AppEvent> for Tasks {}

impl Tasks {
    pub fn new(host: Host, path: &[String], _: &mut Window, cx: &mut Context<Self>) -> Self {
        let work = cx.new(|cx| Work::new(host.clone(), cx));
        let choice = cx.new(|_| Select::new(Vec::new(), ""));
        let _subscriptions = [
            cx.observe(&work, |this, _, cx| this.settle(cx)),
            cx.subscribe(&choice, |_, _, picked: &Picked, cx| {
                cx.emit(AppEvent::Go(path_of(&picked.0)));
            }),
        ];
        Self {
            host,
            work,
            wanted: path.get(1).cloned(),
            board: None,
            choice,
            sheet: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    /// The board to show: the one asked for, or the first if that one can't be seen.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let work = self.work.read(cx);
        let me = self.host.me(cx);
        let wanted = self.wanted.as_deref().and_then(|id| work.boards.board(id));
        let wanted = wanted.filter(|board| board.is_open_to(me));
        let wanted = wanted.map(|board| board.board_id.clone());
        let first = work.boards.list().first();
        let first = first.map(|board| board.board_id.clone());
        let label = |board: &Board, of: &str| {
            let name = SharedString::from(format!("{}{of}", board.name));
            (board.board_id.clone(), name)
        };
        let mine = work.boards.mine().map(|board| label(board, ""));
        let shared = work.boards.shared().map(|board| label(board, " (shared)"));
        let options: Vec<_> = mine.chain(shared).collect();
        let current = wanted.clone().unwrap_or_default();
        self.choice.update(cx, |choice, cx| {
            choice.set_options(options, cx);
            choice.set(current, cx);
        });
        let open = self
            .board
            .as_ref()
            .map(|(view, _)| view.read(cx).board_id());
        match (&wanted, first) {
            (Some(id), _) if open == Some(id.as_str()) => {}
            (Some(id), _) => {
                let (work, id) = (self.work.clone(), id.clone());
                let view = cx.new(|cx| BoardView::new(work, id, false, cx));
                let events = cx.subscribe(&view, |_, _, event: &AppEvent, cx| {
                    cx.emit(event.clone());
                });
                self.board = Some((view, events));
            }
            (None, first) => {
                self.board = None;
                // It has an address of its own, which comes back through `go`.
                if let Some(id) = first.filter(|id| self.wanted.as_ref() != Some(id)) {
                    cx.emit(AppEvent::Go(path_of(&id)));
                }
            }
        }
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let work = self.work.clone();
        let view = cx.new(|cx| CreateBoard::new(work, window, cx));
        let events = cx.subscribe(&view, |this, _, event: &AppEvent, cx| match event {
            AppEvent::Close => {
                this.sheet = None;
                cx.notify();
            }
            event => cx.emit(event.clone()),
        });
        self.sheet = Some((view.into(), events));
        cx.notify();
    }

    /// From outside the team: they have only what they are invited to.
    fn is_guest(&self, cx: &Context<Self>) -> bool {
        self.host.chat.read(cx).store.me().role == Role::Guest
    }

    // --- Drawing -------------------------------------------------------------------------

    fn list<'a>(
        &self,
        title: &'static str,
        boards: impl Iterator<Item = &'a Board>,
        cx: &Context<Self>,
    ) -> Div {
        let rows = boards.enumerate().map(|(ix, board)| {
            let current = self.wanted.as_deref() == Some(board.board_id.as_str());
            let path = path_of(&board.board_id);
            let row = div()
                .id((title, ix))
                .w_full()
                .h(px(32.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .child(icon(Icon::Kanban, 15.))
                .child(div().min_w_0().truncate().child(board.name.clone()))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(AppEvent::Go(path.clone()));
                }));
            match current {
                true => row
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(tint(theme::PRIMARY, 0.2)),
                false => row
                    .text_color(color(theme::MUTED))
                    .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT))),
            }
        });
        let rows: Vec<_> = rows.collect();
        let none = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                kit::small(title.to_uppercase())
                    .px_2()
                    .pb_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(rows)
            .children(none.then(|| kit::small("None yet").px_2().py_1()))
    }

    fn boards(&self, cx: &Context<Self>) -> AnyElement {
        let boards = &self.work.read(cx).boards;
        let content = div()
            .p_3()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.list("My boards", boards.mine(), cx))
            .child(self.list("Shared with me", boards.shared(), cx));
        div()
            .w(px(224.))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::SIDEBAR))
            .child(kit::scrolls("boards", &self.scroll, content))
            .into_any_element()
    }

    fn content(&self, cx: &Context<Self>) -> AnyElement {
        let work = self.work.read(cx);
        let empty = |says: &'static str, more: &'static str| kit::empty(Icon::Kanban, says, more);
        if !work.loaded {
            return empty("Loading boards…", "").into_any_element();
        }
        if work.boards.list().is_empty() {
            return match self.is_guest(cx) {
                true => empty(
                    "No boards yet",
                    "You'll see a board here as soon as someone invites you to it.",
                )
                .into_any_element(),
                false => empty(
                    "No boards yet",
                    "Create a board to start organizing tasks with your team.",
                )
                .child(
                    kit::primary("first-board", "New board")
                        .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                )
                .into_any_element(),
            };
        }
        match &self.board {
            Some((board, _)) => board.clone().into_any_element(),
            None => empty("Opening board…", "").into_any_element(),
        }
    }
}

impl Page for Tasks {
    fn go(&mut self, path: &[String], _: &mut Window, cx: &mut Context<Self>) {
        self.wanted = path.get(1).cloned();
        self.settle(cx);
    }

    // `heard` and `reconnected` are `Work`'s: a board is also open beside a conversation,
    // where there is no page to hear for it.

    fn dismiss(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.sheet.take().is_some() {
            cx.notify();
            return true;
        }
        match &self.board {
            Some((board, _)) => board.update(cx, |board, cx| board.dismiss(cx)),
            None => false,
        }
    }
}

impl Render for Tasks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let any = !self.work.read(cx).boards.list().is_empty();
        let wide = window.viewport_size().width >= px(WIDE);
        let header = kit::header(Icon::Kanban, "Task Manager")
            .children(
                (any && !wide).then(|| div().w(px(208.)).flex_none().child(self.choice.clone())),
            )
            .children((!self.is_guest(cx)).then(|| {
                kit::quiet("new-board", "New board")
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))
            }));
        let body = div()
            .size_full()
            .flex()
            .children((any && wide).then(|| self.boards(cx)))
            .child(div().flex_1().min_w_0().h_full().child(self.content(cx)));
        kit::page(header, body).children(
            self.sheet
                .as_ref()
                .map(|(sheet, _)| kit::over(sheet.clone(), window)),
        )
    }
}
