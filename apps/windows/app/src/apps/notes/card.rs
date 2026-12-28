//! One meeting among the others: what it was about, when and with whom, and what came out of it.
//! All of it opens its notes.

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use slack_core::apps::notes::{Filed, Note, State, action_items, moment, preview};

use super::{Notes, dot, tag, with};
use crate::assets::{Icon, icon};
use crate::chat::now_ms;
use crate::theme::{self, color, tint};
use crate::ui::kit::{small, strong};
use crate::ui::{avatar, tip, when};

/// How many of its tags are shown.
const TAGS: usize = 3;

/// What takes reading all of a summary.
#[derive(Clone)]
pub struct Brief {
    preview: SharedString,
    actions: usize,
}

impl Brief {
    fn of(note: &Note) -> Self {
        if note.notes.status != State::Ready {
            return Self {
                preview: SharedString::default(),
                actions: 0,
            };
        }
        Self {
            preview: preview(&note.notes.summary).into(),
            actions: action_items(&note.notes.summary).len(),
        }
    }
}

impl Notes {
    pub(super) fn card(&mut self, note: &Note, wide: bool, cx: &Context<Self>) -> AnyElement {
        let key = note.key();
        let brief = self.briefs.entry(key.clone());
        let brief = brief.or_insert_with(|| Brief::of(note)).clone();
        let peer = self.name_of_peer(note, cx);
        let notes = &note.notes;
        let body = div()
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(color(theme::MUTED));
        let body = match notes.status {
            State::Pending => body.child("Writing the notes…"),
            State::Failed => {
                let error = notes.error.clone();
                body.child(error.unwrap_or_else(|| "The notes couldn't be written.".into()))
            }
            State::Ready => body.line_clamp(2).child(brief.preview.clone()),
        };
        let about = match wide {
            true => div().flex_1().min_w_0(),
            false => div().w_full(),
        };
        let about = about
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(self.filed(note, cx))
            .child(strong(note.title(&peer)).text_size(px(15.)))
            .child(body)
            .children(self.card_tags(note, cx));
        let facts = facts(note, &peer, brief.actions, wide);
        let card = div()
            .id(ElementId::Name(key.clone().into()))
            .mb(px(10.))
            .px_4()
            .py(px(14.))
            .flex()
            .rounded(px(12.))
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .cursor_pointer()
            .hover(|s| s.border_color(tint(theme::PRIMARY, 0.5)))
            .on_click(cx.listener(move |this, _, window, cx| this.show(&key, window, cx)));
        let card = match wide {
            true => card.items_start().gap_6(),
            false => card.flex_col().gap_3(),
        };
        card.child(about).child(facts).into_any_element()
    }

    /// Its category and its topic: each shows the others like it.
    fn filed(&self, note: &Note, cx: &Context<Self>) -> Option<Div> {
        let notes = &note.notes;
        let pill = || {
            div()
                .min_w_0()
                .px_2()
                .h(px(22.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_full()
                .border_1()
                .border_color(color(theme::BORDER))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color(theme::MUTED))
        };
        let category = match notes.category {
            Some(category) => {
                let says = format!("Show {} notes", category.label().to_lowercase());
                let pill = pill()
                    .id("category")
                    .cursor_pointer()
                    .hover(|s| s.text_color(color(theme::TEXT)))
                    .tooltip(tip(says.into()))
                    .child(dot(category, 6.))
                    .child(category.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Without opening the card.
                        cx.stop_propagation();
                        this.pick_category(Filed::In(category), cx);
                    }));
                Some(pill.into_any_element())
            }
            None if notes.status == State::Ready => {
                Some(pill().border_dashed().child("Unsorted").into_any_element())
            }
            None => None,
        };
        let topic = notes.topic.clone().filter(|topic| !topic.is_empty());
        let topic = topic.map(|topic| {
            let says = format!("Show the meetings filed under {topic}");
            pill()
                .id("topic")
                .border_color(tint(theme::PRIMARY, 0.))
                .bg(tint(theme::PRIMARY, 0.15))
                .text_color(color(theme::TEXT))
                .cursor_pointer()
                .hover(|s| s.bg(tint(theme::PRIMARY, 0.25)))
                .tooltip(tip(says.into()))
                .child(icon(Icon::Folder, 12.))
                .child(div().min_w_0().truncate().child(topic.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.pick_topic(Some(topic.clone()), cx);
                }))
                .into_any_element()
        });
        let any = category.is_some() || topic.is_some();
        any.then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(category)
                .children(topic)
        })
    }

    fn card_tags(&self, note: &Note, cx: &Context<Self>) -> Option<Div> {
        let tags = &note.notes.tags;
        let shown = tags.iter().take(TAGS).enumerate().map(|(ix, text)| {
            let to = text.clone();
            tag(text)
                .id(("tag", ix))
                .bg(color(theme::BACKGROUND))
                .cursor_pointer()
                .hover(|s| s.text_color(color(theme::TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.pick_tag(to.clone(), cx);
                }))
        });
        let more = tags.len().saturating_sub(TAGS);
        (!tags.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(shown)
                .children((more > 0).then(|| small(format!("+{more}"))))
        })
    }
}

/// When and with whom, and what came out of it.
fn facts(note: &Note, peer: &str, actions: usize, wide: bool) -> Div {
    let notes = &note.notes;
    let count = |glyph: Icon, count: usize, says: String, tone| {
        div()
            .id(ElementId::Name(says.clone().into()))
            .flex()
            .items_center()
            .gap_1()
            .tooltip(tip(says.into()))
            .child(icon(glyph, 13.).text_color(color(tone)))
            .children((count > 0).then(|| small(count.to_string()).text_color(color(tone))))
    };
    let actions = (actions > 0).then(|| {
        let says = format!("{actions} action items");
        count(Icon::CheckCircle, actions, says, theme::MUTED)
    });
    let kept = notes.audio.is_some().then(|| {
        let says = "Recording kept".to_owned();
        count(Icon::Mic, 0, says, theme::MUTED)
    });
    let sent = notes.sent_to_board.as_ref().map(|sent| {
        let says = format!("Sent to {}", sent.board_name);
        count(Icon::Kanban, sent.count as usize, says, theme::ACCENT)
    });
    let name = if peer.is_empty() { "?" } else { peer };
    let time = when::time_of(note.created_at);
    let (day, today) = (when::day_of(note.created_at), when::day_of(now_ms()));
    let at = small(format!(
        "{} · {}",
        moment(day, &time, today),
        notes.length()
    ));
    let who = div()
        .min_w_0()
        .max_w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(avatar(name, false, 20.))
        .child(small(with(peer)).min_w_0().truncate());
    let came = div()
        .flex_none()
        .flex()
        .items_center()
        .gap_3()
        .children(actions)
        .children(kept)
        .children(sent)
        .child(icon(Icon::ChevronRight, 13.));
    match wide {
        true => div()
            .flex_none()
            .w(px(208.))
            .flex()
            .flex_col()
            .items_end()
            .gap_2()
            .child(at)
            .child(who)
            .child(came),
        false => div()
            .pt(px(10.))
            .flex()
            .items_center()
            .gap_3()
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(who)
            .child(came)
            .child(at.ml_auto()),
    }
}
