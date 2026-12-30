//! The files of a task: the ones it has, the ones on their way, and how more are added: chosen,
//! dropped or pasted. The web's `AttachmentsSection` and `usePastedFiles`.

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, ClipboardEntry, Context, Div, ElementId, Entity, EventEmitter, ExternalPaths,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, PathPromptOptions, Render,
    Stateful, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription,
    WeakEntity, Window, div, img, px, relative, size,
};
use slack_core::apps::tasks::{MAX_FILES, pasted_name};
use slack_core::files::{self, Source};
use slack_core::model::Attachment;

use super::work::{Work, say};
use crate::apps::{AppEvent, Host};
use crate::assets::{Icon, icon};
use crate::chat::now_ms;
use crate::theme::{self, color, tint};
use crate::ui::attachments::{is_picture, size_label};
use crate::ui::images::{Images, Picture};
use crate::ui::kit;

/// The box of a small picture.
const SMALL: (f32, f32) = (80., 56.);
/// Of the form that takes files: its list shows it when some are dragged over any of it.
pub const GROUP: &str = "task-files";

/// Whose the files are.
pub enum Owner {
    /// A task to be created: they wait here.
    Draft,
    /// They are saved as they come.
    Task { id: String, work: WeakEntity<Work> },
}

struct Going {
    id: u64,
    name: String,
    /// From 0 to 1.
    done: f32,
    /// The field it was pasted in, which is where it says so.
    pasted: Option<&'static str>,
}

pub struct Files {
    host: Host,
    board_id: String,
    owner: Owner,
    /// Of a draft.
    list: Vec<Attachment>,
    going: Vec<Going>,
    /// Up already, waiting for the others: saved together, none takes the place of another.
    up: Vec<(u64, Attachment)>,
    next: u64,
    _images: Subscription,
}

impl EventEmitter<AppEvent> for Files {}

impl Files {
    pub fn new(host: Host, board_id: String, owner: Owner, cx: &mut Context<Self>) -> Self {
        let _images = cx.observe(&host.images, |_, _, cx| cx.notify());
        Self {
            host,
            board_id,
            owner,
            list: Vec::new(),
            going: Vec::new(),
            up: Vec::new(),
            next: 0,
            _images,
        }
    }

    pub fn list(&self, cx: &App) -> Vec<Attachment> {
        match &self.owner {
            Owner::Draft => self.list.clone(),
            Owner::Task { id, work } => work
                .upgrade()
                .and_then(|work| Some(work.read(cx).boards.task(id)?.attachments.clone()))
                .unwrap_or_default(),
        }
    }

    pub fn is_uploading(&self) -> bool {
        !self.going.is_empty()
    }

    fn room(&self, cx: &App) -> usize {
        let taken = self.list(cx).len() + self.going.len() + self.up.len();
        MAX_FILES.saturating_sub(taken)
    }

