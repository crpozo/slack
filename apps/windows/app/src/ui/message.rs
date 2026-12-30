//! One message.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, px,
};
use gpui_base::{SelectableText, TextView, TextViewStyle};
use slack_core::api::LinkPreview;
use slack_core::apps::calendar::Event;
use slack_core::apps::notes::CallNotes;
use slack_core::apps::recurrence;
use slack_core::credentials::secret_parts;
use slack_core::dates;
use slack_core::links::{self, Video};
use slack_core::model::{Delivery, Meeting, Message};

use super::attachments::{self, Actions};
use super::conversation::{ConversationEvent, ConversationView, Side};
use super::emoji::QUICK;
use super::images::{Images, Picture};
use super::spot::Spot;
use super::{avatar, icon_button, tip, when};
use crate::apps::calendar;
use crate::apps::notes::{Asks, in_chat};
use crate::apps::vault::SecretCard;
use crate::assets::{Icon, icon};
use crate::chat::{Chat, now_ms};
use crate::theme::{self, color, tint};

/// The width of a card, and of a link's page.
const CARD: f32 = 420.;
/// Of a meeting's people, those with their picture.
const MAX_FACES: usize = 5;
/// A meeting can be joined from this much before it starts.
const JOIN_EARLY: i64 = 5 * 60 * 1000;

pub struct View {
    pub author: String,
    /// Who wrote the message this one answers.
    pub quoted: Option<String>,
    pub grouped: bool,
    pub revealed: bool,
    /// It was just jumped to.
    pub marked: bool,
    pub me: String,
    /// What to say of each reaction: who it is from.
    pub reacted: BTreeMap<String, String>,
    pub chat: Entity<Chat>,
    /// Of a secret of the Vault.
    pub secret: Option<Entity<SecretCard>>,
    pub can_react: bool,
    pub side: Side,
    /// The page of its first link, once it is known.
    pub preview: Option<(String, LinkPreview)>,
    /// Its words were asked for.
    pub transcribing: bool,
    /// The video that plays in the app, by its [`stage_id`], and where it goes.
    pub playing: Option<String>,
    pub spot: Spot,
    /// How wide the text can be, and how tall the list is.
    pub room: (f32, f32),
}

/// Which video of which message, on this side: the same message can be on both.
pub fn stage_id(side: Side, message_id: &str, what: &str) -> String {
    format!("{}{what}", stage_prefix(side, message_id))
}

pub fn stage_prefix(side: Side, message_id: &str) -> String {
    format!("{side:?}/{message_id}/")
}

/// Its text is what a person wrote and everyone reads.
fn is_plain(message: &Message) -> bool {
    !message.is_secret && message.kind.is_none() && message.deleted_at.is_none()
}

/// The link whose page shows under it.
pub fn preview_link(message: &Message) -> Option<String> {
    is_plain(message).then(|| links::preview_link(&message.text))?
}

