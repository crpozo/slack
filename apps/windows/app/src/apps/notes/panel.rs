//! All of one meeting's notes, in a panel from the right: its topic, its card, the recording and
//! the full notes. The web's `NoteDrawer` of `NotesHub.tsx`. It hears the server by itself: it is
//! also opened over a conversation, where there is no page to hear for it.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    px, rgba,
};
use serde_json::Value;
use slack_core::apps::notes::{CallNotes, News, Note, State, action_items, audio_extension};
use slack_core::apps::tasks::Boards;
use slack_core::model::{Attachment, Message, Role};

use super::call::{Asks, CallCard, people_of, sender_of};
use super::details::{FullNotes, Grew};
use super::send::{SendToBoard, Sent};
use super::topic::Picking;
use super::{dot, tag, with};
use crate::apps::{AppEvent, Host};
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent, now_ms};
use crate::theme::{self, color};
use crate::ui::attachments::{self, Actions};
use crate::ui::kit::{self, muted, small, strong};
use crate::ui::when;

const WIDTH: f32 = 672.;
/// How long "Copied" is on its button.
const COPIED: Duration = Duration::from_millis(1500);

/// The note changed here, before the server tells everyone.
pub struct NoteChanged(pub Note);

struct Sheet {
    view: Entity<SendToBoard>,
    _events: [Subscription; 2],
}

