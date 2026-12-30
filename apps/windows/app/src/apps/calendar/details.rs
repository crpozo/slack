//! What there is to know of an event, and what this person may do with it: the web's
//! `EventDetailsModal`.

use std::future::Future;

use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::input::{Input, InputState};
use slack_core::api::ApiError;
use slack_core::apps::calendar::{Event, Kind, MAX_NOTE, Status};
use slack_core::apps::recurrence;

use super::{Answer, local, name_of_kind, state_chip};
use crate::apps::Host;
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::message::{copyable, markdown};
use crate::ui::{avatar, kit};

/// What waits for a "Sure?".
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asking {
    /// To delete it, with all of its meetings if it is a series.
    All,
    /// To cancel only this meeting.
    One,
}

pub struct Details {
    host: Host,
    /// Of a series, the meeting that was opened.
    event: Event,
    /// The series it belongs to, or itself.
    whole: Event,
    /// For whoever asked for the vacation.
    note: Entity<InputState>,
    asking: Option<Asking>,
    busy: bool,
    error: Option<String>,
    scroll: ScrollHandle,
}

impl EventEmitter<Answer> for Details {}

impl Details {
    pub fn new(
        host: Host,
        event: Event,
        whole: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let note = kit::input("Note for the requester (optional)", "", window, cx);
        note.update(cx, |input, cx| {
            input.set_validator(|text, _| text.chars().count() <= MAX_NOTE, cx);
        });
        Self {
            host,
            event,
            whole,
            note,
            asking: None,
            busy: false,
            error: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// What it shows: an event, or one meeting of a series.
    pub fn key(&self) -> String {
        self.event.key()
    }

    /// What was asked for hasn't been answered yet.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// It changed while it was open.
    pub fn set(&mut self, event: Event, whole: Event, cx: &mut Context<Self>) {
        self.event = event;
        self.whole = whole;
        cx.notify();
    }

    fn is_series(&self) -> bool {
        self.event.recurrence.is_some()
    }

    fn may_edit(&self, cx: &Context<Self>) -> bool {
        match self.event.kind {
            Kind::Meeting => self.event.created_by == self.host.me(cx),
            Kind::Holiday => self.host.is_admin(cx),
            Kind::Vacation => false,
        }
    }

    fn may_delete(&self, cx: &Context<Self>) -> bool {
        let (event, me) = (&self.event, self.host.me(cx));
        self.host.is_admin(cx)
            || match event.kind {
                Kind::Meeting => event.created_by == me,
                Kind::Holiday => false,
                Kind::Vacation => event.owner() == me && (event.is_pending() || event.is_direct()),
            }
    }

    fn delete_label(&self) -> &'static str {
        match self.event.kind {
            Kind::Vacation if self.event.is_direct() => "Remove vacation",
            Kind::Vacation => "Cancel request",
            _ if self.is_series() => "Delete series",
            _ => "Delete",
        }
    }

    // --- What it does --------------------------------------------------------------------

    fn run(
        &mut self,
        work: impl Future<Output = Result<Answer, ApiError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.host.ask(work, cx, |this, answer, cx| match answer {
            Ok(answer) => cx.emit(answer),
            Err(err) => {
                this.busy = false;
                this.asking = None;
                this.error = Some(err.message);
                cx.notify();
            }
        });
        cx.notify();
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        let (api, event_id) = (self.host.api.clone(), self.event.event_id.clone());
        if let (Some(Asking::One), Some(date)) = (self.asking, self.event.occurrence) {
            let work = async move {
                let event = api.calendar_cancel_one(&event_id, date).await?;
                let says = "That meeting was cancelled; the rest of the series stays.";
                Ok(Answer::Saved {
                    event,
                    balance: None,
                    says: says.into(),
                })
            };
            return self.run(work, cx);
        }
        let says = match self.event.kind {
            Kind::Vacation if self.event.is_direct() => "Vacation removed; the days are back.",
            Kind::Vacation => "Request cancelled; the days are back.",
            _ if self.is_series() => "Series deleted.",
            _ => "Deleted.",
        };
        let work = async move {
            api.calendar_delete(&event_id).await?;
            Ok(Answer::Gone {
                event_id,
                says: says.into(),
            })
        };
        self.run(work, cx);
    }

    fn decide(&mut self, approve: bool, cx: &mut Context<Self>) {
        let (api, event_id) = (self.host.api.clone(), self.event.event_id.clone());
        let note = self.note.read(cx).value().trim().to_owned();
        let work = async move {
            let event = api.vacation_decide(&event_id, approve, &note).await?;
            let says = match approve {
                true => "Vacation approved.",
                false => "Vacation rejected.",
            };
            Ok(Answer::Saved {
                event,
                balance: None,
                says: says.into(),
            })
        };
        self.run(work, cx);
    }

    // --- Drawing -------------------------------------------------------------------------

    fn buttons(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut buttons = Vec::new();
        let ask = |asking: Asking| {
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.asking = Some(asking);
                cx.notify();
            })
        };
        let left = div().mr_auto().flex().items_center().gap_1();
        let label = self.delete_label();
        match self.asking {
            None if self.may_delete(cx) => {
                let one = self.event.occurrence.is_some();
                let left = left
                    .children(one.then(|| {
                        risky("cancel-one", "Cancel this meeting").on_click(ask(Asking::One))
                    }))
                    .child(risky("delete", label).on_click(ask(Asking::All)));
                buttons.push(left.into_any_element());
            }
            None => {}
            Some(asking) => {
                let (sure, yes) = match asking {
                    Asking::One => ("Cancel only this one?", "Yes, cancel it".to_owned()),
                    Asking::All => (
                        match self.is_series() {
                            true => "Delete every meeting?",
                            false => "Sure?",
                        },
                        format!("Yes, {}", label.to_lowercase()),
                    ),
                };
                let yes = if self.busy { "…".to_owned() } else { yes };
                let yes = kit::danger("yes", yes)
                    .on_click(cx.listener(|this, _, _, cx| this.confirmed(cx)));
                let no = kit::quiet("no", "No").on_click(cx.listener(|this, _, _, cx| {
                    if !this.busy {
                        this.asking = None;
                        cx.notify();
                    }
                }));
                let left = left
                    .gap_2()
                    .child(kit::muted(sure))
                    .child(kit::off_if(self.busy, yes))
                    .child(no);
                buttons.push(left.into_any_element());
            }
        }
        if self.may_edit(cx) {
            let label = if self.is_series() {
                "Edit series"
            } else {
                "Edit"
            };
            let edit = kit::quiet("edit", label)
                .child(icon(Icon::Pencil, 13.))
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.busy {
                        cx.emit(Answer::Edit(this.whole.clone()));
                    }
                }));
            buttons.push(edit.into_any_element());
        }
        let close = kit::quiet("close", "Close")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::Close)));
        buttons.push(close.into_any_element());
        buttons
    }

    fn heading(&self, cx: &Context<Self>) -> Div {
        let (event, whole) = (&self.event, &self.whole);
        let title = match event.kind {
            Kind::Vacation => format!("{} · Vacation", self.host.name_of(event.owner(), cx)),
            _ => event.title.clone(),
        };
        let line = |glyph: Icon, text: String| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(glyph, 15.))
                .child(kit::muted(text))
        };
        let repeats = whole.recurrence.as_ref().map(|rule| {
            let said = recurrence::describe(rule, whole.first_day());
            let said = match whole.exceptions.len() {
                0 => said,
                cancelled => format!("{said} · {cancelled} cancelled"),
            };
            line(Icon::Repeat, said)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(kit::title(title).text_size(px(18.)).line_height(px(25.)))
            .child(line(Icon::Calendar, local::describe(event)))
            .children(repeats)
    }

    fn vacation(&self, cx: &Context<Self>) -> Div {
        let event = &self.event;
        let unit = if event.days == 1 { "day" } else { "days" };
        let takes = format!(
            "{} working {unit} of {}",
            event.days,
            event.first_day().year()
        );
        let direct = event.is_direct().then(|| {
            let who = self.host.name_of(&event.created_by, cx);
            kit::muted(format!("Registered directly by {who}, without a request."))
        });
        let note = (!event.note.is_empty()).then(|| {
            div()
                .flex()
                .gap_1()
                .child(kit::muted("Note:").flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(copyable("vacation-note", event.note.clone())),
                )
        });
        let decided = event.decided_by.as_ref().map(|who| {
            let state = event.status.map_or("", Status::label);
            let who = self.host.name_of(who, cx);
            let why = event.decision_note.as_ref().filter(|it| !it.is_empty());
            let why = why.map_or_else(String::new, |why| format!(": “{why}”"));
            kit::muted(format!("{state} by {who}{why}"))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(state_chip(event))
                    .child(kit::muted(takes)),
            )
            .children(direct)
            .children(note)
            .children(decided)
    }

    fn people(&self, cx: &Context<Self>) -> Div {
        let me = self.host.me(cx);
        let people = self.event.participants.iter().map(|id| {
            let name = self.host.name_of(id, cx);
            let organizes = *id == self.event.created_by;
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .pl_1()
                .pr_3()
                .py_1()
                .rounded_full()
                .bg(color(theme::BACKGROUND))
                .child(avatar(&name, id == me, 24.).rounded_full())
                .child(name)
                .children(organizes.then(|| kit::small("organizer")))
        });
        let people = div().flex().flex_wrap().gap_2().children(people);
        kit::field("Participants", people)
    }

    /// An admin's answer.
    fn decision(&self, cx: &Context<Self>) -> Div {
        let approve = kit::primary("approve", "Approve")
            .flex_1()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| this.decide(true, cx)));
        let reject = risky("reject", "Reject")
            .flex_1()
            .justify_center()
            .border_1()
            .border_color(tint(theme::DANGER, 0.5))
            .on_click(cx.listener(|this, _, _, cx| this.decide(false, cx)));
        div()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(kit::strong("Decision"))
            .child(kit::boxed().child(Input::new(&self.note)))
            .child(kit::off_if(
                self.busy,
                div().flex().gap_2().child(approve).child(reject),
            ))
    }
}

/// Red text that takes something away.
fn risky(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(32.))
        .px_3()
        .flex()
        .items_center()
        .rounded_md()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color(theme::DANGER))
        .hover(|s| s.bg(tint(theme::DANGER, 0.1)))
        .child(label)
}

impl Render for Details {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let event = &self.event;
        let is = |kind: Kind| event.kind == kind;
        let about = (!is(Kind::Vacation) && !event.description.is_empty())
            .then(|| markdown(&format!("event-{}", event.event_id), &event.description));
        let waits = is(Kind::Vacation) && event.is_pending() && self.host.is_admin(cx);
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.heading(cx))
            .children(is(Kind::Vacation).then(|| self.vacation(cx)))
            .children(about)
            .children(is(Kind::Meeting).then(|| self.people(cx)))
            .children(waits.then(|| self.decision(cx)))
            .children(self.error.clone().map(|error| kit::told(error, false)));
        let view = cx.weak_entity();
        kit::dialog(
            name_of_kind(event.kind),
            620.,
            &self.scroll,
            body,
            self.buttons(cx),
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(Answer::Close));
            },
        )
    }
}