/// What [`render`] draws of the message itself, as a number: equal keys look the same.
/// `extras`: what isn't in the message, like the page of its link.
pub fn key(
    message: &Message,
    author: &str,
    grouped: bool,
    revealed: bool,
    extras: (bool, bool, bool),
) -> u64 {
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
    message.transcript.hash(&mut hasher);
    if let Some(meeting) = &message.meeting {
        (&meeting.title, meeting.start_at, meeting.cancelled).hash(&mut hasher);
    }
    message.ai_notes.hash(&mut hasher);
    (author, grouped, revealed, extras).hash(&mut hasher);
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
    // Its author wrote it from their own WhatsApp.
    let from_whatsapp = message.via.as_deref() == Some("whatsapp");
    let faded = message.delivery == Some(Delivery::Pending);
    let sent = message.delivery.is_none() && message.deleted_at.is_none();
    let id = message.message_id.clone();
    let on_reveal = cx.listener(move |this, _: &ClickEvent, _, cx| this.reveal(&id, cx));
    let mut files = attachments::render(message, actions, images, window, cx);
    for (shown, file) in files.iter_mut().zip(&message.attachments) {
        let id = stage_id(view.side, &message.message_id, &file.key);
        if view.playing.as_ref() == Some(&id) {
            let shape = file.width.zip(file.height);
            // The one it showed before it played.
            let poster = images.read(cx).frame_of(&file.key);
            *shown = stage(file.name.clone(), shape, poster, &view, cx);
        }
    }
    let videos = videos(message, &view, images, window, cx);
    let page = page(&view, images, window, cx);
    // A card says it all: its text is for the apps that can't draw it.
    let card = match message
        .ai_notes
        .as_ref()
        .filter(|_| message.deleted_at.is_none())
    {
        Some(notes) => Some(notes_card(
            message, notes, &view, actions, images, window, cx,
        )),
        None => card(message, &view, cx),
    };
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
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme::STRONG))
                        .child(view.author.clone()),
                )
                .child(small(when::time_of(message.created_at)))
                .children(from_whatsapp.then(|| small("via WhatsApp".into())))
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
            (card.is_none() && (!message.text.is_empty() || message.deleted_at.is_some())).then(
                || {
                    bubble(
                        message,
                        mine,
                        content(message, view.revealed, Box::new(on_reveal)),
                    )
                },
            ),
        )
        .children((from_whatsapp && view.grouped).then(|| small("via WhatsApp".into())))
        .children((edited && view.grouped).then(|| small("(edited)".into())))
        .children(card)
        .children(videos)
        .children(page)
        .children(files)
        .children(transcript(message, &view, cx))
        .children(reactions(message, &view, cx))
        .children(replies(message, &view, cx))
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
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            this.open_menu(sk.clone(), event.position, window, cx)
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
            move |this, event: &ClickEvent, window, cx| {
                this.open_menu(more.clone(), event.position(), window, cx)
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

/// `You, Ana and Luis reacted with 👍`: three names, and how many more.
pub fn who_reacted(names: &[String], emoji: &str) -> String {
    let who = match names {
        [] => return String::new(),
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [one, two, three] => format!("{one}, {two} and {three}"),
        [shown @ .., _] if shown.len() == 3 => format!("{} and 1 other", shown.join(", ")),
        names => format!("{} and {} others", names[..3].join(", "), names.len() - 3),
    };
    format!("{who} reacted with {emoji}")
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
                        let who = view.reacted.get(&emoji).cloned().unwrap_or_default();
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
                            .tooltip(tip(who.into()))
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
    markdown(&message.message_id, &message.text)
}

pub fn markdown(id: &str, text: &str) -> AnyElement {
    let hsla = |token| gpui::Hsla::from(color(token));
    TextView::markdown(
        gpui::ElementId::Name(format!("text-{id}").into()),
        line_breaks(text),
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
    .code_block_actions(|block, _, _| {
        let code = block.code();
        div()
            .id("copy-code")
            .px_2()
            .py(px(2.))
            .rounded_md()
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(color(theme::MUTED))
            .bg(color(theme::RAISED))
            // It is over the code: only while it can be of use.
            .invisible()
            .group_hover("message", |s| s.visible())
            .hover(|s| s.text_color(color(theme::STRONG)))
            .child("Copy")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.to_string()))
            })
    })
    // Other people's text: tags stay text, and no picture is fetched from anywhere.
    .markdown_raw_html(false)
    .on_link_click(|url, _, _, cx| super::open_link(url, cx))
    .into_any_element()
}

/// Text as it is, that can be selected and copied. `id`: no other on screen has it.
pub fn copyable(
    id: impl Into<gpui::ElementId>,
    text: impl Into<gpui::SharedString>,
) -> SelectableText {
    SelectableText::new(id, text)
        .in_paint_order()
        .selection_color(tint(theme::PRIMARY, 0.33).into())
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

// --- Under the text ------------------------------------------------------------------------

/// A box of the width of a card, for what isn't text.
fn boxed() -> gpui::Div {
    div()
        .w(px(CARD))
        .max_w_full()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(color(theme::BORDER))
        .bg(color(theme::RAISED))
}

/// A picture from the web that fills its place, or nothing while it isn't here.
fn cover(
    address: &str,
    height: f32,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let physical = |side: f32| (side * window.scale_factor()).ceil() as u32;
    // Twice the height: a wide picture is cut at the sides.
    let max = gpui::size(physical(CARD * 1.5), physical(height * 2.));
    let found = images.update(cx, |images, cx| images.get(address, None, max, cx));
    let picture = match found {
        Picture::Ready(picture) => Some(picture),
        Picture::Loading => None,
        Picture::Failed => return None,
    };
    Some(
        div()
            .w_full()
            .h(px(height))
            .overflow_hidden()
            .bg(color(theme::HOVER))
            .children(picture.map(|picture| {
                gpui::img(picture)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
            }))
            .into_any_element(),
    )
}

/// A video that plays: the hole its window goes over, and what can be done with it.
fn stage(
    title: String,
    shape: Option<(u32, u32)>,
    poster: Option<Arc<gpui::RenderImage>>,
    view: &View,
    cx: &Context<ConversationView>,
) -> AnyElement {
    let (width, height) = stage_size(shape, view.room);
    let action = |id: &'static str, label: &'static str| {
        div()
            .id(id)
            .flex_none()
            .cursor_pointer()
            .text_color(color(theme::ACCENT))
            .child(label)
    };
    div()
        .w(px(width))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .w_full()
                .h(px(height))
                .relative()
                .bg(gpui::rgb(0x000000))
                // What is seen while something of the app is over it.
                .children(poster.map(|poster| {
                    gpui::img(poster)
                        .absolute()
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain)
                }))
                .child(view.spot.hole()),
        )
        .child(
            div()
                .flex()
                .gap_3()
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(
                    action("pop-out", "Open in a window")
                        .on_click(cx.listener(|this, _, _, cx| this.pop_out(cx))),
                )
                .child(
                    action("stop", "Close").on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                ),
        )
        .into_any_element()
}