/// Says [`AppEvent::Close`] when it is done. It covers the window: drawn with `kit::over`, or as
/// a sheet of the window.
pub struct NotePanel {
    pub(super) host: Host,
    pub(super) note: Note,
    /// How many action items its summary has.
    actions: usize,
    /// This person's.
    boards: Boards,
    boards_loaded: bool,
    /// Its topic is being chosen.
    pub(super) picking: Option<Picking>,
    /// Its minutes, its transcript and the questions, once they are asked for.
    full: Option<(Entity<FullNotes>, Subscription)>,
    sheet: Option<Sheet>,
    copied: Option<Task<()>>,
    /// Until what is being written is given up for lost.
    _late: Option<Task<()>>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AppEvent> for NotePanel {}

impl crate::apps::Sheet for NotePanel {
    fn leaving(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        self.dismiss(cx)
    }
}
impl EventEmitter<NoteChanged> for NotePanel {}

impl NotePanel {
    pub fn new(host: Host, note: Note, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let _subscriptions = [
            cx.subscribe(&host.chat, |this, _, event, cx| match event {
                ChatEvent::App(kind, event) => this.heard(kind, event, cx),
                ChatEvent::Audio if this.note.notes.audio.is_some() => cx.notify(),
                _ => {}
            }),
            // The recording isn't heard any more once it can't be stopped.
            cx.on_release(|this, cx| {
                let Some(file) = this.note.notes.recording() else {
                    return;
                };
                this.host.chat.update(cx, |chat, cx| {
                    let playing = chat.audio().filter(|audio| audio.playing);
                    if playing.is_some_and(|audio| audio.key == file.key) {
                        chat.toggle_audio(&file, cx);
                    }
                });
            }),
        ];
        let mut this = Self {
            boards: Boards::new(host.me(cx)),
            host,
            note,
            actions: 0,
            boards_loaded: false,
            picking: None,
            full: None,
            sheet: None,
            copied: None,
            _late: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.read(cx);
        this.load_boards(cx);
        this
    }

    /// Closes what is open over it. False: nothing was.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.sheet.take().is_some() || self.picking.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    // --- What it knows -------------------------------------------------------------------------

    /// What is worked out of the notes, after they change.
    fn read(&mut self, cx: &mut Context<Self>) {
        let notes = &self.note.notes;
        self.actions = match notes.status {
            State::Ready => action_items(&notes.summary).len(),
            _ => 0,
        };
        let left = notes.late_at() - now_ms();
        let waits = notes.status == State::Pending && left >= 0;
        self._late = waits.then(|| {
            let left = Duration::from_millis(left.unsigned_abs() + 1);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        cx.notify();
    }

    fn load_boards(&mut self, cx: &mut Context<Self>) {
        // Nobody from outside the team sends anything to a board.
        if self.is_guest(cx) {
            return;
        }
        let api = self.host.api.clone();
        let work = async move { api.boards().await };
        self.host.ask(work, cx, |this, answer, cx| {
            // Without them there is only no board to send anything to.
            if let Ok(boards) = answer {
                this.boards.set_list(boards);
                this.boards_loaded = true;
                cx.notify();
            }
        });
    }

    fn is_guest(&self, cx: &Context<Self>) -> bool {
        self.host.chat.read(cx).store.me().role == Role::Guest
    }

    fn heard(&mut self, kind: &str, event: &Value, cx: &mut Context<Self>) {
        if self.boards.apply(kind, event) {
            cx.notify();
        }
        let mine = |channel_id: &str, sk: &str| self.note.is_at(channel_id, sk);
        match News::read(kind, event) {
            Some(News::Changed(channel_id, sk, notes)) if mine(&channel_id, &sk) => {
                self.note.notes = *notes;
                self.read(cx);
            }
            Some(News::Gone(channel_id, sk)) if mine(&channel_id, &sk) => {
                cx.emit(AppEvent::Close);
            }
            _ => {}
        }
    }

    /// What the server answered to something done here.
    pub(super) fn settled(&mut self, notes: CallNotes, cx: &mut Context<Self>) {
        self.note.notes = notes;
        self.read(cx);
        cx.emit(NoteChanged(self.note.clone()));
    }

    // --- What it does --------------------------------------------------------------------------

    fn copy(&mut self, cx: &mut Context<Self>) {
        let summary = self.note.notes.summary.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(summary));
        self.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens the full notes, or folds them.
    fn unfold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.full.take().is_some() {
            return;
        }
        let (host, id) = (self.host.clone(), self.note.notes.call_id.clone());
        let full = cx.new(|cx| FullNotes::new(host, id, window, cx));
        let grew = cx.subscribe(&full, |this, _, _: &Grew, _| this.scroll.scroll_to_bottom());
        self.full = Some((full, grew));
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (host, note) = (self.host.clone(), self.note.clone());
        let boards = Some(self.boards.list().to_vec());
        let view = cx.new(|cx| SendToBoard::new(host, note, boards, window, cx));
        let _events = [
            cx.subscribe(&view, |this, _, event: &AppEvent, cx| match event {
                AppEvent::Close => {
                    this.sheet = None;
                    cx.notify();
                }
                event => cx.emit(event.clone()),
            }),
            cx.subscribe(&view, |this, _, event: &Sent, cx| {
                this.settled(event.0.notes.clone(), cx);
            }),
        ];
        self.sheet = Some(Sheet { view, _events });
        cx.notify();
    }

    fn save_recording(&self, cx: &mut Context<Self>) {
        let Some(file) = self.note.notes.recording() else {
            return;
        };
        let file = Attachment {
            name: format!("{}.{}", file.name, audio_extension(&file.content_type)),
            ..file
        };
        let chat = self.host.chat.clone();
        chat.update(cx, |chat, cx| chat.save_file(&file, cx));
    }

    // --- Drawing -------------------------------------------------------------------------------

    fn header(&self, cx: &Context<Self>) -> Div {
        let notes = &self.note.notes;
        let peer = self.note.peer(self.host.me(cx));
        let peer = peer.map_or_else(String::new, |id| self.host.name_of(id, cx));
        let at = self.note.created_at;
        let day = when::day_label(when::day_of(at), when::day_of(now_ms()));
        let time = when::time_of(at);
        let category = notes.category.map(|category| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(dot(category, 6.))
                .child(small(category.label()))
        });
        let path = format!("/app/{}", self.note.channel_id);
        let go = div()
            .id("open-conversation")
            .flex_none()
            .h(px(30.))
            .px_2()
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::HOVER)))
            .child(small("Open conversation"))
            .child(icon(Icon::ChevronRight, 13.))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(AppEvent::Go(path.clone()))));
        div()
            .flex_none()
            .px_5()
            .py_4()
            .flex()
            .items_start()
            .gap_3()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .children(category)
                            .child(small(format!("{day} · {time} · {}", notes.length()))),
                    )
                    .child(
                        strong(self.note.title(&peer))
                            .text_size(px(18.))
                            .line_height(px(24.)),
                    )
                    .child(muted(with(&peer))),
            )
            .child(go)
            .child(
                kit::tool("close-note", Icon::Close, "Close (Esc)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close))),
            )
    }

    /// The call as it was, if someone in it chose to keep it.
    fn recording(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let file = self.note.notes.recording()?;
        let on = |act: fn(&mut Chat, &Attachment, &mut Context<Chat>)| {
            let chat = self.host.chat.clone();
            Rc::new(move |file: &Attachment, _: &mut Window, cx: &mut App| {
                chat.update(cx, |chat, cx| act(chat, file, cx))
            })
        };
        let (seek, rate) = (self.host.chat.clone(), self.host.chat.clone());
        let actions = Actions {
            view: on(|chat, file, cx| chat.save_file(file, cx)),
            save: on(|chat, file, cx| chat.save_file(file, cx)),
            toggle_audio: on(Chat::toggle_audio),
            seek_audio: Rc::new(move |file, to, _, cx| {
                seek.update(cx, |chat, cx| chat.seek_audio(file, to, cx))
            }),
            cycle_rate: Rc::new(move |_, cx| rate.update(cx, |chat, cx| chat.cycle_rate(cx))),
            audio: self.host.chat.read(cx).audio(),
        };
        // The same player as in a conversation.
        let message = Message {
            attachments: vec![file],
            ..Message::default()
        };
        let player = attachments::render(&message, &actions, &self.host.images, window, cx);
        let save = kit::tool("save-recording", Icon::Download, "Save the recording")
            .on_click(cx.listener(|this, _, _, cx| this.save_recording(cx)));
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(player)
                .child(save),
        )
    }

    fn card(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let recording = self
            .recording(window, cx)
            .map(IntoElement::into_any_element);
        let notes = &self.note.notes;
        let store = &self.host.chat.read(cx).store;
        let guest = store.me().role == Role::Guest;
        let sent = notes.sent_to_board.as_ref();
        let board = sent.and_then(|sent| self.boards.board(&sent.board_id));
        let view = cx.weak_entity();
        CallCard {
            notes,
            people: people_of(notes, store),
            sent_by: sender_of(notes, store),
            board_is_there: !guest && (!self.boards_loaded || board.is_some()),
            actions: (!guest && !self.boards.list().is_empty()).then_some(self.actions),
            mine: self.note.user_id == store.me().user_id,
            copied: self.copied.is_some(),
            recording,
            full: self
                .full
                .as_ref()
                .map(|(full, _)| full.clone().into_any_element()),
            ask: Rc::new(move |asks, window, cx| {
                let _ = view.update(cx, |this, cx| match asks {
                    Asks::Copy => this.copy(cx),
                    Asks::Open => this.unfold(window, cx),
                    Asks::Send => this.send(window, cx),
                    Asks::Go(path) => cx.emit(AppEvent::Go(path)),
                });
            }),
        }
        .draw()
    }
}

impl Render for NotePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tags = &self.note.notes.tags;
        let tags = (!tags.is_empty()).then(|| {
            let tags = tags.iter().map(|it| tag(it).bg(color(theme::BACKGROUND)));
            div().flex().flex_wrap().gap_1().children(tags)
        });
        let content = div()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.topic(cx))
            .children(tags)
            .child(self.card(window, cx));
        let outside = cx.listener(|_, _: &MouseDownEvent, _, cx| cx.emit(AppEvent::Close));
        div()
            .id("note-panel")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_end()
            .bg(rgba(0x00000080))
            .on_mouse_down(MouseButton::Left, outside)
            .child(
                div()
                    .occlude()
                    .w(px(WIDTH))
                    .max_w_full()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::RAISED))
                    .shadow_lg()
                    .child(self.header(cx))
                    .child(div().flex_1().min_h_0().child(kit::scrolls(
                        "note-body",
                        &self.scroll,
                        content,
                    ))),
            )
            // Drawn after the panel: over it.
            .children(self.sheet.as_ref().map(|sheet| sheet.view.clone()))
    }
}
