//! The topic a meeting is filed under, for everyone in it: the usual kinds, one's own so far, or
//! a new one. The web's `NoteTopicPicker.tsx`.

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::apps::notes::{MAX_TOPIC, TopicCount, fold, topic_options};

use super::panel::NotePanel;
use crate::apps::AppEvent;
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, small};

/// Choosing it.
pub struct Picking {
    /// The topics of this person's other meetings.
    mine: Vec<TopicCount>,
    draft: Entity<InputState>,
    busy: bool,
    _typing: Subscription,
}

impl NotePanel {
    /// Opens the choice, or closes it.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.picking.take().is_some() {
            return;
        }
        let draft = kit::input("New topic…", "", window, cx);
        let _typing = cx.subscribe_in(&draft, window, |this, draft, event, window, cx| {
            match event {
                InputEvent::Change => super::keep_to(draft, MAX_TOPIC, window, cx),
                InputEvent::PressEnter { .. } => this.file_under_new(cx),
                _ => return,
            }
            cx.notify();
        });
        self.picking = Some(Picking {
            mine: Vec::new(),
            draft,
            busy: false,
            _typing,
        });
        let api = self.host.api.clone();
        let work = async move { api.note_topics().await };
        self.host.ask(work, cx, |this, answer, cx| {
            // Without them there are still the usual ones.
            if let (Some(picking), Ok(topics)) = (&mut this.picking, answer) {
                picking.mine = topics;
                cx.notify();
            }
        });
    }

    fn file_under_new(&mut self, cx: &mut Context<Self>) {
        let Some(picking) = &self.picking else { return };
        let topic = picking.draft.read(cx).value().trim().to_owned();
        if !topic.is_empty() {
            self.file(Some(topic), cx);
        }
    }

    /// `None`: under nothing.
    fn file(&mut self, topic: Option<String>, cx: &mut Context<Self>) {
        let Some(picking) = self.picking.as_mut().filter(|it| !it.busy) else {
            return;
        };
        picking.busy = true;
        cx.notify();
        let (api, note, to) = (self.host.api.clone(), self.note.clone(), topic.clone());
        let work = async move { api.file_note(&note, to.as_deref()).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            match answer {
                Ok(notes) => {
                    let text = match (topic, &notes.topic) {
                        (None, _) => "Topic removed".to_owned(),
                        (Some(topic), kept) => {
                            format!("Filed under {}", kept.as_ref().unwrap_or(&topic))
                        }
                    };
                    this.picking = None;
                    this.settled(notes, cx);
                    cx.emit(AppEvent::Toast(text));
                }
                Err(err) => {
                    if let Some(picking) = &mut this.picking {
                        picking.busy = false;
                    }
                    cx.emit(AppEvent::Toast(err.message));
                }
            }
            cx.notify();
        });
    }

    pub(super) fn topic(&self, cx: &Context<Self>) -> Div {
        let current = self.note.notes.topic.clone();
        let glyph = match self.picking {
            Some(_) => Icon::ChevronUp,
            None => Icon::ChevronDown,
        };
        let pill = div()
            .id("topic")
            .max_w_full()
            .h(px(28.))
            .px_3()
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx)));
        let pill = match current {
            Some(_) => pill
                .border_color(tint(theme::PRIMARY, 0.5))
                .bg(tint(theme::PRIMARY, 0.15))
                .hover(|s| s.bg(tint(theme::PRIMARY, 0.25))),
            None => pill
                .border_dashed()
                .border_color(color(theme::BORDER))
                .text_color(color(theme::MUTED))
                .hover(|s| s.text_color(color(theme::TEXT))),
        };
        let name = current.unwrap_or_else(|| "Add a topic".into());
        let pill = pill
            .child(icon(Icon::Folder, 13.))
            .child(div().min_w_0().truncate().child(name))
            .child(icon(glyph, 13.));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(pill)
            .children(self.picking.as_ref().map(|it| self.choices(it, cx)))
    }

    fn choices(&self, picking: &Picking, cx: &Context<Self>) -> AnyElement {
        let current = self.note.notes.topic.as_deref().map(fold);
        let options = topic_options(&picking.mine);
        let options = options.into_iter().enumerate().map(|(ix, topic)| {
            let on = current.as_ref() == Some(&fold(&topic));
            let to = topic.clone();
            let option = div()
                .id(("option", ix))
                .h(px(26.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap_1()
                .rounded_full()
                .border_1()
                .cursor_pointer()
                .text_size(px(12.))
                .children(on.then(|| icon(Icon::Check, 12.).text_color(color(theme::ACCENT))))
                .child(topic)
                .on_click(cx.listener(move |this, _, _, cx| match on {
                    // It is already there.
                    true => {
                        this.picking = None;
                        cx.notify();
                    }
                    false => this.file(Some(to.clone()), cx),
                }));
            match on {
                true => option
                    .border_color(color(theme::PRIMARY))
                    .bg(tint(theme::PRIMARY, 0.2)),
                false => option
                    .border_color(color(theme::BORDER))
                    .text_color(color(theme::MUTED))
                    .hover(|s| s.text_color(color(theme::TEXT))),
            }
        });
        let empty = picking.draft.read(cx).value().trim().is_empty();
        let add = kit::primary("add-topic", "Add")
            .on_click(cx.listener(|this, _, _, cx| this.file_under_new(cx)));
        let remove = current.is_some().then(|| {
            div()
                .id("remove-topic")
                .px(px(6.))
                .py(px(2.))
                .flex()
                .items_center()
                .gap_1()
                .rounded_md()
                .cursor_pointer()
                .text_color(color(theme::MUTED))
                .hover(|s| s.text_color(color(theme::DANGER)))
                .child(icon(Icon::Close, 12.))
                .child(div().text_size(px(12.)).child("Remove topic"))
                .on_click(cx.listener(|this, _, _, cx| this.file(None, cx)))
        });
        let content = kit::card()
            .w_full()
            .p_3()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(small(
                "File this meeting under a topic, for everyone in it.",
            ))
            .child(div().flex().flex_wrap().gap(px(6.)).children(options))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        kit::boxed()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&picking.draft)),
                    )
                    .child(kit::off_if(empty, add)),
            )
            .children(remove);
        kit::off_if(picking.busy, content).into_any_element()
    }
}
