//! The boards and tasks on screen, and what is asked of the server about them. What the person
//! does shows at once; what the server refuses is put back, and why is said.

use gpui::{App, Context, Subscription};
use slack_core::apps::tasks::{Boards, Status, TaskChange, TaskDraft};
use slack_core::model::Attachment;

use crate::apps::Host;
use crate::chat::{ChatEvent, now_ms};

/// Something short to say, where the chat says it.
pub fn say(host: &Host, text: impl Into<String>, cx: &mut App) {
    let text = text.into();
    host.chat
        .update(cx, |_, cx| cx.emit(ChatEvent::Toast(text)));
}

pub struct Work {
    pub host: Host,
    pub boards: Boards,
    /// The list of boards came, or it couldn't.
    pub loaded: bool,
    _chat: Subscription,
}

impl Work {
    /// It hears the server by itself: a board is also shown beside a conversation.
    pub fn new(host: Host, cx: &mut Context<Self>) -> Self {
        let _chat = cx.subscribe(&host.chat, |this, _, event, cx| match event {
            ChatEvent::App(kind, event) => {
                if this.boards.apply(kind, event) {
                    cx.notify();
                }
            }
            // Names, and which channels are of which board.
            ChatEvent::Sidebar => cx.notify(),
            ChatEvent::Back => this.reload(cx),
            _ => {}
        });
        let mut this = Self {
            boards: Boards::new(host.me(cx)),
            host,
            loaded: false,
            _chat,
        };
        this.load_boards(cx);
        this
    }

    fn say(&self, text: impl Into<String>, cx: &mut Context<Self>) {
        say(&self.host, text, cx);
    }

    // --- Boards --------------------------------------------------------------------------

    pub fn load_boards(&mut self, cx: &mut Context<Self>) {
        let api = self.host.api.clone();
        let asked = async move { api.boards().await };
        self.host.ask(asked, cx, |this, answer, cx| {
            this.loaded = true;
            match answer {
                Ok(list) => this.boards.set_list(list),
                Err(err) => this.say(err.message, cx),
            }
            cx.notify();
        });
    }

    pub fn load_tasks(&mut self, board_id: &str, cx: &mut Context<Self>) {
        let (api, id) = (self.host.api.clone(), board_id.to_owned());
        let asked = async move { api.board_tasks(&id).await };
        let id = board_id.to_owned();
        self.host.ask(asked, cx, move |this, answer, cx| {
            match answer {
                Ok(tasks) => this.boards.set_tasks(&id, tasks),
                Err(err) => this.say(err.message, cx),
            }
            cx.notify();
        });
    }

    /// Nothing was heard while the connection was gone.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_boards(cx);
        for board_id in self.boards.opened() {
            self.load_tasks(&board_id, cx);
        }
    }

    pub fn rename_board(&mut self, board_id: &str, name: &str, cx: &mut Context<Self>) {
        let Some(before) = self.boards.rename(board_id, name) else {
            return;
        };
        cx.notify();
        let (api, id, name) = (self.host.api.clone(), board_id.to_owned(), name.to_owned());
        let asked = async move { api.rename_board(&id, &name).await };
        let id = board_id.to_owned();
        self.host.ask(asked, cx, move |this, answer, cx| {
            match answer {
                Ok(board) => this.boards.put_board(board),
                Err(err) => {
                    this.boards.rename(&id, &before);
                    this.say(err.message, cx);
                }
            }
            cx.notify();
        });
    }

    pub fn delete_board(&mut self, board_id: &str, cx: &mut Context<Self>) {
        let Some(removed) = self.boards.remove_board(board_id) else {
            return;
        };
        cx.notify();
        let (api, id) = (self.host.api.clone(), board_id.to_owned());
        let asked = async move { api.delete_board(&id).await };
        self.host.ask(asked, cx, move |this, answer, cx| {
            if let Err(err) = answer {
                this.boards.restore_board(removed);
                this.say(err.message, cx);
                cx.notify();
            }
        });
    }

    // --- Tasks ---------------------------------------------------------------------------

    pub fn create_task(&mut self, board_id: &str, draft: TaskDraft, cx: &mut Context<Self>) {
        let pending = self.boards.add_pending(board_id, &draft, now_ms());
        cx.notify();
        let (api, id) = (self.host.api.clone(), board_id.to_owned());
        let asked = async move { api.create_task(&id, &draft).await };
        self.host.ask(asked, cx, move |this, answer, cx| {
            let task = answer.map_err(|err| this.say(err.message, cx)).ok();
            this.boards.settle_pending(&pending, task);
            cx.notify();
        });
    }

    pub fn move_task(&mut self, task_id: &str, status: Status, cx: &mut Context<Self>) {
        let change = TaskChange {
            status: Some(status),
            ..TaskChange::default()
        };
        self.change_task(task_id, change, cx);
    }

    pub fn change_task(&mut self, task_id: &str, change: TaskChange, cx: &mut Context<Self>) {
        let Some(before) = self.boards.change(task_id, &change, now_ms()) else {
            return;
        };
        cx.notify();
        let moved = change.status.is_some();
        let (api, id) = (self.host.api.clone(), task_id.to_owned());
        let asked = async move { api.update_task(&id, &change).await };
        self.host.ask(asked, cx, move |this, answer, cx| {
            match answer {
                Ok(task) => this.boards.put_task(task),
                Err(err) => {
                    match moved {
                        true => this.boards.undo_move(&before),
                        false => this.boards.put_task(before),
                    }
                    this.say(err.message, cx);
                }
            }
            cx.notify();
        });
    }

    /// Files that just got to the server join the ones the task has by now.
    pub fn attach(&mut self, task_id: &str, files: Vec<Attachment>, cx: &mut Context<Self>) {
        let Some(task) = self.boards.task(task_id) else {
            return;
        };
        let mut all = task.attachments.clone();
        all.extend(files);
        self.set_files(task_id, all, cx);
    }

    pub fn detach(&mut self, task_id: &str, key: &str, cx: &mut Context<Self>) {
        let Some(task) = self.boards.task(task_id) else {
            return;
        };
        let mut all = task.attachments.clone();
        all.retain(|file| file.key != key);
        self.set_files(task_id, all, cx);
    }

    fn set_files(&mut self, task_id: &str, files: Vec<Attachment>, cx: &mut Context<Self>) {
        let change = TaskChange {
            attachments: Some(files),
            ..TaskChange::default()
        };
        self.change_task(task_id, change, cx);
    }

    pub fn delete_task(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self
            .boards
            .task(task_id)
            .is_none_or(|task| task.is_pending())
        {
            return;
        }
        let Some(removed) = self.boards.remove_task(task_id) else {
            return;
        };
        cx.notify();
        let (api, id) = (self.host.api.clone(), task_id.to_owned());
        let asked = async move { api.delete_task(&id).await };
        self.host.ask(asked, cx, move |this, answer, cx| {
            if let Err(err) = answer {
                this.boards.restore_task(removed);
                this.say(err.message, cx);
                cx.notify();
            }
        });
    }

    /// Hands it to the AI. How it goes is then heard like any other change.
    pub fn start_ai(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let (api, id) = (self.host.api.clone(), task_id.to_owned());
        let asked = async move { api.start_task_ai(&id).await };
        self.host.ask(asked, cx, |this, answer, cx| {
            match answer {
                Ok(task) => this.boards.put_task(task),
                Err(err) => this.say(err.message, cx),
            }
            cx.notify();
        });
    }
}
