//! "Add task": the same form as its details, filled in before there is a task. The web's
//! `NewTaskModal.tsx`: nothing is saved until Create, though its files go up as they are added.

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, ExternalPaths, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState, Paste, Textarea, TextareaState};
use slack_core::apps::tasks::{MAX_DESCRIPTION, MAX_NOTES, MAX_TITLE, TaskDraft};

use super::files::{self, Files, Owner};
use super::form::{self, ProjectEvent, ProjectField};
use super::work::Work;
use crate::apps::AppEvent;
use crate::ui::Cover;
use crate::ui::kit::{self, Select};

const DETAILS: &str = "details";
const NOTES: &str = "notes";

pub struct NewTask {
    work: Entity<Work>,
    board_id: String,
    title: Entity<InputState>,
    description: Entity<TextareaState>,
    project: Entity<ProjectField>,
    assignee: Entity<Select>,
    notes: Entity<TextareaState>,
    files: Entity<Files>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AppEvent> for NewTask {}

impl NewTask {
    pub fn new(
        work: Entity<Work>,
        board_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = work.read(cx).host.clone();
        let title = kit::input("What needs to be done?", "", window, cx);
        let description = kit::area(
            "A line or two shown on the card (optional). Paste a screenshot to add it.",
            "",
            (2, 6),
            window,
            cx,
        );
        let notes = kit::area(
            "Context, links, decisions… (paste screenshots too)",
            "",
            (6, 14),
            window,
            cx,
        );
        let project = {
            let (work, board_id) = (work.clone(), board_id.clone());
            cx.new(|cx| ProjectField::new(work, board_id, "", window, cx))
        };
        let options = form::assignees(work.read(cx), &board_id, cx);
        let assignee = cx.new(|_| Select::new(options, ""));
        let files = cx.new(|cx| Files::new(host, board_id.clone(), Owner::Draft, cx));
        title.update(cx, |input, cx| input.focus(window, cx));
        let mut _subscriptions = vec![
            cx.subscribe_in(
                &title,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::Change => {
                        form::keep_to(input, MAX_TITLE, window, cx);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.create(cx),
                    _ => {}
                },
            ),
            cx.subscribe(&project, |this, _, event, cx| {
                if matches!(event, ProjectEvent::Entered) {
                    this.create(cx);
                }
            }),
            // Whether they are all up decides if it can be created.
            cx.observe(&files, |_, _, cx| cx.notify()),
            cx.subscribe(&files, |_, _, event: &AppEvent, cx| cx.emit(event.clone())),
        ];
        for (field, max) in [(&description, MAX_DESCRIPTION), (&notes, MAX_NOTES)] {
            _subscriptions.push(cx.subscribe_in(
                field,
                window,
                move |_, input, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        form::keep_clean(input, window, cx);
                        form::keep_to(input, max, window, cx);
                    }
                },
            ));
        }
        Self {
            work,
            board_id,
            title,
            description,
            project,
            assignee,
            notes,
            files,
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    fn can_create(&self, cx: &Context<Self>) -> bool {
        !self.title.read(cx).value().trim().is_empty() && !self.files.read(cx).is_uploading()
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if !self.can_create(cx) {
            return;
        }
        let assignee = self.assignee.read(cx).value().to_owned();
        let draft = TaskDraft {
            title: self.title.read(cx).value().trim().to_owned(),
            description: self.description.read(cx).value().trim().to_owned(),
            assignee_id: Some(assignee).filter(|id| !id.is_empty()),
            project: self.project.read(cx).value(cx),
            notes: self.notes.read(cx).value().trim().to_owned(),
            attachments: self.files.read(cx).list(cx),
        };
        let board_id = self.board_id.clone();
        self.work
            .update(cx, |work, cx| work.create_task(&board_id, draft, cx));
        cx.emit(AppEvent::Close);
    }

    /// A text of several lines where files can be pasted.
    fn text(
        &self,
        label: &'static str,
        field: &'static str,
        input: &Entity<TextareaState>,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let area = div()
            .capture_action(cx.listener(move |this, _: &Paste, _, cx| {
                if this.files.update(cx, |files, cx| files.paste(field, cx)) {
                    cx.stop_propagation();
                }
            }))
            .child(kit::boxed().child(Textarea::new(input)));
        kit::field(label, area).children(self.files.read(cx).pasting(field))
    }
}

impl Render for NewTask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let uploading = self.files.read(cx).is_uploading();
        let title = kit::boxed()
            .text_size(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(Input::new(&self.title));
        let body = div()
            .id("task")
            .group(files::GROUP)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.files.update(cx, |files, cx| files.dropped(paths, cx));
            }))
            .flex()
            .flex_col()
            .gap_5()
            .child(kit::field("Title", title))
            .child(self.text("Details", DETAILS, &self.description, cx))
            .child(form::project_and_assignee(&self.project, &self.assignee))
            .child(self.text("Notes", NOTES, &self.notes, cx))
            .child(self.files.clone());
        let label = if uploading { "Uploading…" } else { "Create" };
        let create = kit::off_if(!self.can_create(cx), kit::primary("create", label));
        let buttons = vec![
            kit::quiet("cancel", "Cancel")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close)))
                .into_any_element(),
            create
                .on_click(cx.listener(|this, _, _, cx| this.create(cx)))
                .into_any_element(),
        ];
        let view = cx.weak_entity();
        kit::dialog(
            "New task",
            672.,
            &self.scroll,
            body,
            buttons,
            move |_, cx| {
                // A click on a picture shown over this one isn't a click outside.
                if !Cover::any(cx) {
                    let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
                }
            },
        )
    }
}
