//! One message.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::{TextView, TextViewStyle};
use slack_core::credentials::secret_parts;
use slack_core::model::{Delivery, Message};

use super::attachments::{self, Actions};
use super::conversation::{ConversationView, Side};
use super::emoji::QUICK;
use super::images::Images;
use super::{avatar, icon_button, tip, when};
use crate::assets::{Icon, icon};
use crate::chat::now_ms;
use crate::theme::{self, color, tint};

pub struct View {
    pub author: String,
    /// Who wrote the message this one answers.
    pub quoted: Option<String>,
    pub grouped: bool,
    pub revealed: bool,
    /// It was just jumped to.
    pub marked: bool,
    pub me: String,
    pub can_react: bool,
    pub side: Side,
}

/// What [`render`] draws of the message itself, as a number: equal keys look the same.
pub fn key(message: &Message, author: &str, grouped: bool, revealed: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    message.message_id.hash(&mut hasher);
    message.text.hash(&mut hasher);
    message.reactions.hash(&mut hasher);
    (
        message.is_edited,
        message.deleted_at,
        message.reply_count,
        message.pinned_at,
    )
        .hash(&mut hasher);
    message
        .reply_to
        .as_ref()
        .map(|r| (&r.preview, r.deleted))
        .hash(&mut hasher);
    for file in &message.attachments {
        (&file.key, &file.name).hash(&mut hasher);
    }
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
    actions: &Actions,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut Context<ConversationView>,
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
    let mine = message.user_id == view.me;
    let edited = message.is_edited && message.deleted_at.is_none();
    let faded = message.delivery == Some(Delivery::Pending);
    let sent = message.delivery.is_none() && message.deleted_at.is_none();
    let id = message.message_id.clone();
    let on_reveal = cx.listener(move |this, _: &ClickEvent, _, cx| this.reveal(&id, cx));
    let files = attachments::render(message, actions, images, window, cx);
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
                .children(edited.then(|| small("(edited)".into())))
        }))
        .children(message.pinned_at.map(|_| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(12.))
                .text_color(color(theme::ACCENT))
                .child(icon(Icon::Pin, 12.).text_color(color(theme::ACCENT)))
                .child("Pinned")
        }))
        .children(quote(message, view.quoted.as_deref(), cx))
        .children(
            (!message.text.is_empty() || message.deleted_at.is_some()).then(|| {
                bubble(
                    message,
                    mine,
                    content(message, view.revealed, Box::new(on_reveal)),
                )
            }),
        )
        .children((edited && view.grouped).then(|| small("(edited)".into())))
        .children(files)
        .children(reactions(message, &view, cx))
        .children(replies(message, &view, cx))
        .children(card(message))
        .children(failed(message, cx));
    let gutter = div().w(px(36.)).flex_none();
    let gutter = match view.grouped {
        // The heading is further up: the time shows with the pointer over it.
        true => gutter.child(
            div()
                .pt(px(8.))
                .flex()
                .justify_end()
                .invisible()
                .group_hover("message", |s| s.visible())
                .text_size(px(10.))
                .line_height(px(14.))
                .text_color(color(theme::MUTED))
                .child(when::time_of(message.created_at)),
        ),
        false => gutter.child(avatar(&view.author, mine, 36.)),
    };
    let sk = message.sk.clone();
    let row = div()
        .group("message")
        .relative()
        .w_full()
        .px_4()
        .pt(px(if view.grouped { 2. } else { 12. }))
        .pb(px(2.))
        .flex()
        .gap_3()
        .opacity(if faded { 0.7 } else { 1. })
        .child(gutter)
        .child(body);
    let row = match view.marked {
        true => row.bg(tint(theme::PRIMARY, 0.15)),
        false => row.hover(|s| s.bg(tint(theme::RAISED, 0.7))),
    };
    if !sent {
        return row.into_any_element();
    }
    row.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            this.open_menu(sk.clone(), event.position, cx)
        }),
    )
    .child(toolbar(message, &view, cx))
    .into_any_element()
}

