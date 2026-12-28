//! What narrows the notes down: words, the topic of the meeting, the AI's categories and its
//! tags. A column in a wide window, and over the notes in a narrow one.

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    px,
};
use slack_core::apps::notes::{Filed, Note, category_counts, fold, top_tags};

use super::{Notes, dot};
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, small};
use crate::ui::tip;

/// Of the tags, how many are shown until the rest are asked for.
const TAGS: usize = 8;

/// One to choose: a row in the column, a pill over the notes.
fn choice(
    id: impl Into<ElementId>,
    wide: bool,
    on: bool,
    mark: Option<AnyElement>,
    label: impl Into<SharedString>,
    count: Option<usize>,
) -> Stateful<Div> {
    let name = div().min_w_0().truncate().child(label.into());
    let count = count.map(|count| small(count.to_string()));
    let choice = div().id(id).flex().items_center().cursor_pointer();
    let choice = match wide {
        true => choice
            .w_full()
            .h(px(32.))
            .px_2()
            .gap(px(10.))
            .rounded_lg()
            .children(mark)
            .child(name.flex_1()),
        false => choice
            .max_w(px(260.))
            .h(px(28.))
            .px_3()
            .gap(px(6.))
            .rounded_full()
            .border_1()
            .border_color(color(if on { theme::PRIMARY } else { theme::BORDER }))
            .text_size(px(12.))
            .children(mark)
            .child(name),
    };
    let choice = choice.children(count);
    match on {
        true => choice
            .font_weight(FontWeight::SEMIBOLD)
            .bg(tint(theme::PRIMARY, 0.2)),
        false => choice
            .text_color(color(theme::MUTED))
            .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT))),
    }
}

/// All the choices of one kind: with its name above, or side by side.
fn part(wide: bool, name: &'static str, choices: Vec<AnyElement>) -> Div {
    match wide {
        true => div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                small(name.to_uppercase())
                    .px_2()
                    .pb_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(choices),
        false => div().flex().flex_wrap().gap_2().children(choices),
    }
}

impl Notes {
    pub(super) fn filters(&self, wide: bool, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(if wide { 20. } else { 12. }))
            .child(kit::search(&self.query))
            .children(self.topics(wide, cx))
            .child(self.categories(wide, cx))
            .children(self.tags(wide, cx))
    }

    /// The kinds of meeting that people filed theirs under.
    fn topics(&self, wide: bool, cx: &Context<Self>) -> Option<Div> {
        let current = self.hub.topic().map(fold);
        if self.hub.topics.is_empty() && current.is_none() {
            return None;
        }
        let folder = || Some(icon(Icon::Folder, 13.).into_any_element());
        let every = choice(
            "every-topic",
            wide,
            current.is_none(),
            folder(),
            "All meetings",
            None,
        );
        let every = every.on_click(cx.listener(|this, _, _, cx| this.pick_topic(None, cx)));
        let mut choices = vec![every.into_any_element()];
        choices.extend(self.hub.topics.iter().enumerate().map(|(ix, it)| {
            let on = current.as_ref() == Some(&fold(&it.topic));
            let (label, count) = (it.topic.clone(), Some(it.count as usize));
            let topic = it.topic.clone();
            choice(("topic", ix), wide, on, folder(), label, count)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_topic(Some(topic.clone()), cx);
                }))
                .into_any_element()
        }));
        Some(part(wide, "Meeting topics", choices))
    }

    fn categories(&self, wide: bool, cx: &Context<Self>) -> Div {
        let filed = self.filter.filed;
        let notes = self.of_person(cx);
        // Pressed again, it goes back to all of them.
        let pick = |to: Filed| {
            let to = if to == filed { Filed::Anywhere } else { to };
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                this.pick_category(to, cx);
            })
        };
        let blank = || wide.then(|| div().flex_none().size(px(8.)).into_any_element());
        let every = choice(
            "every-category",
            wide,
            filed == Filed::Anywhere,
            blank(),
            "All notes",
            Some(notes.len()),
        );
        let mut choices = vec![every.on_click(pick(Filed::Anywhere)).into_any_element()];
        let counts = category_counts(&notes).into_iter();
        choices.extend(counts.map(|(category, count)| {
            let to = Filed::In(category);
            let mark = Some(dot(category, 8.).into_any_element());
            let (id, label) = (category.label(), category.label());
            choice(id, wide, filed == to, mark, label, Some(count))
                .tooltip(tip(category.hint().into()))
                .on_click(pick(to))
                .into_any_element()
        }));
        let everyones = self.hub.notes().iter();
        let unsorted = everyones.filter(|it| it.notes.is_unsorted()).count();
        if unsorted > 0 {
            let to = Filed::Nowhere;
            let rest = choice(
                "unsorted",
                wide,
                filed == to,
                blank(),
                "Unsorted",
                Some(unsorted),
            );
            choices.push(rest.on_click(pick(to)).into_any_element());
        }
        part(wide, "Categories", choices)
    }

    /// The tags of the notes of the category that is chosen.
    fn tags(&self, wide: bool, cx: &Context<Self>) -> Option<Div> {
        let mut notes: Vec<&Note> = self.of_person(cx);
        notes.retain(|note| match self.filter.filed {
            Filed::Anywhere => true,
            Filed::Nowhere => note.notes.category.is_none(),
            Filed::In(category) => note.notes.category == Some(category),
        });
        let mut tags = top_tags(&notes);
        if tags.is_empty() {
            return None;
        }
        let chosen = fold(&self.filter.tag);
        let more = tags.len().saturating_sub(TAGS);
        if !self.all_tags && more > 0 {
            // The chosen one is always in sight.
            let rest = tags.split_off(TAGS);
            tags.extend(rest.into_iter().find(|(tag, _)| fold(tag) == chosen));
        }
        let mut choices: Vec<AnyElement> = tags
            .into_iter()
            .enumerate()
            .map(|(ix, (tag, count))| {
                let on = fold(&tag) == chosen;
                let to = if on { String::new() } else { tag.clone() };
                let edge = match on {
                    true => color(theme::PRIMARY),
                    false => color(theme::RAISED),
                };
                let it = super::tag(&tag)
                    .id(("tag", ix))
                    .flex()
                    .gap_1()
                    .border_1()
                    .border_color(edge)
                    .bg(match on {
                        true => tint(theme::PRIMARY, 0.2),
                        false => color(theme::RAISED),
                    })
                    .cursor_pointer()
                    .hover(|s| s.text_color(color(theme::TEXT)))
                    .children((count > 1).then(|| div().opacity(0.6).child(count.to_string())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_tag(to.clone(), cx);
                    }));
                it.into_any_element()
            })
            .collect();
        if more > 0 {
            let label = match self.all_tags {
                true => "Show fewer".to_owned(),
                false => format!("+{more} more"),
            };
            let all = kit::link("all-tags", label).px_1().text_size(px(12.));
            let all = all.on_click(cx.listener(|this, _, _, cx| {
                this.all_tags = !this.all_tags;
                this.settle(cx);
            }));
            choices.push(all.into_any_element());
        }
        let cloud = div().flex().flex_wrap().gap(px(6.)).children(choices);
        Some(match wide {
            true => part(wide, "AI tags", vec![cloud.px_1().into_any_element()]),
            false => cloud,
        })
    }
}
