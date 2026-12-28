//! The board of a project's channel beside its conversation: the web's `ChannelBoardPane.tsx`.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};

use super::board::BoardView;
use super::work::Work;
use crate::apps::{AppEvent, Host};
use crate::assets::Icon;
use crate::theme::{self, color};
use crate::ui::{icon_button, kit, tip};

/// It says [`AppEvent::Close`] for its ✕ and [`AppEvent::Go`] for "Open full view".
pub struct BoardPane {
    /// Whose it is: another conversation has another one, or none.
    pub channel_id: String,
    pub board_id: String,
    work: Entity<Work>,
    board: Option<(Entity<BoardView>, Subscription)>,
    _work: Subscription,
}

impl EventEmitter<AppEvent> for BoardPane {}

impl BoardPane {
    pub fn new(
        host: Host,
        channel_id: String,
        board_id: String,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let work = cx.new(|cx| Work::new(host, cx));
        let _work = cx.observe(&work, |this, _, cx| this.settle(cx));
        Self {
            channel_id,
            board_id,
            work,
            board: None,
            _work,
        }
    }

    /// The board, once it is known that this person sees it, and until they don't.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let there = self.is_open(cx);
        if there && self.board.is_none() {
            let (work, board_id) = (self.work.clone(), self.board_id.clone());
            let board = cx.new(|cx| BoardView::new(work, board_id, true, cx));
            let events = cx.subscribe(&board, |_, _, event: &AppEvent, cx| {
                cx.emit(event.clone());
            });
            self.board = Some((board, events));
        } else if !there {
            self.board = None;
        }
        cx.notify();
    }

    fn is_open(&self, cx: &Context<Self>) -> bool {
        let work = self.work.read(cx);
        let board = work.boards.board(&self.board_id);
        board.is_some_and(|board| board.is_open_to(work.host.me(cx)))
    }

    /// Something of it is over the window: a video of the conversation makes room.
    pub fn is_covering(&self, cx: &gpui::App) -> bool {
        self.board
            .as_ref()
            .is_some_and(|(board, _)| board.read(cx).is_covering())
    }

    /// Escape. False: there was nothing to close.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.board {
            Some((board, _)) => board.update(cx, |board, cx| board.dismiss(cx)),
            None => false,
        }
    }
}

fn notice(says: &'static str, more: &'static str) -> AnyElement {
    kit::empty(Icon::Kanban, says, more).into_any_element()
}

impl Render for BoardPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match (&self.board, self.work.read(cx).loaded) {
            (Some((board, _)), _) => board.clone().into_any_element(),
            (None, false) => notice("Loading board…", ""),
            (None, true) => notice(
                "This board isn't shared with you",
                "Ask the board's owner to share it, or it may have been deleted.",
            ),
        };
        let path = super::path_of(&self.board_id);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(theme::BACKGROUND))
            .child(
                div()
                    .flex_none()
                    .h(px(48.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .child("📊")
                    .child(kit::strong("Project board").flex_1().min_w_0().truncate())
                    .child(
                        kit::small("Open full view")
                            .id("full-view")
                            .flex_none()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(color(theme::HOVER)))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(AppEvent::Go(path.clone()));
                            })),
                    )
                    .child(
                        icon_button("close-board", Icon::Close, 16.)
                            .tooltip(tip("Close the board".into()))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(content))
    }
}