/// The buttons that show with the pointer over a message.
fn toolbar(message: &Message, view: &View, cx: &Context<ConversationView>) -> AnyElement {
    let button = |id: &'static str| {
        div()
            .id(id)
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::HOVER)))
    };
    let quick = view.can_react.then(|| {
        QUICK.iter().map(|emoji| {
            let sk = message.sk.clone();
            button(emoji)
                .child(*emoji)
                .on_click(cx.listener(move |this, _, _, cx| this.react(&sk, emoji, cx)))
        })
    });
    let sk = |_: ()| message.sk.clone();
    let (more, emoji, thread) = (sk(()), sk(()), sk(()));
    div()
        .absolute()
        .top(px(-10.))
        .right(px(24.))
        .invisible()
        .group_hover("message", |s| s.visible())
        .flex()
        .p(px(2.))
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
        .bg(color(theme::RAISED))
        .text_size(px(13.))
        .children(quick.into_iter().flatten())
        .children(view.can_react.then(|| {
            icon_button("more-emoji", Icon::SmilePlus, 15.).on_click(cx.listener(
                move |this, event: &ClickEvent, window, cx| {
                    this.open_emoji(emoji.clone(), event.position(), window, cx)
                },
            ))
        }))
        .children((view.side == Side::Channel).then(|| {
            icon_button("in-thread", Icon::Message, 15.)
                .tooltip(tip("Reply in thread".into()))
                .on_click(cx.listener(move |this, _, _, cx| this.open_thread(&thread, cx)))
        }))
        .child(icon_button("more", Icon::More, 15.).on_click(cx.listener(
            move |this, event: &ClickEvent, _, cx| {
                this.open_menu(more.clone(), event.position(), cx)
            },
        )))
        .into_any_element()
}

fn quote(
    message: &Message,
    who: Option<&str>,
    cx: &Context<ConversationView>,
) -> Option<AnyElement> {
    let reply = message.reply_to.as_ref()?;
    let text = if reply.deleted {
        "This message was deleted".to_owned()
    } else if reply.preview.is_empty() {
        format!("{}: 📎 File", who.unwrap_or_default())
    } else {
        format!("{}: {}", who.unwrap_or_default(), reply.preview)
    };
    let sk = reply.sk.clone();
    Some(
        div()
            .id("quote")
            .pl_2()
            .border_l_2()
            .border_color(color(theme::BORDER))
            .text_sm()
            .text_color(color(theme::MUTED))
            .cursor_pointer()
            .truncate()
            .child(text)
            .on_click(cx.listener(move |this, _, _, cx| this.jump_back(&sk, cx)))
            .into_any_element(),
    )
}

fn reactions(message: &Message, view: &View, cx: &Context<ConversationView>) -> Option<AnyElement> {
    let any = message.reactions.values().any(|people| !people.is_empty());
    any.then(|| {
        div()
            .pt(px(1.))
            .flex()
            .flex_wrap()
            .gap_1()
            .children(
                message
                    .reactions
                    .iter()
                    .filter(|(_, people)| !people.is_empty())
                    .map(|(emoji, people)| {
                        let mine = people.contains(&view.me);
                        let (sk, emoji) = (message.sk.clone(), emoji.clone());
                        div()
                            .id(gpui::ElementId::Name(emoji.clone().into()))
                            .h(px(24.))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_1()
                            .rounded_full()
                            .border_1()
                            .border_color(color(if mine { theme::ACCENT } else { theme::BORDER }))
                            .bg(match mine {
                                true => tint(theme::PRIMARY, 0.15),
                                false => color(theme::BACKGROUND),
                            })
                            .text_color(color(if mine { theme::TEXT } else { theme::MUTED }))
                            .cursor_pointer()
                            .child(emoji.clone())
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(people.len().to_string()),
                            )
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.react(&sk, &emoji, cx)),
                            )
                    }),
            )
            .children(view.can_react.then(|| {
                let sk = message.sk.clone();
                div()
                    .id("add-reaction")
                    .h(px(24.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .child(icon(Icon::SmilePlus, 13.))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.open_emoji(sk.clone(), event.position(), window, cx)
                    }))
            }))
            .into_any_element()
    })
}

fn replies(message: &Message, view: &View, cx: &Context<ConversationView>) -> Option<AnyElement> {
    if message.reply_count == 0 || view.side == Side::Thread {
        return None;
    }
    let sk = message.sk.clone();
    let label = match message.reply_count {
        1 => "1 reply".to_owned(),
        n => format!("{n} replies"),
    };
    Some(
        link("replies", label)
            .on_click(cx.listener(move |this, _, _, cx| this.open_thread(&sk, cx)))
            .into_any_element(),
    )
}

