//! One board: its bar (name, people, sharing) and its three columns, with cards that are
//! dragged from one to another. The web's `BoardView`. On its own page, or `compact` beside
//! the conversation of its project.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyView, AppContext as _, ClickEvent, Context, Div, Entity, EventEmitter,
    FontWeight, InteractiveElement as _, IntoElement, ListAlignment, ListState, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list, px,
};
use gpui_base::Scrollbar;
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::apps::tasks::{
    AiPhase, Board, MAX_BOARD_NAME, Status, Task, TaskAi, pictures_of, summary_of, tone_of,
};

use super::details::TaskDetails;
use super::files::thumbnail;
use super::form::{self, keep_to};
use super::new_task::NewTask;
use super::sheets::{DeleteBoard, ShareBoard};
use super::work::Work;
use crate::apps::AppEvent;
use crate::assets::{Icon, icon};
use crate::chat::now_ms;
use crate::theme::{self, Token, color, tint};
use crate::ui::{avatar, icon_button, kit, open_link, tip};

/// The narrowest a column gets: beside a conversation they are always so.
const COLUMN: f32 = 256.;
const GAP: f32 = 12.;
/// How much of a column is laid out beyond what is seen.
const OVERDRAW: f32 = 300.;
/// Pictures on a card; the rest are only counted.
const MAX_PICTURES: usize = 3;
/// What is behind the tag of a project.
const TAGS: [(Token, f32); 5] = [
    (theme::SKY, 0.3),
    (theme::PRIMARY, 0.3),
    (theme::WARNING, 0.4),
    (theme::DANGER, 0.25),
    (theme::ONLINE, 0.35),
];

/// A card on its way to another column.
struct Dragged {
    task_id: String,
    title: SharedString,
}

/// What follows the pointer.
struct Carried(SharedString);

