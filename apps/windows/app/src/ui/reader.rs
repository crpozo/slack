//! A document of a message, read without leaving the app: Markdown and text as the messages
//! are, and a PDF in the browser's own reader, over the hole this leaves for it.

use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div,
};
use slack_core::{Background, files};

use super::attachments::Kind;
use super::message::markdown;
use super::modal::{self, Modal, muted, quiet_button};
use super::spot::Spot;
use crate::theme::{self, color};
use crate::webapps::{WebApps, Which};

/// Larger ones open outside: laying them out whole would take seconds.
pub const MAX_BYTES: u64 = 256 * 1024;

pub enum ReaderEvent {
    Close,
    Save,
}

enum Text {
    Loading,
    Ready(String),
    /// The reader is in its window.
    Pdf,
    Failed(String),
}

pub struct Reader {
    web: Option<Entity<WebApps>>,
    spot: Spot,
    name: String,
    text: Text,
    scroll: ScrollHandle,
    _loading: Task<()>,
}

impl EventEmitter<ReaderEvent> for Reader {}

impl Reader {
    pub fn new(
        name: String,
        kind: Kind,
        address: impl Future<Output = Result<String, String>> + 'static,
        background: Background,
        web: Option<Entity<WebApps>>,
        parent: Option<isize>,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = name.clone();
        let _loading = cx.spawn(async move |this, cx| {
            if kind == Kind::Pdf {
                let url = address.await;
                let _ = this.update(cx, |this, cx| {
                    this.text = match (url, &this.web, parent) {
                        (Ok(url), Some(web), Some(parent)) => {
                            web.update(cx, |web, cx| web.read(&title, &url, parent, cx));
                            Text::Pdf
                        }
                        (Err(err), ..) => Text::Failed(err),
                        _ => Text::Failed("it isn't available here.".into()),
                    };
                    cx.notify();
                });
                return;
            }
            let bytes = match address.await {
                Ok(url) => background
                    .run(async move { files::fetch(&url, MAX_BYTES as usize).await })
                    .await
                    .unwrap_or_else(|_| Err("Couldn't read the file.".into())),
                Err(err) => Err(err),
            };
            let _ = this.update(cx, |this, cx| {
                this.text = match bytes {
                    Ok(bytes) => Text::Ready(shown(&bytes, kind)),
                    Err(err) => Text::Failed(err),
                };
                cx.notify();
            });
        });
        Self {
            web,
            spot: Spot::default(),
            name,
            text: Text::Loading,
            scroll: ScrollHandle::new(),
            _loading,
        }
    }
}

/// Markdown as it is; anything else, as code, inside a fence that it can't close.
fn shown(bytes: &[u8], kind: Kind) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    if kind == Kind::Markdown {
        return text;
    }
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}\n{}\n{fence}", text.trim_end())
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pdf = matches!(self.text, Text::Pdf);
        let body = match &self.text {
            Text::Pdf => div()
                .size_full()
                .bg(color(theme::BACKGROUND))
                .child(self.spot.hole()),
            Text::Loading => muted("Loading…"),
            Text::Failed(err) => muted(format!("Couldn't read it: {err}")),
            Text::Ready(text) => div().child(markdown("reader", text)),
        };
        let save = quiet_button("save-file", "Save in Downloads")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::Save)));
        let view = cx.weak_entity();
        let web = self.web.as_ref().map(Entity::downgrade);
        let settle = self.spot.settle(false, move |place, cx| {
            if let Some(web) = &web {
                let _ = web.update(cx, |web, _| web.place(Which::Document, place));
            }
        });
        // What the title and the button leave of the window.
        let room = f32::from(window.viewport_size().height) - 190.;
        let modal = modal::render(
            Modal {
                title: self.name.clone(),
                width: if pdf { 1000. } else { 860. },
                height: pdf.then_some(room.max(200.)),
                scroll: self.scroll.clone(),
                tabs: None,
                body: body.into_any_element(),
                buttons: vec![save.into_any_element()],
            },
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(ReaderEvent::Close));
            },
        );
        div().size_full().child(modal).child(settle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_file_cannot_close_its_own_fence() {
        assert_eq!(shown(b"\xef\xbb\xbfhola\r\n", Kind::Text), "```\nhola\n```");
        assert_eq!(shown(b"a ``` b", Kind::Text), "````\na ``` b\n````");
        assert_eq!(shown(b"# T", Kind::Markdown), "# T");
    }
}
