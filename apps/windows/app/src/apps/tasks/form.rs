//! What the pop-ups of a task share: its column, its project and who does it. The web's
//! `TaskForm.tsx`.

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, deferred, div, px,
};
use gpui_base::input::{Input, InputBaseState, InputEvent, InputModeKind, InputState};
use slack_core::api::normalize_for_search;
use slack_core::apps::tasks::{MAX_PROJECT, Status, has_references, strip_references};

use super::work::Work;
use crate::theme::{self, Token, color, tint};
use crate::ui::kit::{self, Select};

const MAX_SUGGESTIONS: usize = 8;

/// The dot of a column.
pub fn tone_of(status: Status) -> Token {
    match status {
        Status::Todo => theme::SKY,
        Status::InProgress => theme::WARNING,
        Status::Done => theme::ONLINE,
    }
}

/// Cuts what is written over `max`, counted as the server does. It is heard after each change.
pub fn keep_to<M: InputModeKind>(
    input: &Entity<InputBaseState<M>>,
    max: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let text = input.read(cx).value();
    if text.encode_utf16().count() <= max {
        return;
    }
    let mut units = 0;
    let kept: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect();
    let end = kept.len();
    input.update(cx, |input, cx| {
        input.set_value(kept, window, cx);
        input.set_selected_range(end..end, cx);
    });
}

/// The pictures an old task has in its text stay out of it, also when they are pasted.
pub fn keep_clean<M: InputModeKind>(
    input: &Entity<InputBaseState<M>>,
    window: &mut Window,
    cx: &mut App,
) {
    let (text, caret) = {
        let input = input.read(cx);
        (input.value(), input.cursor())
    };
    if !has_references(&text) {
        return;
    }
    let clean = strip_references(&text);
    // The cursor stays before the same words.
    let after = text
        .get(caret..)
        .map_or(0, |rest| strip_references(rest).len());
    let caret = clean.len().saturating_sub(after);
    input.update(cx, |input, cx| {
        input.set_value(clean, window, cx);
        input.set_selected_range(caret..caret, cx);
    });
}

/// The columns, to choose one.
pub fn statuses(
    current: Status,
    pick: impl Fn(Status, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let pills = Status::ALL.map(|status| {
        let pick = pick.clone();
        let pill = div()
            .id(status.label())
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .child(status.label())
            .on_click(move |_, window, cx| pick(status, window, cx));
        match status == current {
            true => pill
                .border_color(color(theme::PRIMARY))
                .bg(tint(theme::PRIMARY, 0.15))
                .font_weight(FontWeight::SEMIBOLD),
            false => pill
                .border_color(color(theme::BORDER))
                .text_color(color(theme::MUTED))
                .hover(|s| s.bg(color(theme::HOVER))),
        }
    });
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .children(pills)
        .into_any_element()
}

/// Everyone on the board, and nobody.
pub fn assignees(work: &Work, board_id: &str, cx: &App) -> Vec<(String, SharedString)> {
    let me = work.host.me(cx);
    let members = work.boards.board(board_id).map(|board| &board.members);
    let people = members.into_iter().flatten().map(|id| {
        let you = if id == me { " (you)" } else { "" };
        let name = format!("{}{you}", work.host.name_of(id, cx));
        (id.clone(), SharedString::from(name))
    });
    std::iter::once((String::new(), SharedString::from("Unassigned")))
        .chain(people)
        .collect()
}

/// The project and who does it, side by side.
pub fn project_and_assignee(
    project: &Entity<ProjectField>,
    assignee: &Entity<Select>,
) -> AnyElement {
    let half = |label: &'static str, input: AnyElement| {
        div().flex_1().min_w_0().child(kit::field(label, input))
    };
    div()
        .flex()
        .gap_4()
        .child(half("Project", project.clone().into_any_element()))
        .child(half("Assignee", assignee.clone().into_any_element()))
        .into_any_element()
}

// --- The project -------------------------------------------------------------------------

pub enum ProjectEvent {
    /// The field was left, or one was chosen.
    Settled,
    /// Enter in it.
    Entered,
}

/// The project of a task: any text, with the ones its board already has to choose from.
pub struct ProjectField {
    work: Entity<Work>,
    board_id: String,
    input: Entity<InputState>,
    focused: bool,
    /// The suggestions are on screen.
    open: bool,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<ProjectEvent> for ProjectField {}

impl ProjectField {
    pub fn new(
        work: Entity<Work>,
        board_id: String,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = kit::input("e.g. Website", value, window, cx);
        let _typing = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            match event {
                InputEvent::Focus => {
                    this.focused = true;
                    this.open = true;
                }
                InputEvent::Change => {
                    keep_to(input, MAX_PROJECT, window, cx);
                    this.open = true;
                }
                InputEvent::Blur => {
                    this.focused = false;
                    this.open = false;
                    cx.emit(ProjectEvent::Settled);
                }
                InputEvent::PressEnter { .. } => {
                    this.open = false;
                    cx.emit(ProjectEvent::Entered);
                }
            }
            cx.notify();
        });
        Self {
            work,
            board_id,
            input,
            focused: false,
            open: false,
            scroll: ScrollHandle::new(),
            _typing,
        }
    }

    pub fn value(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    /// Being written in: what others change waits.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn set(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.read(cx).value() != value {
            let value = value.to_owned();
            self.input
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn suggestions(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.open {
            return None;
        }
        let written = normalize_for_search(self.input.read(cx).value().trim());
        let mut projects = self.work.read(cx).boards.projects(&self.board_id);
        projects.retain(|project| {
            let project = normalize_for_search(project);
            project != written && project.contains(&written)
        });
        projects.truncate(MAX_SUGGESTIONS);
        if projects.is_empty() {
            return None;
        }
        let rows = projects.into_iter().enumerate().map(|(ix, project)| {
            let chosen = project.clone();
            div()
                .id(("project", ix))
                .px_2()
                .h(px(30.))
                .flex()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(div().truncate().child(project))
                // Before the field is left, which closes the list.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.set(&chosen, window, cx);
                        this.open = false;
                        cx.emit(ProjectEvent::Settled);
                        cx.notify();
                    }),
                )
        });
        Some(
            deferred(
                div()
                    .id("projects")
                    .absolute()
                    .top_full()
                    .left_0()
                    .right_0()
                    .mt_1()
                    .p_1()
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .occlude()
                    .rounded_lg()
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::RAISED))
                    .shadow_lg()
                    .children(rows),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }
}

impl Render for ProjectField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .child(kit::boxed().child(Input::new(&self.input)))
            .children(self.suggestions(cx))
    }
}