fn failed(message: &Message, cx: &Context<ConversationView>) -> Option<AnyElement> {
    if message.delivery != Some(Delivery::Failed) {
        return None;
    }
    let client_id = message.client_id.clone()?;
    let gone = client_id.clone();
    Some(
        div()
            .flex()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .id("retry")
                    .cursor_pointer()
                    .text_color(color(theme::DANGER))
                    .child("Not sent. Click to try again.")
                    .on_click(cx.listener(move |this, _, _, cx| this.retry(&client_id, cx))),
            )
            .child(link("discard", "Discard".into()).on_click(cx.listener(
                move |this, _, _, cx| this.chat.update(cx, |chat, cx| chat.discard(&gone, cx)),
            )))
            .into_any_element(),
    )
}

fn link(id: &'static str, label: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .text_sm()
        .cursor_pointer()
        .text_color(color(theme::ACCENT))
        .child(label)
}

/// What the message says, as wide as it needs: green for this person's own.
fn bubble(message: &Message, mine: bool, content: AnyElement) -> AnyElement {
    let bubble = div()
        .min_w_0()
        .max_w_full()
        .px_3()
        .py(px(6.))
        .rounded(px(16.))
        .rounded_tl(px(2.))
        .line_height(px(22.))
        .child(content);
    let bubble = if message.deleted_at.is_some() {
        bubble
            .border_1()
            .border_dashed()
            .border_color(color(theme::BORDER))
    } else if mine {
        bubble.bg(tint(theme::PRIMARY, 0.15))
    } else {
        bubble.bg(color(theme::RAISED))
    };
    let bubble = match message.delivery {
        Some(Delivery::Failed) => bubble.border_1().border_color(color(theme::DANGER)),
        _ => bubble,
    };
    div().flex().child(bubble).into_any_element()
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
            return note("This secret has expired");
        }
        // Each part on its own, to copy just the password.
        let parts = secret_parts(&message.text);
        let shown = match revealed {
            false => vec![div().child("••••••••••").into_any_element()],
            true => parts.into_iter().enumerate().map(part).collect(),
        };
        return div()
            .flex()
            .gap_2()
            .child(
                icon(Icon::Lock, 14.)
                    .mt(px(4.))
                    .text_color(color(theme::WARNING)),
            )
            .child(div().min_w_0().flex().flex_col().gap_1().children(shown))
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
    let source = line_breaks(&message.text);
    let hsla = |token| gpui::Hsla::from(color(token));
    TextView::markdown(
        gpui::ElementId::Name(format!("text-{}", message.message_id).into()),
        source,
    )
    .style(
        TextViewStyle::default()
            .with_foreground(hsla(theme::TEXT))
            .with_muted_foreground(hsla(theme::MUTED))
            .with_link(hsla(theme::ACCENT))
            .with_selection(tint(theme::PRIMARY, 0.33).into())
            .with_code_background(hsla(theme::BACKGROUND))
            .with_inline_code(HighlightStyle {
                background_color: Some(hsla(theme::HOVER)),
                color: Some(hsla(theme::STRONG)),
                ..Default::default()
            })
            .with_border(hsla(theme::BORDER))
            .with_dark(!theme::is_light()),
    )
    .min_w_0()
    .selectable(true)
    // Other people's text: tags stay text, and no picture is fetched from anywhere.
    .markdown_raw_html(false)
    .on_link_click(|url, _, _, cx| super::open_link(url, cx))
    .into_any_element()
}

fn part((ix, part): (usize, slack_core::credentials::SecretPart)) -> AnyElement {
    if part.heading {
        return div()
            .font_weight(FontWeight::SEMIBOLD)
            .child(part.value)
            .into_any_element();
    }
    let value = part.value.clone();
    div()
        .flex()
        .gap_2()
        .children(part.label.map(small))
        .child(div().min_w_0().child(part.value))
        .child(
            div()
                .id(("copy-part", ix))
                .flex_none()
                .text_sm()
                .cursor_pointer()
                .text_color(color(theme::ACCENT))
                .child("Copy")
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.clone()))
                }),
        )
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

/// Meetings, AI notes and Vault cards are the browser's.
fn card(message: &Message) -> Option<AnyElement> {
    message.kind.as_ref()?;
    let url = format!("{}/app/{}", super::SITE, message.channel_id);
    Some(
        link("card", "Open in browser".into())
            .on_click(move |_, _, cx| super::open_link(&url, cx))
            .into_any_element(),
    )
}

fn small(text: String) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(color(theme::MUTED))
        .child(text)
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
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