/// As large as fits, up to a size, with the video's own shape or a screen's.
fn stage_size(shape: Option<(u32, u32)>, room: (f32, f32)) -> (f32, f32) {
    const MAX: (f32, f32) = (720., 480.);
    // All of it on screen, with its buttons.
    let tall = MAX.1.min((room.1 - 60.).max(135.));
    let (width, height) = shape
        .filter(|(width, height)| *width > 0 && *height > 0)
        .map_or((16., 9.), |(width, height)| (width as f32, height as f32));
    let scale = (MAX.0.min(room.0.max(240.)) / width).min(tall / height);
    ((width * scale).round(), (height * scale).round())
}

fn videos(
    message: &Message,
    view: &View,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut Context<ConversationView>,
) -> Vec<AnyElement> {
    if !is_plain(message) {
        return Vec::new();
    }
    let all: Vec<Video> = links::videos_in(&message.text);
    all.into_iter()
        .map(|video| {
            let id = stage_id(view.side, &message.message_id, &video.id);
            if view.playing.as_ref() == Some(&id) {
                let poster = images.read(cx).peek(&video.thumbnail());
                return stage("YouTube".into(), None, poster, view, cx);
            }
            let picture = cover(&video.thumbnail(), 236., images, window, cx);
            let play = div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(60.))
                        .h(px(42.))
                        .rounded(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::rgba(0x000000c0))
                        .child(icon(Icon::Play, 20.).text_color(gpui::rgb(0xffffff))),
                );
            boxed()
                .id(gpui::ElementId::Name(
                    format!("video-{}-{}", message.message_id, video.id).into(),
                ))
                .relative()
                .h(px(236.))
                .cursor_pointer()
                .children(picture)
                .child(play)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(ConversationEvent::YouTube {
                        id: id.clone(),
                        video: video.clone(),
                    })
                }))
                .into_any_element()
        })
        .collect()
}

/// The page of its first link: picture, title and a few lines.
fn page(
    view: &View,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut Context<ConversationView>,
) -> Option<AnyElement> {
    let (link, page) = view.preview.as_ref()?;
    let picture = page
        .image
        .as_deref()
        .and_then(|address| cover(address, CARD / 1.91, images, window, cx));
    let link = link.clone();
    Some(
        boxed()
            .id("link-preview")
            .cursor_pointer()
            .hover(|s| s.border_color(color(theme::ACCENT)))
            .on_click(move |_, _, cx| super::open_link(&link, cx))
            .children(picture)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .line_clamp(2)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(page.title.clone()),
                    )
                    .children(page.description.clone().map(|text| {
                        div()
                            .line_clamp(3)
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .text_color(color(theme::MUTED))
                            .child(text)
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon(Icon::Link, 12.))
                            .child(small(page.site.clone())),
                    ),
            )
            .into_any_element(),
    )
}

/// What a voice message says, or the button to ask for it.
fn transcript(
    message: &Message,
    view: &View,
    cx: &Context<ConversationView>,
) -> Option<AnyElement> {
    let audio = |f: &slack_core::model::Attachment| f.content_type.starts_with("audio/");
    if message.delivery.is_some() || !message.attachments.iter().any(audio) {
        return None;
    }
    if let Some(text) = &message.transcript {
        let (text, tone) = match text.is_empty() {
            true => ("No se escuchó voz en este audio.".to_owned(), theme::MUTED),
            false => (text.clone(), theme::TEXT),
        };
        return Some(
            div()
                .max_w(px(520.))
                .pl_3()
                .py_1()
                .border_l_2()
                .border_color(tint(theme::ACCENT, 0.5))
                .child(small("Transcripción".into()))
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(color(tone))
                        .child(text),
                )
                .into_any_element(),
        );
    }
    let sk = message.sk.clone();
    let label = match view.transcribing {
        true => "Transcribiendo…",
        false => "Transcribir",
    };
    Some(
        div()
            .flex()
            .child(
                div()
                    .id("transcribe")
                    .px(px(6.))
                    .py(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .child(icon(Icon::Captions, 13.))
                    .child(small(label.into()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chat.update(cx, |chat, cx| chat.transcribe(&sk, cx))
                    })),
            )
            .into_any_element(),
    )
}

