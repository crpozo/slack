//! What sales knows and what is being done about it, for the page and its pop-ups.

use std::future::Future;
use std::path::PathBuf;

use gpui::{App, Context, Entity, EventEmitter, Window};
use slack_core::api::ApiError;
use slack_core::apps::sales::book::Book;
use slack_core::apps::sales::{Artifact, State};
use slack_core::dates::now_ms;
use slack_core::files;
use slack_core::session::data_dir;

use crate::apps::{AppEvent, Host};
use crate::chat::ChatEvent;

pub struct Work {
    pub host: Host,
    /// `None`: nothing has come yet.
    pub book: Option<Book>,
    pub loading: bool,
    pub error: Option<String>,
    /// What the assistant is writing, by the key of what was asked: one thing at a time.
    pub running: Option<String>,
    /// This person sees the invented records of the demo.
    pub with_demo: bool,
}

impl EventEmitter<AppEvent> for Work {}

/// Whether the demo shows is remembered on this computer.
fn demo_file() -> std::io::Result<PathBuf> {
    Ok(data_dir()?.join("sales-demo"))
}

fn keep_demo(on: bool) {
    let written = if on { "on" } else { "off" };
    // Not remembered; fine.
    let _ = demo_file().and_then(|file| std::fs::write(file, written));
}

impl Work {
    pub fn new(host: Host) -> Self {
        let kept = demo_file().and_then(std::fs::read_to_string);
        Self {
            host,
            book: None,
            loading: false,
            error: None,
            running: None,
            with_demo: kept.map_or(true, |kept| kept.trim() != "off"),
        }
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.sales().await };
        self.host
            .ask(work, cx, |this, answer, cx| this.loaded(answer, cx));
    }

    fn loaded(&mut self, answer: Result<State, ApiError>, cx: &mut Context<Self>) {
        self.loading = false;
        match answer {
            Ok(state) => {
                self.book = Some(Book::new(state, self.with_demo, now_ms()));
                self.error = None;
            }
            Err(err) => self.error = Some(err.message),
        }
        cx.notify();
    }

    /// Shows or hides the demo, only to this person. Shown when the server has none, it is
    /// brought.
    pub fn show_demo(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        keep_demo(on);
        self.with_demo = on;
        let Some(book) = &mut self.book else {
            return cx.notify();
        };
        book.show_demo(on, now_ms());
        if on && !book.has_demo() {
            self.reset_demo(false, None, cx);
        }
        cx.notify();
    }

    /// The demo as it starts or, with `clear`, without it. `says`: what to say when it is done.
    pub fn reset_demo(&mut self, clear: bool, says: Option<&'static str>, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.reset_sales_demo(clear).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            let said = match &answer {
                Ok(_) => {
                    // To bring it is to want to see it.
                    if !clear {
                        keep_demo(true);
                        this.with_demo = true;
                    }
                    says.map(str::to_owned)
                }
                Err(err) => says.map(|_| err.message.clone()),
            };
            this.loaded(answer, cx);
            if let Some(said) = said {
                cx.emit(AppEvent::Toast(said));
            }
        });
    }

    /// The assistant has finished; `None`: it couldn't.
    pub fn wrote(&mut self, artifact: Option<Artifact>, cx: &mut Context<Self>) {
        self.running = None;
        if let (Some(book), Some(artifact)) = (&mut self.book, artifact) {
            book.put(artifact);
        }
        cx.notify();
    }
}

/// Does `what` and then brings everything again: a change reaches other records too. It goes on
/// if the pop-up that asked for it is closed meanwhile.
pub fn change<V: 'static, T: Send + 'static>(
    work: &Entity<Work>,
    what: impl Future<Output = Result<T, ApiError>> + Send + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, Result<T, ApiError>, &mut Window, &mut Context<V>) + 'static,
) {
    let host = work.read(cx).host.clone();
    let api = host.api.clone();
    let answer = host.background.run(async move {
        let done = what.await?;
        Ok::<_, ApiError>((done, api.sales().await))
    });
    let work = work.downgrade();
    cx.spawn_in(window, async move |this, cx| {
        // Dropped only when the app is closing.
        let Ok(answer) = answer.await else { return };
        let done = match answer {
            Ok((done, state)) => {
                let _ = work.update(cx, |work, cx| work.loaded(state, cx));
                Ok(done)
            }
            Err(err) => Err(err),
        };
        let _ = this.update_in(cx, |this, window, cx| then(this, done, window, cx));
    })
    .detach();
}

/// Leaves what `make` makes in Downloads. It is said as the chat does of its files: with the
/// way to the folder.
pub fn save_file(
    host: &Host,
    name: String,
    make: impl FnOnce() -> Vec<u8> + Send + 'static,
    cx: &mut App,
) {
    let saved = host
        .background
        .run(async move { files::keep(&name, &make()) });
    let chat = host.chat.downgrade();
    cx.spawn(async move |cx| {
        let Ok(saved) = saved.await else { return };
        let says = match saved {
            Ok(path) => ChatEvent::Saved(path),
            Err(why) => ChatEvent::Toast(why),
        };
        let _ = chat.update(cx, |_, cx| cx.emit(says));
    })
    .detach();
}