impl Render for Carried {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        kit::card()
            .w(px(COLUMN - 24.))
            .p_3()
            .shadow_lg()
            .opacity(0.9)
            .font_family(crate::ui::FONT)
            .text_size(px(14.))
            .text_color(color(theme::TEXT))
            .child(div().line_clamp(3).child(self.0.clone()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    /// "Add task", always the first of To Do.
    Add,
    Task(String),
    /// There is nothing in this column.
    Empty,
    /// Over the archived ones, when they are shown.
    Archived,
}

struct Column {
    status: Status,
    rows: Vec<Row>,
    /// Without the archived ones.
    count: usize,
    list: ListState,
}

impl Column {
    fn new(status: Status) -> Self {
        Self {
            status,
            rows: Vec::new(),
            count: 0,
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
        }
    }

    /// Changes only the stretch that is different: the scroll stays where it was.
    fn put(&mut self, rows: Vec<Row>) {
        let same = |(a, b): &(&Row, &Row)| a == b;
        let head = self.rows.iter().zip(&rows).take_while(same).count();
        let old = self.rows[head..].iter().rev();
        let tail = old.zip(rows[head..].iter().rev()).take_while(same).count();
        let (old, new) = (self.rows.len() - tail, rows.len() - tail);
        if head != old || head != new {
            self.list.splice(head..old, new - head);
        }
        self.rows = rows;
    }
}

enum Menu {
    Board,
    /// Where to move this one.
    Task(String),
}

enum Sheet {
    Task(Entity<TaskDetails>, #[allow(dead_code)] Subscription),
    Other(AnyView, #[allow(dead_code)] Subscription),
    /// Handing this task to the AI: it asks first.
    Ai(String),
}

pub struct BoardView {
    work: Entity<Work>,
    board_id: String,
    compact: bool,
    columns: [Column; 3],
    archived: usize,
    show_archived: bool,
    /// The board's name, being changed.
    renaming: Option<(Entity<InputState>, Subscription)>,
    menu: Option<(Point<Pixels>, Menu)>,
    /// When a click outside closed the menu: if it was on its own button, it stays closed.
    menu_closed: Option<Instant>,
    sheet: Option<Sheet>,
    across: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AppEvent> for BoardView {}

impl BoardView {
    pub fn new(
        work: Entity<Work>,
        board_id: String,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let images = work.read(cx).host.images.clone();
        let _subscriptions = [
            cx.observe(&work, |this, _, cx| this.sync(cx)),
            cx.observe(&images, |_, _, cx| cx.notify()),
        ];
        work.update(cx, |work, cx| work.load_tasks(&board_id, cx));
        let mut this = Self {
            work,
            board_id,
            compact,
            columns: Status::ALL.map(Column::new),
            archived: 0,
            show_archived: false,
            renaming: None,
            menu: None,
            menu_closed: None,
            sheet: None,
            across: ScrollHandle::new(),
            _subscriptions,
        };
        this.sync(cx);
        this
    }

    pub fn board_id(&self) -> &str {
        &self.board_id
    }

    /// Escape. False: there was nothing to close.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        if self.menu.take().is_some() || self.renaming.take().is_some() {
            cx.notify();
            return true;
        }
        match &self.sheet {
            None => return false,
            // It saves what was being written, and says when it is done.
            Some(Sheet::Task(view, _)) => view.clone().update(cx, |view, cx| view.close(cx)),
            Some(_) => self.close_sheet(cx),
        }
        true
    }

    /// Brings the columns up to date with the board's tasks.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let boards = &self.work.read(cx).boards;
        let tasks = boards.columns(&self.board_id, now_ms());
        let archived = &tasks.archived;
        let ids = |tasks: &[&Task]| -> Vec<Row> {
            let ids = tasks.iter().map(|task| Row::Task(task.task_id.clone()));
            ids.collect()
        };
        for column in &mut self.columns {
            let own = match column.status {
                Status::Todo => &tasks.todo,
                Status::InProgress => &tasks.in_progress,
                Status::Done => &tasks.done,
            };
            column.count = own.len();
            let mut rows = ids(own);
            match column.status {
                Status::Todo => rows.insert(0, Row::Add),
                _ if own.is_empty() => rows.push(Row::Empty),
                _ => {}
            }
            if column.status == Status::Done && self.show_archived && !archived.is_empty() {
                rows.push(Row::Archived);
                rows.extend(ids(archived));
            }
            column.put(rows);
        }
        self.archived = tasks.archived.len();
        cx.notify();
    }

    // --- What opens over it --------------------------------------------------------------

    fn close_sheet(&mut self, cx: &mut Context<Self>) {
        self.sheet = None;
        cx.notify();
    }

    fn on_sheet(&mut self, event: &AppEvent, cx: &mut Context<Self>) {
        match event {
            AppEvent::Close => self.close_sheet(cx),
            event => cx.emit(event.clone()),
        }
    }

    fn put_over<V: Render + EventEmitter<AppEvent>>(
        &mut self,
        view: Entity<V>,
        cx: &mut Context<Self>,
    ) {
        let events = cx.subscribe(&view, |this, _, event: &AppEvent, cx| {
            this.on_sheet(event, cx)
        });
        self.sheet = Some(Sheet::Other(view.into(), events));
        cx.notify();
    }

    fn open_task(&mut self, task_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let work = self.work.clone();
        let Some(task) = work.read(cx).boards.task(task_id).cloned() else {
            return;
        };
        let view = cx.new(|cx| TaskDetails::new(work, &task, window, cx));
        let events = cx.subscribe(&view, |this, _, event: &AppEvent, cx| {
            this.on_sheet(event, cx)
        });
        self.sheet = Some(Sheet::Task(view, events));
        cx.notify();
    }

    fn add_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (work, board_id) = (self.work.clone(), self.board_id.clone());
        let view = cx.new(|cx| NewTask::new(work, board_id, window, cx));
        self.put_over(view, cx);
    }

    fn share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (work, board_id) = (self.work.clone(), self.board_id.clone());
        let view = cx.new(|cx| ShareBoard::new(work, board_id, window, cx));
        self.put_over(view, cx);
    }

    fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let work = self.work.clone();
        let Some(board) = work.read(cx).boards.board(&self.board_id).cloned() else {
            return;
        };
        let view = cx.new(|cx| DeleteBoard::new(work, board, window, cx));
        self.put_over(view, cx);
    }

    fn open_menu(&mut self, menu: Menu, event: &ClickEvent, cx: &mut Context<Self>) {
        let closed = self.menu_closed.take();
        if closed.is_none_or(|at| at.elapsed() > Duration::from_millis(300)) {
            self.menu = Some((event.position(), menu));
        }
        cx.notify();
    }

    // --- Its name ------------------------------------------------------------------------

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let boards = &self.work.read(cx).boards;
        let Some(name) = boards.board(&self.board_id).map(|it| it.name.clone()) else {
            return;
        };
        let input = kit::input("", &name, window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(
            &input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => keep_to(input, MAX_BOARD_NAME, window, cx),
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.renamed(cx),
                InputEvent::Focus => {}
            },
        );
        self.renaming = Some((input, events));
        cx.notify();
    }

    fn renamed(&mut self, cx: &mut Context<Self>) {
        let Some((input, _)) = self.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        if !name.is_empty() {
            self.work
                .update(cx, |work, cx| work.rename_board(&self.board_id, &name, cx));
        }
        cx.notify();
    }

    fn title(&self, board: &Board, owner: bool, cx: &Context<Self>) -> AnyElement {
        if let Some((input, _)) = &self.renaming {
            return kit::boxed()
                .w(px(256.))
                .py(px(4.))
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                // Another board, another conversation: whatever is clicked, it is left.
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.renamed(cx)))
                .child(Input::new(input))
                .into_any_element();
        }
        let name = kit::strong(board.name.clone())
            .min_w_0()
            .max_w_full()
            .truncate()
            .text_size(px(17.));
        match owner {
            false => name.into_any_element(),
            true => name
                .id("board-name")
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .tooltip(tip("Click to rename".into()))
                .on_click(cx.listener(|this, _, window, cx| this.rename(window, cx)))
                .into_any_element(),
        }
    }

    // --- Drawing -------------------------------------------------------------------------

    fn bar(&self, board: &Board, cx: &Context<Self>) -> Div {
        let host = &self.work.read(cx).host;
        let me = host.me(cx);
        let owner = board.owner_id == me;
        let role = host.chat.read(cx).store.me().role;
        let settings = owner || board.can_be_deleted_by(me, role);
        let people = board.members.iter().enumerate().map(|(ix, id)| {
            let name = host.name_of(id, cx);
            div()
                .id(("member", ix))
                .flex_none()
                .rounded(px(10.))
                .border_2()
                .border_color(color(theme::BACKGROUND))
                // Each a little over the one before.
                .ml(px(if ix == 0 { 0. } else { -6. }))
                .child(avatar(&name, id == me, 26.))
                .tooltip(tip(name.into()))
        });
        let count = board.members.len();
        let s = if count == 1 { "" } else { "s" };
        let about = match owner {
            true => format!("{count} member{s}"),
            false => {
                let owner = host.name_of(&board.owner_id, cx);
                format!("{count} member{s} · shared by {owner}")
            }
        };
        div()
            .flex_none()
            .px_4()
            .py_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_2()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(self.title(board, owner, cx))
            .children((settings && self.renaming.is_none()).then(|| {
                icon_button("board-settings", Icon::Settings, 16.)
                    .tooltip(tip("Board settings".into()))
                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                        this.open_menu(Menu::Board, event, cx)
                    }))
            }))
            .child(div().flex().items_center().children(people))
            .child(kit::small(about))
            .children(owner.then(|| {
                kit::quiet("share", "Share board")
                    .ml_auto()
                    .on_click(cx.listener(|this, _, window, cx| this.share(window, cx)))
            }))
    }

    fn column(&self, ix: usize, cx: &Context<Self>) -> Stateful<Div> {
        let column = &self.columns[ix];
        let status = column.status;
        let toggle = (status == Status::Done && self.archived > 0).then(|| {
            let label = match self.show_archived {
                true => "Hide archived".to_owned(),
                false => format!("Show archived ({})", self.archived),
            };
            kit::small(label)
                .id("show-archived")
                .ml_auto()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .tooltip(tip("Tasks done for over a week are archived".into()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_archived = !this.show_archived;
                    this.sync(cx);
                }))
        });
        let rows = list(
            column.list.clone(),
            cx.processor(move |this: &mut Self, row: usize, window, cx| {
                this.row(ix, row, window, cx)
            }),
        );
        let frame = div()
            .id(("column", ix))
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(16.))
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::SIDEBAR))
            .drag_over::<Dragged>(|s, _, _, _| {
                s.border_color(color(theme::PRIMARY))
                    .bg(tint(theme::PRIMARY, 0.1))
            })
            .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                this.work
                    .update(cx, |work, cx| work.move_task(&dragged.task_id, status, cx));
            }));
        let frame = match self.compact {
            true => frame.w(px(COLUMN)).flex_none(),
            false => frame.flex_1().min_w(px(COLUMN)),
        };
        frame
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .pt_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot(form::tone_of(status), 10.))
                    .child(kit::strong(status.label()))
                    .child(
                        kit::small(column.count.to_string())
                            .px_2()
                            .rounded_full()
                            .bg(color(theme::BACKGROUND)),
                    )
                    .children(toggle),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .pl_3()
                    .child(rows.size_full())
                    .child(Scrollbar::vertical(&column.list)),
            )
    }

    fn row(
        &mut self,
        column: usize,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = &self.columns[column].rows;
        let old = rows[..ix.min(rows.len())].contains(&Row::Archived);
        let content = match rows.get(ix) {
            None => div().into_any_element(),
            Some(Row::Add) => self.add_button(cx),
            Some(Row::Empty) => div()
                .px_3()
                .py_6()
                .rounded_lg()
                .border_1()
                .border_dashed()
                .border_color(color(theme::BORDER))
                .child(kit::small("Drop tasks here").text_center())
                .into_any_element(),
            Some(Row::Archived) => div()
                .mt_2()
                .pt_3()
                .border_t_1()
                .border_color(color(theme::BORDER))
                .child(kit::small("ARCHIVED").font_weight(FontWeight::MEDIUM))
                .into_any_element(),
            Some(Row::Task(id)) => match self.work.read(cx).boards.task(id).cloned() {
                Some(task) => self
                    .card(&task, window, cx)
                    .opacity(match (task.is_pending(), old) {
                        (true, _) => 0.6,
                        (_, true) => 0.7,
                        _ => 1.,
                    })
                    .into_any_element(),
                None => div().into_any_element(),
            },
        };
        // Clear of the scrollbar.
        div()
            .w_full()
            .pr_3()
            .pb_2()
            .child(content)
            .into_any_element()
    }

    fn add_button(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .id("add-task")
            .w_full()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_dashed()
            .border_color(color(theme::BORDER))
            .cursor_pointer()
            .text_color(color(theme::MUTED))
            .hover(|s| {
                s.bg(color(theme::HOVER))
                    .border_color(color(theme::PRIMARY))
                    .text_color(color(theme::TEXT))
            })
            .child(icon(Icon::Plus, 15.))
            .child("Add task")
            .on_click(cx.listener(|this, _, window, cx| this.add_task(window, cx)))
            .into_any_element()
    }

    fn card(&self, task: &Task, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let pending = task.is_pending();
        let project = (!task.project.is_empty()).then(|| {
            let (tone, alpha) = TAGS[tone_of(&task.project, TAGS.len())];
            div().flex().pb(px(6.)).child(
                div()
                    .min_w_0()
                    .px(px(6.))
                    .py(px(2.))
                    .truncate()
                    .rounded_md()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .bg(tint(tone, alpha))
                    .child(task.project.clone()),
            )
        });
        let title = div()
            .id("open")
            .font_weight(FontWeight::MEDIUM)
            .child(task.title.clone());
        let title = match pending {
            true => title,
            false => {
                let id = task.task_id.clone();
                title
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // It was dragged and dropped where it was.
                        if !cx.has_active_drag() {
                            this.open_task(&id, window, cx);
                        }
                    }))
            }
        };
        let summary = summary_of(&task.description);
        let summary = (!summary.is_empty()).then(|| kit::small(summary).mt_1().line_clamp(3));
        let pictures = self.pictures(task, window, cx);
        let card = kit::card()
            .id(SharedString::from(format!("card-{}", task.task_id)))
            .w_full()
            .p_3()
            .bg(color(theme::BACKGROUND))
            .children(project)
            .child(title)
            .children(summary)
            .children(pictures)
            .children(task.ai.as_ref().map(ai_status))
            .child(self.foot(task, cx));
        if pending {
            return card;
        }
        let dragged = Dragged {
            task_id: task.task_id.clone(),
            title: task.title.clone().into(),
        };
        card.cursor_grab()
            .hover(|s| s.border_color(color(theme::MUTED)))
            .on_drag(dragged, |dragged, _, _, cx| {
                let title = dragged.title.clone();
                cx.new(|_| Carried(title))
            })
    }

    fn pictures(
        &self,
        task: &Task,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pictures = pictures_of(task);
        let more = pictures.len().saturating_sub(MAX_PICTURES);
        if pictures.is_empty() {
            return None;
        }
        let images = self.work.read(cx).host.images.clone();
        let mut shown = Vec::with_capacity(MAX_PICTURES);
        for (ix, file) in pictures.into_iter().take(MAX_PICTURES).enumerate() {
            let target = file.clone();
            let picture = thumbnail(("picture", ix), file, &images, window, cx);
            shown.push(picture.on_click(cx.listener(move |_, _, _, cx| {
                if !cx.has_active_drag() {
                    cx.emit(AppEvent::View(target.clone()));
                }
            })));
        }
        Some(
            div()
                .mt(px(6.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .children(shown)
                .children((more > 0).then(|| kit::small(format!("+{more}"))))
                .into_any_element(),
        )
    }

    /// The last line of a card: its files, who does it, and what can be done with it.
    fn foot(&self, task: &Task, cx: &Context<Self>) -> Div {
        let host = &self.work.read(cx).host;
        let pending = task.is_pending();
        let count = task.attachments.len();
        let files = (count > 0).then(|| {
            let s = if count == 1 { "" } else { "s" };
            div()
                .id("files")
                .flex()
                .items_center()
                .gap(px(2.))
                .child(icon(Icon::Paperclip, 13.))
                .child(kit::small(count.to_string()))
                .tooltip(tip(format!("{count} attachment{s}").into()))
        });
        let idle = !task.ai.as_ref().is_some_and(TaskAi::is_busy);
        let takes = host.is_admin(cx) && !pending && idle && task.status != Status::Done;
        let ai = takes.then(|| {
            let id = task.task_id.clone();
            let label = match task.ai {
                Some(_) => "Reintentar con IA",
                None => "Hacer con IA",
            };
            div()
                .id("ai")
                .h(px(22.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(tint(theme::ACCENT, 0.4))
                .cursor_pointer()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::ACCENT))
                .hover(|s| s.bg(tint(theme::PRIMARY, 0.1)))
                .child(icon(Icon::Sparkles, 12.).text_color(color(theme::ACCENT)))
                .child(label)
                .tooltip(tip(
                    "Claude escribe el cambio, lo prueba y lo despliega".into()
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sheet = Some(Sheet::Ai(id.clone()));
                    cx.notify();
                }))
        });
        let who = task.assignee_id.as_ref().map(|id| {
            let name = host.name_of(id, cx);
            div()
                .id("assignee")
                .child(avatar(&name, id == host.me(cx), 20.))
                .tooltip(tip(format!("Assigned to {name}").into()))
        });
        let small = |id: &'static str, glyph: Icon, says: &'static str| {
            icon_button(id, glyph, 14.)
                .size(px(24.))
                .tooltip(tip(says.into()))
        };
        let actions = (!pending).then(|| {
            let (moved, deleted) = (task.task_id.clone(), task.task_id.clone());
            [
                small("move", Icon::ChevronDown, "Move to…").on_click(cx.listener(
                    move |this, event: &ClickEvent, _, cx| {
                        this.open_menu(Menu::Task(moved.clone()), event, cx)
                    },
                )),
                small("delete", Icon::Trash, "Delete").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.work
                            .update(cx, |work, cx| work.delete_task(&deleted, cx));
                    },
                )),
            ]
        });
        div()
            .mt_2()
            .flex()
            .items_center()
            .gap_1()
            .children(files)
            .children(ai)
            .child(div().flex_1())
            .children(who)
            .children(actions.into_iter().flatten())
    }

    fn menu(&self, board: &Board, cx: &Context<Self>) -> Option<AnyElement> {
        let (at, menu) = self.menu.as_ref()?;
        let content = match menu {
            Menu::Board => {
                let host = &self.work.read(cx).host;
                let (me, role) = (host.me(cx), host.chat.read(cx).store.me().role);
                let renames = board.owner_id == me;
                let deletes = board.can_be_deleted_by(me, role);
                div()
                    .children(renames.then(|| {
                        kit::entry("rename-board", Icon::Pencil, "Rename board").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.menu = None;
                                this.rename(window, cx);
                            }),
                        )
                    }))
                    .children(deletes.then(|| {
                        kit::entry("delete-board", Icon::Trash, "Delete board")
                            .text_color(color(theme::DANGER))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.menu = None;
                                this.ask_to_delete(window, cx);
                            }))
                    }))
            }
            Menu::Task(id) => {
                let now = self.work.read(cx).boards.task(id)?.status;
                let others = Status::ALL.into_iter().filter(|status| *status != now);
                div().children(others.enumerate().map(|(ix, status)| {
                    let id = id.clone();
                    div()
                        .id(("to", ix))
                        .h(px(32.))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(color(theme::HOVER)))
                        .child(dot(form::tone_of(status), 8.))
                        .child(status.label())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.work
                                .update(cx, |work, cx| work.move_task(&id, status, cx));
                            cx.notify();
                        }))
                }))
            }
        };
        let out = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.menu = None;
            this.menu_closed = Some(Instant::now());
            cx.notify();
        });
        Some(kit::menu(*at, content, out))
    }

    fn sheet(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let task_id = match self.sheet.as_ref()? {
            Sheet::Task(view, _) => return Some(kit::over(view.clone(), window)),
            Sheet::Other(view, _) => return Some(kit::over(view.clone(), window)),
            Sheet::Ai(task_id) => task_id.clone(),
        };
        let title = self.work.read(cx).boards.task(&task_id)?.title.clone();
        let view = cx.weak_entity();
        let asks = kit::confirm(
            format!("¿Pasar \"{title}\" a la IA?"),
            "Claude escribirá el cambio en el código de la app y, si pasa los tests, se \
             desplegará a producción sin revisión.",
            "Pasar a la IA",
            cx.listener(move |this, _, _, cx| {
                this.work.update(cx, |work, cx| work.start_ai(&task_id, cx));
                this.close_sheet(cx);
            }),
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.close_sheet(cx));
            },
        );
        Some(kit::over(asks, window))
    }
}

