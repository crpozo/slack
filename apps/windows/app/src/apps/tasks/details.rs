//! Everything about one task: the web's `TaskDetails.tsx`. Each field is saved when it is left,
//! and what others change meanwhile shows here too.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, ExternalPaths, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState, Paste, Textarea, TextareaState};
use slack_core::apps::tasks::{MAX_NOTES, MAX_TITLE, Task, TaskChange, strip_references};

use super::files::{self, Files, Owner};
use super::form::{self, ProjectField};
use super::work::Work;
use crate::apps::AppEvent;
use crate::assets::{Icon, icon};
use crate::theme::{self, color};
use crate::ui::Cover;
use crate::ui::kit::{self, Picked, Select};

const NOTES: &str = "notes";

pub struct TaskDetails {
    work: Entity<Work>,
    task_id: String,
    board_id: String,
    title: Entity<InputState>,
    project: Entity<ProjectField>,
    assignee: Entity<Select>,
    notes: Entity<TextareaState>,
    /// Being written in: what others change of them waits.
    in_title: bool,
    in_notes: bool,
    files: Entity<Files>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AppEvent> for TaskDetails {}

impl TaskDetails {
    pub fn new(
        work: Entity<Work>,
        task: &Task,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (task_id, board_id) = (task.task_id.clone(), task.board_id.clone());
        let host = work.read(cx).host.clone();
        let title = kit::input("", &task.title, window, cx);
        let notes = kit::area(
            "Context, links, decisions… (paste screenshots too)",
            &strip_references(&task.notes),
            (9, 18),
            window,
            cx,
        );
        let project = {
            let (work, board_id) = (work.clone(), board_id.clone());
            cx.new(|cx| ProjectField::new(work, board_id, &task.project, window, cx))
        };
        let options = form::assignees(work.read(cx), &board_id, cx);
        let current = task.assignee_id.clone().unwrap_or_default();
        let assignee = cx.new(|_| Select::new(options, current));
        let owner = Owner::Task {
            id: task_id.clone(),
            work: work.downgrade(),
        };
        let files = cx.new(|cx| Files::new(host, board_id.clone(), owner, cx));
        title.update(cx, |input, cx| input.focus(window, cx));
        let _subscriptions = vec![
            cx.observe_in(&work, window, |this, _, window, cx| {
                this.refresh(window, cx)
            }),
            cx.subscribe_in(
                &title,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::Focus => this.in_title = true,
                    InputEvent::Change => form::keep_to(input, MAX_TITLE, window, cx),
                    InputEvent::Blur => {
                        this.in_title = false;
                        this.save(cx);
                        this.refresh(window, cx);
                    }
                    InputEvent::PressEnter { .. } => this.save(cx),
                },
            ),
            cx.subscribe_in(
                &notes,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::Focus => this.in_notes = true,
                    InputEvent::Change => {
                        form::keep_clean(input, window, cx);
                        form::keep_to(input, MAX_NOTES, window, cx);
                    }
                    InputEvent::Blur => {
                        this.in_notes = false;
                        this.save(cx);
                        this.refresh(window, cx);
                    }
                    InputEvent::PressEnter { .. } => {}
                },
            ),
            cx.subscribe_in(&project, window, |this, _, _, window, cx| {
                this.save(cx);
                this.refresh(window, cx);
            }),
            cx.subscribe(&assignee, |this, _, picked: &Picked, cx| {
                let who = Some(picked.0.clone()).filter(|who| !who.is_empty());
                this.change(
                    TaskChange {
                        assignee_id: Some(who),
                        ..TaskChange::default()
                    },
                    cx,
                );
            }),
            // What was pasted in the notes says there how it goes.
            cx.observe(&files, |_, _, cx| cx.notify()),
            cx.subscribe(&files, |_, _, event: &AppEvent, cx| cx.emit(event.clone())),
        ];
        Self {
            work,
            task_id,
            board_id,
            title,
            project,
            assignee,
            notes,
            in_title: true,
            in_notes: false,
            files,
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    fn task(&self, cx: &App) -> Option<Task> {
        self.work.read(cx).boards.task(&self.task_id).cloned()
    }

    /// The task as it is now, in every field but the one being written in.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.task(cx) else {
            // Deleted, here or by someone else.
            return cx.emit(AppEvent::Close);
        };
        if !self.in_title && self.title.read(cx).value() != task.title {
            self.title
                .update(cx, |input, cx| input.set_value(task.title, window, cx));
        }
        let notes = strip_references(&task.notes);
        if !self.in_notes && self.notes.read(cx).value() != notes {
            self.notes
                .update(cx, |input, cx| input.set_value(notes, window, cx));
        }
        if !self.project.read(cx).is_focused() {
            self.project
                .update(cx, |field, cx| field.set(&task.project, window, cx));
        }
        let options = form::assignees(self.work.read(cx), &self.board_id, cx);
        self.assignee.update(cx, |select, cx| {
            select.set_options(options, cx);
            select.set(task.assignee_id.unwrap_or_default(), cx);
        });
        cx.notify();
    }

    fn change(&self, change: TaskChange, cx: &mut Context<Self>) {
        self.work
            .update(cx, |work, cx| work.change_task(&self.task_id, change, cx));
    }

    /// Whatever was written and isn't saved yet.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task(cx) else { return };
        let title = self.title.read(cx).value().trim().to_owned();
        let notes = self.notes.read(cx).value().trim().to_owned();
        let project = self.project.read(cx).value(cx);
        let change = TaskChange {
            // A task has a title: an empty one goes back to what it was.
            title: (!title.is_empty() && title != task.title).then_some(title),
            notes: (notes != strip_references(&task.notes)).then_some(notes),
            project: (project != task.project).then_some(project),
            ..TaskChange::default()
        };
        if change != TaskChange::default() {
            self.change(change, cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
        cx.emit(AppEvent::Close);
    }
}

