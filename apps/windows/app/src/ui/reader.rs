//! A Markdown or text file of a message, read without leaving the app.

use gpui::{
    Context, EventEmitter, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Task, Window, div,
};
use slack_core::{Background, files};

use super::attachments::Kind;
use super::message::markdown;
use super::modal::{self, Modal, muted, quiet_button};

/// Larger ones open outside: laying them out whole would take seconds.
pub const MAX_BYTES: u64 = 256 * 1024;

pub enum ReaderEvent {
    Close,
    Save,
}

enum Text {
    Loading,
    Ready(String),
    Failed(String),
}

pub struct Reader {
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
        cx: &mut Context<Self>,
    ) -> Self {
        let _loading = cx.spawn(async move |this, cx| {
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.text {
            Text::Loading => muted("Loading…"),
            Text::Failed(err) => muted(format!("Couldn't read it: {err}")),
            Text::Ready(text) => div().child(markdown("reader", text)),
        };
        let save = quiet_button("save-file", "Save in Downloads")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::Save)));
        let view = cx.weak_entity();
        modal::render(
            Modal {
                title: self.name.clone(),
                width: 860.,
                scroll: self.scroll.clone(),
                tabs: None,
                body: body.into_any_element(),
                buttons: vec![save.into_any_element()],
            },
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(ReaderEvent::Close));
            },
        )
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
