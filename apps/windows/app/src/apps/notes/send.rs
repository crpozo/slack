//! The action items of a call, on their way to a board: which board, and which of them. Whoever
//! an item names does it, if they are on that board. The web's `SendToBoardModal.tsx`.

use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use slack_core::apps::notes::{ActionItem, Draft, MAX_TASKS, Note, action_items, preferred_board};
use slack_core::apps::tasks::Board;
use slack_core::model::UserProfile;
use slack_core::session::data_dir;

use crate::apps::{AppEvent, Host};
use crate::theme::{self, color};
use crate::ui::kit::{self, Picked, Select, small};
use crate::ui::{avatar, tip};

/// The tasks are on their board: the note as it is now.
pub struct Sent(pub Note);

pub struct SendToBoard {
    host: Host,
    note: Note,
    items: Vec<ActionItem>,
    /// Each item as the task it would be on the board that is chosen.
    drafts: Vec<Draft>,
    chosen: Vec<bool>,
    /// `None`: they haven't come.
    boards: Option<Vec<Board>>,
    board: Entity<Select>,
    sending: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _picked: Subscription,
}

impl EventEmitter<AppEvent> for SendToBoard {}

impl crate::apps::Sheet for SendToBoard {}
impl EventEmitter<Sent> for SendToBoard {}

impl SendToBoard {
    /// `boards`: this person's. `None`: the server is asked.
    pub fn new(
        host: Host,
        note: Note,
        boards: Option<Vec<Board>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let items = action_items(&note.notes.summary);
        let board = cx.new(|_| Select::new(Vec::new(), ""));
        let _picked = cx.subscribe(&board, |this, _, _: &Picked, cx| this.redraft(cx));
        let mut this = Self {
            host,
            note,
            // So many as can go at once.
            chosen: (0..items.len()).map(|ix| ix < MAX_TASKS).collect(),
            items,
            drafts: Vec::new(),
            boards: None,
            board,
            sending: false,
            error: None,
            scroll: ScrollHandle::new(),
            _picked,
        };
        match boards {
            Some(boards) => this.offer(boards, cx),
            None => this.load(cx),
        }
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = self.host.api.clone();
        let work = async move { api.boards().await };
        self.host.ask(work, cx, |this, answer, cx| match answer {
            Ok(boards) => this.offer(boards, cx),
            Err(err) => {
                this.boards = Some(Vec::new());
                this.error = Some(err.message);
                cx.notify();
            }
        });
    }

    fn offer(&mut self, boards: Vec<Board>, cx: &mut Context<Self>) {
        let store = &self.host.chat.read(cx).store;
        let last = last_board();
        let people = &self.note.notes.participants;
        let first = preferred_board(&boards, store.channels(), people, last.as_deref());
        let named = boards.iter();
        let named = named.map(|it| (it.board_id.clone(), SharedString::from(it.name.clone())));
        let options: Vec<_> = named.collect();
        self.board.update(cx, |board, cx| {
            board.set_options(options, cx);
            board.set(first.unwrap_or_default(), cx);
        });
        self.boards = Some(boards);
        self.redraft(cx);
    }

