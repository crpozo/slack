//! One message.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui::{
    AnyElement, App, ClickEvent, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::{TextView, TextViewStyle};
use slack_core::model::{Delivery, Message};

use super::when;
use crate::chat::now_ms;
use crate::theme::{self, color};

pub struct View {
    pub author: String,
    /// Who wrote the message this one answers.
    pub quoted: Option<String>,
    pub grouped: bool,
    pub revealed: bool,
}

/// Everything [`render`] draws, as a number: equal keys look the same.
pub fn key(message: &Message, author: &str, grouped: bool, revealed: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    message.message_id.hash(&mut hasher);
    message.text.hash(&mut hasher);
    message.reactions.hash(&mut hasher);
    (message.is_edited, message.deleted_at, message.reply_count).hash(&mut hasher);
    message
        .reply_to
        .as_ref()
        .map(|r| (&r.preview, r.deleted))
        .hash(&mut hasher);
    message
        .delivery
        .map(|d| d == Delivery::Failed)
        .hash(&mut hasher);
    (author, grouped, revealed).hash(&mut hasher);
    hasher.finish()
}

type OnClick = dyn Fn(&ClickEvent, &mut Window, &mut App);

pub fn render(
    message: &Message,
    view: View,
    on_reveal: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    if message.kind.as_deref() == Some("system") {
        return div()
            .px_5()
            .py_1()
            .text_sm()
            .text_center()
            .text_color(color(theme::MUTED))
            .child(message.text.clone())
            .into_any_element();
    }
    let faded = message.delivery == Some(Delivery::Pending);
    let body = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .children((!view.grouped).then(|| {
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme::STRONG))
                        .child(view.author.clone()),
                )
                .child(small(when::time_of(message.created_at)))
        }))
        .children(message.reply_to.as_ref().map(|reply| {
            let who = view.quoted.clone().unwrap_or_default();
            let text = match reply.deleted {
                true => "This message was deleted".to_owned(),
                false => format!("{who}: {}", reply.preview),
            };
            div()
                .pl_2()
                .border_l_2()
                .border_color(color(theme::BORDER))
                .text_sm()
                .text_color(color(theme::MUTED))
                .truncate()
                .child(text)
        }))
        .child(content(message, view.revealed, Box::new(on_reveal)))
        .children(message.attachments.iter().map(|file| {
            div()
                .text_sm()
                .text_color(color(theme::MUTED))
                .child(format!("📎 {} ({})", file.name, size(file.size)))
        }))
        .children((!message.reactions.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(message.reactions.iter().map(|(emoji, people)| {
                    div()
                        .px_2()
                        .rounded_full()
                        .text_size(px(13.))
                        .bg(color(theme::RAISED))
                        .child(format!("{emoji} {}", people.len()))
                }))
        }))
        .children(elsewhere(message))
        .children((message.delivery == Some(Delivery::Failed)).then(|| {
            div()
                .id("retry")
                .text_sm()
                .cursor_pointer()
                .text_color(color(theme::DANGER))
                .child("Not sent. Click to try again.")
                .on_click(on_retry)
        }));
    let gutter = div().w(px(36.)).flex_none();
    let gutter = match view.grouped {
        true => gutter,
        false => gutter.child(avatar(&message.user_id, &view.author)),
    };
    div()
        .w_full()
        .px_5()
        .pt(px(if view.grouped { 2. } else { 10. }))
        .pb(px(2.))
        .flex()
        .gap_3()
        .opacity(if faded { 0.6 } else { 1. })
        .child(gutter)
        .child(body)
        .into_any_element()
}