    // --- More of them --------------------------------------------------------------------

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update(cx, |this, cx| {
                    this.add(paths.into_iter().map(Source::Path).collect(), None, cx)
                });
            }
        })
        .detach();
    }

    pub fn dropped(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let paths = paths.paths().iter().cloned();
        self.add(paths.map(Source::Path).collect(), None, cx);
    }

    /// A picture or files on the clipboard, pasted in `field`. False: it is only text.
    pub fn paste(&mut self, field: &'static str, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let has_text = item
            .entries()
            .iter()
            .any(|entry| matches!(entry, ClipboardEntry::String(_)));
        let mut sources = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => {
                    sources.extend(paths.paths().iter().cloned().map(Source::Path));
                }
                // Cells of a spreadsheet bring a picture of themselves: the text is meant.
                ClipboardEntry::Image(image) if !has_text => {
                    let content_type = image.format().mime_type().to_owned();
                    sources.push(Source::Bytes {
                        name: pasted_name("", &content_type, now_ms()),
                        content_type,
                        bytes: image.bytes().to_vec(),
                    });
                }
                _ => {}
            }
        }
        let any = !sources.is_empty();
        if any {
            self.add(sources, Some(field), cx);
        }
        any
    }

    fn add(&mut self, sources: Vec<Source>, pasted: Option<&'static str>, cx: &mut Context<Self>) {
        let room = self.room(cx);
        if sources.len() > room {
            let text = format!("A task can have at most {MAX_FILES} attachments.");
            say(&self.host, text, cx);
        }
        for source in sources.into_iter().take(room) {
            match files::check(&source) {
                Ok(meta) => self.send(source, meta.name, pasted, cx),
                Err(why) => say(&self.host, why, cx),
            }
        }
        cx.notify();
    }

    fn send(
        &mut self,
        source: Source,
        name: String,
        pasted: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let id = self.next;
        self.next += 1;
        self.going.push(Going {
            id,
            name,
            done: 0.,
            pasted,
        });
        let (tx, mut progress) = mpsc::unbounded();
        let presigner = self.host.chat.read(cx).presigner().clone();
        let board_id = self.board_id.clone();
        let sent = self.host.background.run(async move {
            files::upload(&presigner, &board_id, source, move |done| {
                let _ = tx.unbounded_send(done);
            })
            .await
        });
        // It gets to its task even if the pop-up is closed meanwhile.
        let work = match &self.owner {
            Owner::Draft => None,
            Owner::Task { work, .. } => work.upgrade(),
        };
        let alive = (cx.entity(), work);
        cx.spawn(async move |this, cx| {
            while let Some(done) = progress.next().await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(it) = this.going.iter_mut().find(|it| it.id == id) {
                        it.done = done;
                        cx.notify();
                    }
                });
            }
            // Dropped only when the app is closing.
            let Ok(result) = sent.await else { return };
            let _ = this.update(cx, |this, cx| this.sent(id, result, cx));
            drop(alive);
        })
        .detach();
    }

    fn sent(&mut self, id: u64, result: Result<Attachment, String>, cx: &mut Context<Self>) {
        self.going.retain(|it| it.id != id);
        match result {
            Ok(file) => self.up.push((id, file)),
            Err(why) => say(&self.host, why, cx),
        }
        if self.going.is_empty() && !self.up.is_empty() {
            let mut up = std::mem::take(&mut self.up);
            up.sort_by_key(|(id, _)| *id);
            let up: Vec<Attachment> = up.into_iter().map(|(_, file)| file).collect();
            match &self.owner {
                Owner::Draft => self.list.extend(up),
                Owner::Task { id, work } => {
                    let _ = work.update(cx, |work, cx| work.attach(id, up, cx));
                }
            }
        }
        cx.notify();
    }

    fn remove(&mut self, key: &str, cx: &mut Context<Self>) {
        match &self.owner {
            Owner::Draft => self.list.retain(|file| file.key != key),
            Owner::Task { id, work } => {
                let _ = work.update(cx, |work, cx| work.detach(id, key, cx));
            }
        }
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

    /// Under a field, while what was pasted in it is on its way.
    pub fn pasting(&self, field: &'static str) -> Option<Div> {
        let pasted = self.going.iter().filter(|it| it.pasted == Some(field));
        let what = match pasted.count() {
            0 => return None,
            1 => "pasted file".to_owned(),
            count => format!("{count} pasted files"),
        };
        Some(kit::small(format!("Uploading {what} to the attachments…")))
    }

    fn row(
        &self,
        ix: usize,
        file: Attachment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let face = match file.content_type.starts_with("image/") {
            true => {
                let shown = file.clone();
                thumbnail("picture", &file, &self.host.images, window, cx)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(AppEvent::View(shown.clone()));
                    }))
                    .into_any_element()
            }
            false => icon(Icon::File, 16.).into_any_element(),
        };
        let (saved, key) = (file.clone(), file.key.clone());
        line()
            .id(("file", ix))
            .child(face)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(file.name))
                    .child(kit::small(size_label(file.size))),
            )
            .child(
                kit::tool("save", Icon::Download, "Download").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let chat = this.host.chat.clone();
                        chat.update(cx, |chat, cx| chat.save_file(&saved, cx));
                    },
                )),
            )
            .child(
                kit::tool("remove", Icon::Trash, "Remove")
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(&key, cx))),
            )
            .into_any_element()
    }

    fn on_its_way(it: &Going) -> AnyElement {
        line()
            .relative()
            .overflow_hidden()
            .text_color(color(theme::MUTED))
            .child(icon(Icon::File, 16.))
            .child(div().flex_1().min_w_0().truncate().child(it.name.clone()))
            .child(kit::small(format!("Uploading… {:.0}%", it.done * 100.)))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .h(px(3.))
                    .w(relative(it.done.clamp(0., 1.)))
                    .bg(color(theme::PRIMARY)),
            )
            .into_any_element()
    }
}

