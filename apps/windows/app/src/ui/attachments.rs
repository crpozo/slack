//! The files of a message: pictures, a player for audio, and a card for everything else.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, canvas, div, img, px, relative, size,
};
use slack_core::model::{Attachment, Message};

use super::images::{Images, Picture};
use super::reader::MAX_BYTES;
use crate::theme::{self, color};

const MAX_WIDTH: f32 = 360.;
const MAX_HEIGHT: f32 = 300.;
/// The room for a picture whose size the message doesn't say.
const UNKNOWN: (f32, f32) = (240., 160.);

/// Windows' own icons, by their place in the font.
pub const ICONS: &str = "Segoe MDL2 Assets";
const PLAY: &str = "\u{e768}";
const PAUSE: &str = "\u{e769}";
const VIDEO: &str = "\u{e714}";
const SOUND: &str = "\u{e767}";
const DOCUMENT: &str = "\u{e8a5}";

pub type OnFile = Rc<dyn Fn(&Attachment, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct Actions {
    /// Shows it, or opens it outside if nothing here can.
    pub view: OnFile,
    pub save: OnFile,
    pub toggle_audio: OnFile,
    /// To this part of it, from 0 to 1.
    pub seek_audio: Rc<dyn Fn(&Attachment, f32, &mut Window, &mut App)>,
    pub cycle_rate: Rc<dyn Fn(&mut Window, &mut App)>,
    pub audio: Option<AudioState>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioState {
    pub key: String,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub rate: f64,
}

/// The kinds of picture this app can decode; the others are files.
pub fn is_picture(file: &Attachment) -> bool {
    matches!(
        file.content_type.to_ascii_lowercase().as_str(),
        "image/jpeg" | "image/jpg" | "image/png" | "image/webp" | "image/gif" | "image/bmp"
    )
}

/// What opening a file does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Audio,
    Video,
    Pdf,
    Markdown,
    Text,
    /// Nothing here can show it.
    Other,
}

pub fn kind_of(file: &Attachment) -> Kind {
    const TEXTS: &str = " txt text csv tsv log json xml yml yaml toml ini conf env sql js jsx ts tsx \
        mjs cjs py rs go java kt swift c h cpp cs rb php sh ps1 bat css scss html htm svg diff ";
    let kind = file.content_type.to_ascii_lowercase();
    let extension = file.name.rsplit_once('.').map(|(_, end)| end);
    let extension = extension.unwrap_or_default().to_ascii_lowercase();
    if is_picture(file) {
        Kind::Picture
    } else if kind.starts_with("audio/") {
        Kind::Audio
    } else if kind.starts_with("video/") {
        Kind::Video
    } else if kind == "application/pdf" || extension == "pdf" {
        Kind::Pdf
    } else if file.size > MAX_BYTES {
        Kind::Other
    } else if kind.contains("markdown") || matches!(extension.as_str(), "md" | "markdown") {
        Kind::Markdown
    } else if kind.starts_with("text/") || TEXTS.contains(&format!(" {extension} ")) {
        Kind::Text
    } else {
        Kind::Other
    }
}

pub fn render(
    message: &Message,
    actions: &Actions,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    message
        .attachments
        .iter()
        .enumerate()
        .map(|(ix, file)| {
            // Still on its way to the server: there is nothing to open yet.
            if file.key.is_empty() {
                card(ix, file, None)
            } else if is_picture(file) {
                picture(ix, file, actions, images, window, cx)
            } else if file.content_type.starts_with("audio/") {
                audio(ix, file, actions)
            } else if kind_of(file) == Kind::Video {
                video(ix, file, actions, images, window, cx)
            } else {
                card(ix, file, Some(actions))
            }
        })
        .collect()
}

/// Unique in the list: rows don't have an id of their own.
fn id(ix: usize, file: &Attachment) -> SharedString {
    format!("file-{ix}-{}", file.key).into()
}

/// The room a picture takes, in logical pixels: known before it loads, so nothing jumps.
fn place(width: Option<u32>, height: Option<u32>) -> (f32, f32) {
    match (width, height) {
        (Some(width @ 1..), Some(height @ 1..)) => {
            let (width, height) = (width as f32, height as f32);
            let scale = (MAX_WIDTH / width).min(MAX_HEIGHT / height).min(1.);
            ((width * scale).max(24.), (height * scale).max(24.))
        }
        _ => UNKNOWN,
    }
}

fn picture(
    ix: usize,
    file: &Attachment,
    actions: &Actions,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (key, url) = match &file.thumb_key {
        Some(key) => (key, file.thumb_url.as_deref()),
        None => (&file.key, file.url.as_deref()),
    };
    let (width, height) = place(file.width, file.height);
    let physical = |side: f32| (side * window.scale_factor()).ceil() as u32;
    let max = size(physical(width), physical(height));
    let found = images.update(cx, |images, cx| images.get(key, url, max, cx));
    let picture = match found {
        Picture::Ready(picture) => Some(picture),
        Picture::Loading => None,
        Picture::Failed => return card(ix, file, Some(actions)),
    };
    let (open, target) = (actions.view.clone(), file.clone());
    div()
        .id(id(ix, file))
        .w(px(width))
        .h(px(height))
        .flex_none()
        .rounded_lg()
        .cursor_pointer()
        .bg(color(theme::RAISED))
        .on_click(move |_, window, cx| open(&target, window, cx))
        .children(picture.map(|picture| img(picture).size_full().rounded_lg()))
        .into_any_element()
}

/// Its first frame with a button over it. Without one (a codec Windows doesn't have), a card.
fn video(
    ix: usize,
    file: &Attachment,
    actions: &Actions,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (width, height) = match (file.width, file.height) {
        (None, _) | (_, None) => (MAX_WIDTH, MAX_WIDTH * 9. / 16.),
        (width, height) => place(width, height),
    };
    let physical = |side: f32| (side * window.scale_factor()).ceil() as u32;
    // Either side may be the long one.
    let max = size(physical(MAX_WIDTH), physical(MAX_WIDTH));
    let found = images.update(cx, |images, cx| {
        images.first_frame(&file.key, file.url.as_deref(), max, cx)
    });
    let picture = match found {
        Picture::Ready(picture) => Some(picture),
        Picture::Loading => None,
        Picture::Failed => return card(ix, file, Some(actions)),
    };
    let (open, target) = (actions.view.clone(), file.clone());
    let save = {
        let (save, target) = (actions.save.clone(), file.clone());
        div()
            .id("save-video")
            .flex_none()
            .text_sm()
            .cursor_pointer()
            .text_color(color(theme::ACCENT))
            .child("Save")
            .on_click(move |_, window, cx| save(&target, window, cx))
    };
    let play = div()
        .size(px(52.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::rgba(0x000000b0))
        .child(crate::assets::icon(crate::assets::Icon::Play, 20.).text_color(gpui::rgb(0xffffff)));
    div()
        .w(px(width))
        .max_w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .id(id(ix, file))
                .relative()
                .w_full()
                .h(px(height))
                .rounded_lg()
                .overflow_hidden()
                .cursor_pointer()
                .bg(gpui::rgb(0x0b0c0e))
                .on_click(move |_, window, cx| open(&target, window, cx))
                .children(picture.map(|picture| {
                    img(picture)
                        .size_full()
                        .rounded_lg()
                        .object_fit(gpui::ObjectFit::Contain)
                }))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(play),
                ),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .child(div().min_w_0().truncate().child(file.name.clone()))
                .child(div().flex_none().child(size_label(file.size)))
                .child(save),
        )
        .into_any_element()
}