// --- Cards -----------------------------------------------------------------------------------

/// A meeting, the notes of a call or a secret of the Vault.
fn card(message: &Message, view: &View, cx: &Context<ConversationView>) -> Option<AnyElement> {
    if message.deleted_at.is_some() {
        return None;
    }
    if let Some(meeting) = &message.meeting {
        return Some(meeting_card(message, meeting, view, cx));
    }
    // Its password can be read right here, by whoever may.
    if message.vault.is_some() {
        return view.secret.clone().map(IntoElement::into_any_element);
    }
    None
}

/// What the AI wrote of a call, with its recording.
fn notes_card(
    message: &Message,
    notes: &CallNotes,
    view: &View,
    actions: &Actions,
    images: &Entity<Images>,
    window: &mut Window,
    cx: &mut Context<ConversationView>,
) -> AnyElement {
    let player = notes.recording().and_then(|file| {
        let only = Message {
            attachments: vec![file],
            ..Message::default()
        };
        attachments::render(&only, actions, images, window, cx).pop()
    });
    let (this, asked) = (cx.weak_entity(), Box::new(message.clone()));
    let ask = move |asks: Asks, _: &mut Window, cx: &mut App| {
        let _ = this.update(cx, |_, cx| {
            cx.emit(ConversationEvent::Notes(asked.clone(), asks))
        });
    };
    let mine = message.user_id == view.me;
    in_chat(notes, mine, player, &view.chat, ask, cx).into_any_element()
}

fn event_of(meeting: &Meeting) -> Event {
    let day = |text: &Option<String>| text.as_deref().and_then(dates::parse);
    Event {
        all_day: meeting.all_day,
        start_at: meeting.start_at,
        end_at: meeting.end_at,
        start_date: day(&meeting.start_date),
        end_date: day(&meeting.end_date),
        recurrence: meeting.recurrence.clone(),
        exceptions: meeting
            .exceptions
            .iter()
            .filter_map(|date| dates::parse(date))
            .collect(),
        ..Event::default()
    }
}

/// When the card of a meeting says something else by itself: it is about to start, it starts, or
/// it is over.
pub fn turns_at(message: &Message, now: i64) -> Option<i64> {
    let meeting = message.meeting.as_ref()?;
    if meeting.all_day || meeting.cancelled || message.deleted_at.is_some() {
        return None;
    }
    let event = event_of(meeting);
    let next = match meeting.recurrence {
        Some(_) => event.upcoming(now)?,
        None => event,
    };
    [next.start_at - JOIN_EARLY, next.start_at, next.end_at]
        .into_iter()
        .find(|at| *at > now)
}