fn dot(tone: Token, side: f32) -> Div {
    div()
        .flex_none()
        .size(px(side))
        .rounded_full()
        .bg(color(tone))
}

/// Where the AI is with a task, and what it says when it ends.
fn ai_status(ai: &TaskAi) -> Div {
    let (label, tone) = match ai.phase {
        AiPhase::Queued => ("En cola para la IA…", theme::PRIMARY),
        AiPhase::Running => ("Claude está trabajando…", theme::PRIMARY),
        AiPhase::Deploying => ("Desplegando a producción…", theme::PRIMARY),
        AiPhase::Done => ("Hecho por la IA y desplegado", theme::ONLINE),
        AiPhase::Failed => ("La IA no pudo completarla", theme::DANGER),
    };
    let summary = ai.summary.clone().filter(|_| !ai.is_busy());
    div()
        .mt_2()
        .px_2()
        .py(px(6.))
        .rounded_lg()
        .border_1()
        .border_color(tint(tone, 0.4))
        .bg(tint(tone, 0.1))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(icon(Icon::Sparkles, 13.).text_color(color(theme::ACCENT)))
                .child(label),
        )
        .children(summary.map(|summary| kit::small(summary).mt_1().line_clamp(6)))
        .children(ai.run_url.clone().map(|url| {
            kit::link("run", "Ver la ejecución en GitHub")
                .mt_1()
                .text_size(px(12.))
                .on_click(move |_, _, cx| open_link(&url, cx))
        }))
}

impl Render for BoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.work.read(cx).boards.board(&self.board_id).cloned();
        // Deleted: whoever shows this is about to show something else.
        let Some(board) = board else {
            return div().size_full();
        };
        let strip = div()
            .id("columns")
            .size_full()
            .p_4()
            .overflow_x_scroll()
            .track_scroll(&self.across)
            .child(
                div()
                    .h_full()
                    .w_full()
                    // With less room than this, they go across.
                    .min_w(px(COLUMN * 3. + GAP * 2.))
                    .flex()
                    .gap(px(GAP))
                    .children((0..self.columns.len()).map(|ix| self.column(ix, cx))),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.bar(&board, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(strip)
                    .child(Scrollbar::horizontal(&self.across)),
            )
            .children(self.menu(&board, cx))
            .children(self.sheet(window, cx))
    }
}