fn icon(glyph: &'static str) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .font_family(ICONS)
        .child(glyph)
}

/// Without `actions`, only what it is.
fn card(ix: usize, file: &Attachment, actions: Option<&Actions>) -> AnyElement {
    let glyph = match file.content_type.split('/').next() {
        Some("video") => VIDEO,
        Some("audio") => SOUND,
        _ => DOCUMENT,
    };
    let link = |name: &'static str, action: &OnFile| {
        let (action, target) = (action.clone(), file.clone());
        div()
            .id(name)
            .flex_none()
            .text_sm()
            .cursor_pointer()
            .text_color(color(theme::ACCENT))
            .hover(|s| s.text_color(color(theme::STRONG)))
            .child(name)
            .on_click(move |_, window, cx| action(&target, window, cx))
    };
    div()
        .id(id(ix, file))
        .w(px(MAX_WIDTH))
        .max_w_full()
        .p_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
        .child(
            icon(glyph)
                .size(px(36.))
                .rounded_md()
                .bg(color(theme::RAISED))
                .text_color(color(theme::ACCENT)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .text_color(color(theme::STRONG))
                        .child(file.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(color(theme::MUTED))
                        .child(size_label(file.size)),
                ),
        )
        .children(actions.map(|actions| match kind_of(file) {
            Kind::Video => link("Play", &actions.view),
            Kind::Pdf | Kind::Markdown | Kind::Text => link("Read", &actions.view),
            _ => link("Open", &actions.view),
        }))
        .children(actions.map(|actions| link("Save", &actions.save)))
        .into_any_element()
}