fn meeting_card(
    message: &Message,
    meeting: &Meeting,
    view: &View,
    cx: &Context<ConversationView>,
) -> AnyElement {
    let now = now_ms();
    let event = event_of(meeting);
    let rule = meeting.recurrence.as_ref();
    // Of a series, the one that is on or the next; none once it is over.
    let shown = match rule {
        Some(_) => event.upcoming(now),
        None => Some(event.clone()),
    };
    let calls = !meeting.all_day && !meeting.cancelled;
    let soon = shown
        .as_ref()
        .filter(|it| calls && now >= it.start_at - JOIN_EARLY && now < it.end_at);
    let (glyph, heading) = match (meeting.cancelled, rule) {
        (true, _) => (Icon::Calendar, "Meeting cancelled"),
        (_, Some(_)) => (Icon::Repeat, "Repeating meeting"),
        _ => (Icon::Calendar, "Meeting scheduled"),
    };
    let channel_id = message.channel_id.clone();
    let join = soon.map(|it| {
        let says = match now >= it.start_at {
            true => "Happening now",
            false => "Starts soon",
        };
        let button = card_button("Join call")
            .bg(color(theme::ONLINE))
            .text_color(color(theme::ON_COLOR))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ConversationEvent::Call {
                    channel_id: channel_id.clone(),
                    video: true,
                })
            }));
        (button, says)
    });
    let (join, says) = join.unzip();
    let when = match (&shown, rule) {
        (None, _) => "This series has ended.".to_owned(),
        (Some(it), Some(_)) => format!("Next: {}", calendar::describe(it)),
        (Some(it), None) => calendar::describe(it),
    };
    // Whole, and to be copied: it may have the link of the call.
    let details = (!meeting.description.is_empty()).then(|| {
        div().text_size(px(13.)).child(markdown(
            &format!("meeting-{}", message.message_id),
            &meeting.description,
        ))
    });
    let store = &view.chat.read(cx).store;
    let mut people = meeting.participants.clone();
    people.sort_by_key(|id| *id != view.me);
    let named: Vec<String> = people
        .iter()
        .map(|id| match *id == view.me {
            true => "You".to_owned(),
            false => store.name_of(id),
        })
        .collect();
    let faces = people.iter().take(MAX_FACES).map(|id| {
        let mine = *id == view.me;
        avatar(&store.name_of(id), mine, 22.)
    });
    let people = (!people.is_empty()).then(|| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_none().flex().gap(px(3.)).children(faces))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(color(theme::MUTED))
                    .child(listed(&named)),
            )
    });
    let path = format!("/app/calendar/{}", meeting.event_id);
    card_box(glyph, heading, &meeting.title)
        .children(says.map(|says| {
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::ONLINE))
                .child(says)
        }))
        .children(rule.map(|rule| small(recurrence::describe(rule, event.first_day()))))
        .child(div().text_color(color(theme::MUTED)).child(when))
        .children(details)
        .children(people)
        // Cancelled, the calendar no longer has it.
        .children((!meeting.cancelled).then(|| {
            div()
                .flex()
                .gap_2()
                .children(join)
                .child(card_button("Open in the calendar").on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(ConversationEvent::Web(path.clone()))),
                ))
        }))
        .into_any_element()
}

/// "You, Ana and Luis".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn card_box(glyph: Icon, heading: &'static str, title: &str) -> gpui::Div {
    boxed()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon(glyph, 13.).text_color(color(theme::ACCENT)))
                .child(small(heading.into())),
        )
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
}

fn card_button(label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(label)
        .px_3()
        .h(px(30.))
        .flex()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(color(theme::BORDER))
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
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
    use super::{JOIN_EARLY, Message, line_breaks, listed, stage_size, turns_at, who_reacted};

    #[test]
    fn a_meeting_card_knows_when_it_changes() {
        let mut message: Message = serde_json::from_value(serde_json::json!({
            "channelId": "c", "sk": "1", "messageId": "m", "userId": "u", "userEmail": "",
            "text": "", "createdAt": 1,
            "meeting": { "eventId": "e", "title": "T", "startAt": 1_000_000, "endAt": 2_000_000 }
        }))
        .unwrap();
        assert_eq!(turns_at(&message, 0), Some(1_000_000 - JOIN_EARLY));
        assert_eq!(turns_at(&message, 900_000), Some(1_000_000));
        assert_eq!(turns_at(&message, 1_000_000), Some(2_000_000));
        assert_eq!(turns_at(&message, 2_000_000), None);
        message.meeting.as_mut().unwrap().cancelled = true;
        assert_eq!(turns_at(&message, 0), None);
        let names = ["You", "Ana", "Luis"].map(str::to_owned);
        assert_eq!(listed(&names), "You, Ana and Luis");
        assert_eq!(listed(&names[..1]), "You");
    }

    #[test]
    fn a_reaction_says_whose_it_is() {
        let names = ["You", "Ana", "Luis", "Zoë", "Iván"].map(str::to_owned);
        assert_eq!(who_reacted(&names[..1], "👍"), "You reacted with 👍");
        assert_eq!(
            who_reacted(&names[..3], "👍"),
            "You, Ana and Luis reacted with 👍"
        );
        assert_eq!(
            who_reacted(&names[..4], "👍"),
            "You, Ana, Luis and 1 other reacted with 👍"
        );
        assert_eq!(
            who_reacted(&names, "👍"),
            "You, Ana, Luis and 2 others reacted with 👍"
        );
    }

    #[test]
    fn a_video_fits_where_it_plays() {
        assert_eq!(stage_size(None, (2000., 900.)), (720., 405.));
        assert_eq!(stage_size(None, (320., 900.)), (320., 180.));
        assert_eq!(stage_size(None, (2000., 330.)), (480., 270.));
        // Standing up, from a phone.
        assert_eq!(stage_size(Some((1080, 1920)), (2000., 900.)), (270., 480.));
        assert_eq!(stage_size(Some((0, 9)), (160., 900.)), (240., 135.));
    }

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