fn line() -> Div {
    div()
        .px_3()
        .py_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
}

/// A picture of a task, small, or its name if it can't be drawn. What a click does is up to
/// the caller.
pub fn thumbnail(
    id: impl Into<ElementId>,
    file: &Attachment,
    images: &Entity<Images>,
    window: &Window,
    cx: &mut App,
) -> Stateful<Div> {
    let (width, height) = SMALL;
    // It fills its box: one that is much wider than tall is drawn larger than it.
    let side = |side: f32| (side * 2. * window.scale_factor()).ceil() as u32;
    let max = size(side(width), side(height));
    let key = file.thumb_key.as_ref().unwrap_or(&file.key);
    let found = match is_picture(file) || file.thumb_key.is_some() {
        true => images.update(cx, |images, cx| images.get(key, None, max, cx)),
        false => Picture::Failed,
    };
    let frame = div()
        .id(id)
        .flex_none()
        .rounded_md()
        .border_1()
        .border_color(color(theme::BORDER))
        .cursor_pointer();
    let fits = |frame: Stateful<Div>| {
        frame
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .bg(color(theme::HOVER))
    };
    match found {
        Picture::Ready(picture) => fits(frame).child(
            img(picture)
                .size_full()
                .rounded_md()
                .object_fit(ObjectFit::Cover),
        ),
        Picture::Loading => fits(frame),
        Picture::Failed => frame
            .max_w(px(220.))
            .px_2()
            .py_1()
            .child(kit::small(format!("🖼 {}", file.name)).truncate()),
    }
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.list(cx);
        let full = self.room(cx) == 0;
        let count = list.len();
        let mut rows = Vec::with_capacity(count + self.going.len());
        for (ix, file) in list.into_iter().enumerate() {
            rows.push(self.row(ix, file, window, cx));
        }
        let going = self.going.iter().filter(|it| it.pasted.is_none());
        rows.extend(going.map(Self::on_its_way));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        kit::small(format!("Attachments ({count})"))
                            .font_weight(gpui::FontWeight::SEMIBOLD),
                    )
                    .child(kit::off_if(
                        full,
                        kit::entry("add-file", Icon::Paperclip, "Add file").on_click(cx.listener(
                            move |this, _, window, cx| {
                                if !full {
                                    this.choose(window, cx);
                                }
                            },
                        )),
                    )),
            )
            .children(rows)
            .child(
                div()
                    .px_3()
                    .py_4()
                    .rounded_lg()
                    .border_1()
                    .border_dashed()
                    .border_color(color(theme::BORDER))
                    .group_drag_over::<ExternalPaths>(GROUP, |s| {
                        s.border_color(color(theme::PRIMARY))
                            .bg(tint(theme::PRIMARY, 0.1))
                    })
                    .child(
                        kit::small(format!(
                            "Drop files here to attach them (up to {MAX_FILES}, 500 MB each)"
                        ))
                        .text_center(),
                    ),
            )
    }
}