fn audio(ix: usize, file: &Attachment, actions: &Actions) -> AnyElement {
    let state = actions.audio.as_ref();
    let current = state.filter(|audio| audio.key == file.key);
    let playing = current.is_some_and(|audio| audio.playing);
    let position = current.map_or(0, |audio| audio.position_ms);
    // Some recordings don't say how long they are until they end.
    let total = current
        .map(|audio| audio.duration_ms)
        .filter(|ms| *ms > 0)
        .or(file.duration_ms)
        .unwrap_or(0);
    let done = match total {
        0 => 0.,
        total => (position as f32 / total as f32).clamp(0., 1.),
    };
    let time = match current {
        Some(_) if total == 0 => clock(position),
        Some(_) => format!("{} / {}", clock(position), clock(total)),
        None => clock(total),
    };
    let label = match file.name.starts_with("voice-") {
        true => "Voice message".to_owned(),
        false => file.name.clone(),
    };
    let rate = state.map_or(1., |audio| audio.rate);
    let (toggle, toggled) = (actions.toggle_audio.clone(), file.clone());
    let cycle = actions.cycle_rate.clone();
    div()
        .id(id(ix, file))
        .w(px(320.))
        .max_w_full()
        .p_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
        .child(
            icon(if playing { PAUSE } else { PLAY })
                .id("play")
                .size(px(36.))
                .rounded_full()
                .cursor_pointer()
                .bg(color(theme::PRIMARY))
                .text_color(color(theme::ON_ACCENT))
                .on_click(move |_, window, cx| toggle(&toggled, window, cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(bar(file, done, actions))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(color(theme::MUTED))
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(div().flex_none().child(time)),
                ),
        )
        .child(
            div()
                .id("rate")
                .w(px(40.))
                .flex_none()
                .text_center()
                .rounded_full()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .bg(color(theme::RAISED))
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(format!("{rate}×"))
                .on_click(move |_, window, cx| cycle(window, cx)),
        )
        .into_any_element()
}

/// How much was heard; a click goes to that point.
fn bar(file: &Attachment, done: f32, actions: &Actions) -> impl IntoElement + use<> {
    let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let measured = bounds.clone();
    let (seek, target) = (actions.seek_audio.clone(), file.clone());
    div()
        .id("bar")
        .relative()
        .w_full()
        .h(px(16.))
        .flex()
        .items_center()
        .cursor_pointer()
        .child(
            canvas(move |at, _, _| measured.set(at), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(
            div()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(color(theme::BORDER))
                .child(
                    div()
                        .w(relative(done))
                        .h_full()
                        .rounded_full()
                        .bg(color(theme::PRIMARY)),
                ),
        )
        .on_click(move |event, window, cx| {
            let bounds = bounds.get();
            let from = f32::from(event.position().x - bounds.origin.x);
            let part = from / f32::from(bounds.size.width).max(1.);
            seek(&target, part.clamp(0., 1.), window, cx);
        })
}

/// `1:05`
pub fn clock(ms: u64) -> String {
    let seconds = (ms + 500) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_shape_in_the_room_it_gets() {
        assert_eq!(place(Some(1280), Some(720)), (360., 202.5));
        assert_eq!(place(Some(600), Some(1200)), (150., 300.));
        assert_eq!(place(Some(100), Some(80)), (100., 80.));
        assert_eq!(place(None, Some(80)), UNKNOWN);
        assert_eq!(place(Some(0), Some(80)), UNKNOWN);
    }
}
