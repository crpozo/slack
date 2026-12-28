//! What the AI wrote of a call, as its card: the same in a conversation and in the panel. The
//! web's `AiNotesCard.tsx`.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use slack_core::apps::notes::{CallNotes, SentToBoard, State, action_items, as_markdown};
use slack_core::model::Role;
use slack_core::store::Store;

use super::button;
use super::send::tasks_of;
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent, now_ms};
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, muted, small, strong};
use crate::ui::message::markdown;
use crate::ui::tip;

/// As wide as it gets in a conversation.
const WIDTH: f32 = 576.;

/// What is asked of a card.
#[derive(Clone, Debug)]
pub enum Asks {
    Copy,
    /// The full notes: to see them, or to fold them.
    Open,
    /// The action items, to a board.
    Send,
    /// Somewhere else, by the web's address: the board they went to.
    Go(String),
}

pub type Ask = Rc<dyn Fn(Asks, &mut Window, &mut App)>;

pub struct CallCard<'a> {
    pub notes: &'a CallNotes,
    /// `Ana & Leo`
    pub people: String,
    /// Who sent the action items to a board.
    pub sent_by: String,
    /// The board they went to can be opened by this person.
    pub board_is_there: bool,
    /// How many action items can be sent. `None`: this person can't.
    pub actions: Option<usize>,
    /// This person's own.
    pub mine: bool,
    pub copied: bool,
    /// The player of the recording.
    pub recording: Option<AnyElement>,
    /// The full notes, once unfolded.
    pub full: Option<AnyElement>,
    pub ask: Ask,
}

/// Who was in the call, as its card says it.
pub fn people_of(notes: &CallNotes, store: &Store) -> String {
    let names = notes.participants.iter().map(|id| store.name_of(id));
    names.collect::<Vec<_>>().join(" & ")
}

/// Who sent the action items to a board; empty: nobody has.
pub fn sender_of(notes: &CallNotes, store: &Store) -> String {
    let sent = notes.sent_to_board.as_ref();
    sent.map_or_else(String::new, |sent| store.name_of(&sent.by))
}

/// The card of a conversation. Its full notes are for the panel; `ask` isn't told of the copies.
pub fn in_chat(
    notes: &CallNotes,
    mine: bool,
    recording: Option<AnyElement>,
    chat: &Entity<Chat>,
    ask: impl Fn(Asks, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let store = &chat.read(cx).store;
    let guest = store.me().role == Role::Guest;
    let ready = notes.status == State::Ready && notes.sent_to_board.is_none();
    let (summary, says) = (notes.summary.clone(), chat.clone());
    CallCard {
        notes,
        people: people_of(notes, store),
        sent_by: sender_of(notes, store),
        board_is_there: !guest,
        actions: (ready && !guest).then(|| action_items(&notes.summary).len()),
        mine,
        copied: false,
        recording,
        full: None,
        ask: Rc::new(move |asks, window, cx| match asks {
            Asks::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(summary.clone()));
                says.update(cx, |_, cx| cx.emit(ChatEvent::Toast("Copied".into())));
            }
            asks => ask(asks, window, cx),
        }),
    }
    .draw()
    .w(px(WIDTH))
    .max_w_full()
}

impl CallCard<'_> {
    fn on(&self, asks: Asks) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let ask = self.ask.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| ask(asks.clone(), window, cx)
    }

    pub fn draw(mut self) -> Div {
        let notes = self.notes;
        let (recording, full) = (self.recording.take(), self.full.take());
        let copy = (notes.status == State::Ready).then(|| {
            let (glyph, says) = match self.copied {
                true => (Icon::Check, "Copied"),
                false => (Icon::Copy, "Copy the notes as markdown"),
            };
            kit::tool("copy-notes", glyph, says).on_click(self.on(Asks::Copy))
        });
        let content = match notes.status {
            State::Ready => self.written(full),
            State::Failed => {
                let error = notes.error.clone();
                muted(error.unwrap_or_else(|| "The notes couldn't be generated.".into()))
            }
            State::Pending if notes.is_late(now_ms()) => {
                muted("The notes are taking much longer than usual and may not arrive.")
            }
            State::Pending => muted("Generating notes…"),
        };
        let bar = div()
            .h(px(38.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(icon(Icon::Sparkles, 14.).text_color(color(theme::ACCENT)))
            .child(
                small("AI CALL NOTES")
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(copy);
        let about = div()
            .px_3()
            .py(px(10.))
            .flex()
            .flex_col()
            .gap_2()
            .child(small(format!("{} · {}", self.people, notes.length())))
            .children(recording)
            .child(content);
        div()
            .overflow_hidden()
            .rounded(px(16.))
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(match self.mine {
                true => tint(theme::PRIMARY, 0.1),
                false => color(theme::RAISED),
            })
            .child(bar)
            .child(about)
    }

    fn written(&self, full: Option<AnyElement>) -> Div {
        let notes = self.notes;
        let id = format!("notes-{}", notes.call_id);
        let board = match (&notes.sent_to_board, self.actions) {
            (Some(sent), _) => Some(self.sent(sent)),
            (None, Some(count)) => Some(self.send(count)),
            (None, None) => None,
        };
        let unfold = notes.details.then(|| {
            let (label, glyph) = match full {
                Some(_) => ("Hide full notes", Icon::ChevronUp),
                None => ("Open full notes", Icon::ChevronDown),
            };
            div().flex().child(
                kit::link("full-notes", label)
                    .flex()
                    .items_center()
                    .gap_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(icon(glyph, 13.).text_color(color(theme::ACCENT)))
                    .on_click(self.on(Asks::Open)),
            )
        });
        let warns = "Written by AI from the call's transcript: check names, dates and figures.";
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(markdown(&id, &as_markdown(&notes.summary)))
            .children(board)
            .children(unfold)
            .children(full)
            .child(
                small(warns)
                    .pt_2()
                    .border_t_1()
                    .border_color(color(theme::BORDER)),
            )
    }

    /// What sends the action items; or that there are none.
    fn send(&self, count: usize) -> Div {
        let (label, says) = match count {
            0 => (
                "No action items found",
                "These notes have no Action Items (or Tareas) section".to_owned(),
            ),
            1 => ("Send to Board", "Add its action item to a board".into()),
            count => (
                "Send to Board",
                format!("Add its {count} action items to a board"),
            ),
        };
        let send = button("send-to-board", Icon::Kanban, label).tooltip(tip(says.into()));
        let send = match count {
            0 => kit::off_if(true, send),
            count => send
                .child(
                    small(count.to_string())
                        .px(px(6.))
                        .rounded_full()
                        .bg(tint(theme::PRIMARY, 0.2)),
                )
                .on_click(self.on(Asks::Send)),
        };
        div().flex().child(send)
    }

    /// Where they went, and who sent them.
    fn sent(&self, sent: &SentToBoard) -> Div {
        let name = strong(sent.board_name.clone()).text_size(px(12.));
        let name = match self.board_is_there {
            true => name
                .id("sent-board")
                .cursor_pointer()
                .text_color(color(theme::ACCENT))
                .on_click(self.on(Asks::Go(format!("/app/tasks/{}", sent.board_id))))
                .into_any_element(),
            // Deleted since, or not this person's: there is nothing to open.
            false => name.into_any_element(),
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .child(icon(Icon::Check, 13.).text_color(color(theme::ONLINE)))
            .child(small(format!("{} sent to", tasks_of(sent.count as usize))))
            .child(name)
            .child(small(format!("by {}", self.sent_by)))
    }
}