fn content(message: &Message, revealed: bool, on_reveal: Box<OnClick>) -> AnyElement {
    let note = |text: &'static str| {
        div()
            .italic()
            .text_color(color(theme::MUTED))
            .child(text)
            .into_any_element()
    };
    if message.deleted_at.is_some() {
        return note("This message was deleted");
    }
    if message.is_secret {
        if message.is_expired(now_ms()) {
            return note("🔒 This secret has expired");
        }
        let text = match revealed {
            true => message.text.clone(),
            false => "••••••••••".to_owned(),
        };
        return div()
            .flex()
            .gap_2()
            .child("🔒")
            .child(div().min_w_0().child(text))
            .child(
                div()
                    .id("reveal")
                    .flex_none()
                    .cursor_pointer()
                    .text_color(color(theme::ACCENT))
                    .child(if revealed { "Hide" } else { "Show" })
                    .on_click(on_reveal),
            )
            .into_any_element();
    }
    let mut source = line_breaks(&message.text);
    if message.is_edited {
        source.push_str(" *(edited)*");
    }
    let hsla = |hex| gpui::Hsla::from(color(hex));
    TextView::markdown(
        gpui::ElementId::Name(format!("text-{}", message.message_id).into()),
        source,
    )
    .style(
        TextViewStyle::default()
            .with_foreground(hsla(theme::TEXT))
            .with_muted_foreground(hsla(theme::MUTED))
            .with_link(hsla(theme::ACCENT))
            .with_selection(gpui::rgba(0x81c5b955).into())
            .with_code_background(hsla(theme::RAISED))
            .with_inline_code(HighlightStyle {
                background_color: Some(hsla(theme::RAISED)),
                color: Some(hsla(theme::STRONG)),
                ..Default::default()
            })
            .with_border(hsla(theme::BORDER))
            .with_dark(true),
    )
    .w_full()
    .min_w_0()
    .selectable(true)
    // Other people's text: tags stay text, and no picture is fetched from anywhere.
    .markdown_raw_html(false)
    .on_link_click(|url, _, _, cx| super::open_link(url, cx))
    .into_any_element()
}

/// A line break is a line break in a chat, while Markdown joins the lines.
fn line_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut code = false;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        code ^= line.trim_start().starts_with("```");
        // Not a picture: the link it is.
        match code {
            true => out.push_str(line),
            false => out.push_str(&line.replace("![", "[")),
        }
        if let Some(next) = lines.peek() {
            let joins = !code && !line.trim().is_empty() && !next.trim().is_empty();
            out.push_str(if joins && !line.trim_start().starts_with("```") {
                "  \n"
            } else {
                "\n"
            });
        }
    }
    out
}

/// What this version leaves to the browser: threads, files and cards.
fn elsewhere(message: &Message) -> Option<impl IntoElement + use<>> {
    let base = format!("{}/app/{}", super::SITE, message.channel_id);
    let (label, url) = if message.reply_count > 0 {
        let label = match message.reply_count {
            1 => "1 reply".to_owned(),
            n => format!("{n} replies"),
        };
        (label, format!("{base}/thread/{}", message.message_id))
    } else if message.kind.is_some() || !message.attachments.is_empty() {
        ("Open in browser".to_owned(), base)
    } else {
        return None;
    };
    Some(
        div()
            .id("elsewhere")
            .text_sm()
            .cursor_pointer()
            .text_color(color(theme::ACCENT))
            .child(label)
            .on_click(move |_, _, cx| super::open_link(&url, cx)),
    )
}

fn small(text: String) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(color(theme::MUTED))
        .child(text)
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

/// The person's initial on a colour of their own.
fn avatar(user_id: &str, name: &str) -> impl IntoElement {
    const COLORS: [u32; 6] = [0x4f7d8c, 0x7a6a9b, 0x8c6a4f, 0x5f8c5a, 0x9b5f73, 0x5a6f9b];
    let sum: usize = user_id.bytes().map(usize::from).sum();
    let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    div()
        .size(px(36.))
        .rounded_md()
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::SEMIBOLD)
        .bg(color(COLORS[sum % COLORS.len()]))
        .text_color(color(theme::STRONG))
        .child(initial)
}

#[cfg(test)]
mod tests {
    use super::line_breaks;

    #[test]
    fn lines_stay_lines_except_in_code() {
        assert_eq!(line_breaks("hola\nqué tal"), "hola  \nqué tal");
        assert_eq!(line_breaks("a\n\nb"), "a\n\nb");
        assert_eq!(line_breaks("```\nx\ny\n```"), "```\nx\ny\n```");
        assert_eq!(
            line_breaks("![foto](https://x.test/a.png)"),
            "[foto](https://x.test/a.png)"
        );
    }
}