    fn board<'a>(&'a self, cx: &Context<Self>) -> Option<&'a Board> {
        let id = self.board.read(cx).value();
        self.boards.iter().flatten().find(|it| it.board_id == id)
    }

    /// The items as tasks for the people of the board.
    fn redraft(&mut self, cx: &mut Context<Self>) {
        let store = &self.host.chat.read(cx).store;
        let board = self.board(cx);
        let here = |user: &&UserProfile| board.is_some_and(|it| it.is_open_to(&user.user_id));
        let people: Vec<UserProfile> = store.users().filter(here).cloned().collect();
        self.drafts = self.items.iter().map(|it| it.draft(&people)).collect();
        cx.notify();
    }

    fn tasks(&self) -> Vec<Draft> {
        let all = self.drafts.iter().zip(&self.chosen);
        let chosen = all.filter(|(_, chosen)| **chosen);
        chosen.map(|(draft, _)| draft.clone()).collect()
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let tasks = self.tasks();
        let Some(board) = self.board(cx).cloned() else {
            return;
        };
        if self.sending || !(1..=MAX_TASKS).contains(&tasks.len()) {
            return;
        }
        self.sending = true;
        self.error = None;
        cx.notify();
        let (api, note) = (self.host.api.clone(), self.note.clone());
        let (id, count) = (board.board_id.clone(), tasks.len());
        let work = async move { api.tasks_from_note(&id, &note, &tasks).await };
        self.host
            .ask(work, cx, move |this, answer, cx| match answer {
                Ok(notes) => {
                    keep_board(&board.board_id);
                    let text = format!("{} added to the {} board", tasks_of(count), board.name);
                    cx.emit(AppEvent::Toast(text));
                    cx.emit(Sent(Note {
                        notes,
                        ..this.note.clone()
                    }));
                    cx.emit(AppEvent::Close);
                }
                Err(err) => {
                    this.sending = false;
                    this.error = Some(err.message);
                    cx.notify();
                }
            });
    }

    // --- Drawing -------------------------------------------------------------------------------

    fn item(&self, ix: usize, draft: &Draft, cx: &Context<Self>) -> AnyElement {
        let on = self.chosen.get(ix).copied().unwrap_or(false);
        let owner = draft.assignee_id.as_deref().map(|id| {
            let name = self.host.name_of(id, cx);
            div()
                .id("owner")
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .tooltip(tip(format!("Assigned to {name}").into()))
                .child(avatar(&name, id == self.host.me(cx), 20.))
                .child(small(name).max_w(px(120.)).truncate())
        });
        let more = (!draft.description.is_empty()).then(|| small(draft.description.clone()));
        div()
            .id(("item", ix))
            .px_2()
            .py(px(6.))
            .flex()
            .items_start()
            .gap_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::HOVER)))
            .child(kit::check("chosen", on, "").flex_none().pt(px(1.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(px(20.))
                    .child(draft.title.clone())
                    .children(more),
            )
            .children(owner)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(chosen) = this.chosen.get_mut(ix) {
                    *chosen = !*chosen;
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}

/// `1 task`, `3 tasks`
pub fn tasks_of(count: usize) -> String {
    match count {
        1 => "1 task".into(),
        count => format!("{count} tasks"),
    }
}

/// The board used last for this, remembered on this computer.
fn file() -> std::io::Result<PathBuf> {
    Ok(data_dir()?.join("notes-board"))
}

fn last_board() -> Option<String> {
    let kept = file().and_then(std::fs::read_to_string).ok()?;
    Some(kept.trim().to_owned())
}

fn keep_board(board_id: &str) {
    // Not remembered; fine.
    let _ = file().and_then(|file| std::fs::write(file, board_id));
}

impl Render for SendToBoard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.chosen.iter().filter(|chosen| **chosen).count();
        let too_many = count > MAX_TASKS;
        let drafts = self.drafts.iter().enumerate();
        let items: Vec<AnyElement> = drafts.map(|(ix, draft)| self.item(ix, draft, cx)).collect();
        let content = match &self.boards {
            None => kit::muted("Loading your boards…"),
            Some(boards) if boards.is_empty() && self.error.is_none() => {
                kit::muted("You aren't on any board yet.")
            }
            Some(_) => div()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    kit::field("Board", self.board.clone()).child(small("New tasks go to To Do.")),
                )
                .child(kit::field(
                    format!("Action items ({count} of {})", self.items.len()),
                    div()
                        .p_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(color(theme::BORDER))
                        .children(items),
                ))
                .children(too_many.then(|| {
                    small(format!(
                        "At most {MAX_TASKS} tasks at a time: untick a few."
                    ))
                    .text_color(color(theme::DANGER))
                })),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(content)
            .children(self.error.clone().map(|error| kit::told(error, false)));
        let label = match self.sending {
            true => "Adding…".to_owned(),
            false => format!("Add {}", tasks_of(count)),
        };
        let off = self.sending || count == 0 || too_many || self.board(cx).is_none();
        let add =
            kit::primary("add-tasks", label).on_click(cx.listener(|this, _, _, cx| this.send(cx)));
        let buttons = vec![
            kit::quiet("cancel", "Cancel")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close)))
                .into_any_element(),
            kit::off_if(off, add).into_any_element(),
        ];
        let view = cx.weak_entity();
        kit::dialog(
            "Send action items to a board",
            560.,
            &self.scroll,
            body,
            buttons,
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
            },
        )
    }
}