impl Render for TaskDetails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Gone: the pop-up is about to close.
        let task = self.task(cx).unwrap_or_default();
        let author = self.work.read(cx).host.name_of(&task.created_by, cx);
        let view = cx.weak_entity();
        let statuses = form::statuses(task.status, move |status, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.change(
                    TaskChange {
                        status: Some(status),
                        ..TaskChange::default()
                    },
                    cx,
                );
            });
        });
        let title = kit::boxed()
            .text_size(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(Input::new(&self.title));
        let notes = div()
            .capture_action(cx.listener(|this, _: &Paste, _, cx| {
                if this.files.update(cx, |files, cx| files.paste(NOTES, cx)) {
                    cx.stop_propagation();
                }
            }))
            .child(kit::boxed().child(Textarea::new(&self.notes)));
        let pasting = self.files.read(cx).pasting(NOTES);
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
            .child(statuses)
            .child(form::project_and_assignee(&self.project, &self.assignee))
            .child(kit::field("Notes", notes).children(pasting))
            .child(self.files.clone())
            .child(kit::small(format!(
                "Added by {author}. Changes save as you go and show up for everyone on the board."
            )));
        let delete = div()
            .id("delete-task")
            .mr_auto()
            .px_3()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_md()
            .cursor_pointer()
            .text_color(color(theme::DANGER))
            .hover(|s| s.bg(color(theme::HOVER)))
            .child(icon(Icon::Trash, 15.).text_color(color(theme::DANGER)))
            .child("Delete task")
            .on_click(cx.listener(|this, _, _, cx| {
                // It closes by itself: the task isn't there any more.
                let id = this.task_id.clone();
                this.work.update(cx, |work, cx| work.delete_task(&id, cx));
            }));
        let done = kit::primary("done", "Done").on_click(cx.listener(|this, _, _, cx| {
            this.close(cx);
        }));
        let view = cx.weak_entity();
        kit::dialog(
            "Task details",
            672.,
            &self.scroll,
            body,
            vec![delete.into_any_element(), done.into_any_element()],
            move |_, cx| {
                // A click on a picture shown over this one isn't a click outside.
                if !Cover::any(cx) {
                    let _ = view.update(cx, |this, cx| this.close(cx));
                }
            },
        )
    }
}
