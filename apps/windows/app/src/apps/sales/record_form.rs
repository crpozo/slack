//! One form for every kind of record, out of the table of its fields.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input as Line, InputEvent, InputState, Textarea, TextareaState};
use serde_json::{Map, Value};
use slack_core::apps::insights::plain;
use slack_core::apps::sales::book::Book;
use slack_core::apps::sales::form::{Field, Input, fields, first_choice, new_id, title, wrong};
use slack_core::apps::sales::text::{iso_moment, moment, number};
use slack_core::apps::sales::{Kind, Record};
use slack_core::dates::{self, now_ms};

use super::work::{Work, change};
use super::{Said, parts};
use crate::apps::calendar::{self, TimeField, TimePicked};
use crate::theme::{self, color};
use crate::ui::kit::{self, DateField, DatePicked, Picked, Select};
use crate::ui::when;

const MINUTE: i64 = 60_000;

/// What is written: a record there is, or a new one that hangs from these.
pub struct Target {
    pub kind: Kind,
    pub record: Option<Record>,
    pub account_id: String,
    pub opportunity_id: String,
}

impl Target {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            record: None,
            account_id: String::new(),
            opportunity_id: String::new(),
        }
    }

    /// One more of an account's.
    pub fn of(kind: Kind, account_id: &str) -> Self {
        Self {
            account_id: account_id.to_owned(),
            ..Self::new(kind)
        }
    }

    pub fn edit(record: Record) -> Self {
        Self {
            record: Some(record.clone()),
            ..Self::new(record.kind())
        }
    }
}

/// How a field is filled in.
enum Widget {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
    Day(Entity<DateField>),
    Moment(Entity<DateField>, Entity<TimeField>),
    Check(bool),
    Choice(Entity<Select>),
}

pub struct RecordForm {
    work: Entity<Work>,
    kind: Kind,
    /// Of the one there is.
    id: Option<String>,
    /// All of the record, also what has no field here.
    first: Map<String, Value>,
    widgets: Vec<(&'static Field, Widget)>,
    /// Of an account: the channel where it is worked for.
    project: Option<Entity<Select>>,
    /// Whose it is. Only an admin says.
    owner: Option<Entity<Select>>,
    /// The fields that can't be sent as they are.
    wrong: Vec<&'static str>,
    busy: bool,
    /// It was asked to be deleted, and is asked again.
    deleting: bool,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Said> for RecordForm {}

fn text_of<'a>(values: &'a Map<String, Value>, key: &str) -> &'a str {
    values.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The channels to choose one from. The one it has may not be this person's to see.
fn projects(book: Option<&Book>, current: &str) -> Vec<(String, SharedString)> {
    let mut options = vec![(String::new(), SharedString::from("Sin proyecto"))];
    let projects = book.map(Book::projects).unwrap_or_default();
    if !current.is_empty() && !projects.iter().any(|it| it.channel_id == current) {
        options.push((current.to_owned(), "Proyecto vinculado".into()));
    }
    options.extend(projects.iter().map(|it| {
        let name = SharedString::from(format!("#{}", it.name));
        (it.channel_id.clone(), name)
    }));
    options
}

/// The team, and whoever has it now if they aren't in it.
fn owners(book: Option<&Book>, current: &str, name: &str) -> Vec<(String, SharedString)> {
    let people = book.map(Book::people).unwrap_or_default();
    let mut options = Vec::new();
    if !people.iter().any(|it| it.user_id == current) {
        options.push((current.to_owned(), SharedString::from(name.to_owned())));
    }
    options.extend(people.iter().map(|it| {
        let name = SharedString::from(it.name.clone());
        (it.user_id.clone(), name)
    }));
    options
}

impl RecordForm {
    pub fn new(
        work: Entity<Work>,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Target { kind, record, .. } = &target;
        let kind = *kind;
        let id = record.as_ref().map(|record| record.own().id.clone());
        let mut first = record.as_ref().map(Record::values).unwrap_or_default();
        if record.is_none() {
            first.insert("kind".into(), kind.id().into());
            for (key, value) in [
                ("accountId", &target.account_id),
                ("opportunityId", &target.opportunity_id),
            ] {
                if !value.is_empty() {
                    first.insert(key.into(), value.as_str().into());
                }
            }
            if kind == Kind::Opportunity {
                first.insert("currency".into(), "USD".into());
            }
        }

        let mut _subscriptions = Vec::new();
        let mut widgets = Vec::new();
        for field in fields(kind) {
            let widget = Self::widget(field, &first, &mut _subscriptions, window, cx);
            widgets.push((field, widget));
        }
        if let Some((_, Widget::Line(input))) = widgets.first() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }

        let host = work.read(cx).host.clone();
        let (admin, me) = (host.is_admin(cx), host.me(cx).to_owned());
        let book = work.read(cx).book.as_ref();
        let channels = (kind == Kind::Account).then(|| {
            let current = text_of(&first, "channelId").to_owned();
            (projects(book, &current), current)
        });
        let team = admin.then(|| match record {
            Some(record) => {
                let own = record.own();
                let options = owners(book, &own.owner_id, &own.owner_name);
                (options, own.owner_id.clone())
            }
            None => (owners(book, &me, &host.name_of(&me, cx)), me),
        });
        let mut select = |options: Option<(Vec<(String, SharedString)>, String)>| {
            let (options, current) = options?;
            Some(cx.new(|_| Select::new(options, current)))
        };
        let (project, owner) = (select(channels), select(team));
        let mut this = Self {
            work,
            kind,
            id,
            first,
            widgets,
            project,
            owner,
            wrong: Vec::new(),
            busy: false,
            deleting: false,
            scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.look(cx);
        this
    }

    fn widget(
        field: &Field,
        values: &Map<String, Value>,
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let value = text_of(values, field.name);
        match field.input {
            Input::Line | Input::Number => {
                let amount = values.get(field.name).and_then(Value::as_f64);
                let value = match amount {
                    Some(amount) => plain(amount),
                    None => value.to_owned(),
                };
                let input = kit::input("", &value, window, cx);
                subscriptions.push(cx.subscribe(&input, |this, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.look(cx);
                    }
                }));
                Widget::Line(input)
            }
            Input::Area(long) => {
                let rows = if long { (10, 16) } else { (3, 8) };
                let input = kit::area("", value, rows, window, cx);
                subscriptions.push(cx.subscribe(&input, |this, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.look(cx);
                    }
                }));
                Widget::Area(input)
            }
            Input::Day => Widget::Day(cx.new(|_| DateField::new(dates::parse(value), true))),
            Input::Moment => {
                let at = moment(value).unwrap_or_else(now_ms);
                let (date, time) = (when::day_of(at), calendar::time_of(at));
                let date = cx.new(|_| DateField::new(Some(date), false));
                let time = cx.new(|cx| TimeField::new(time, window, cx));
                subscriptions
                    .push(cx.subscribe(&date, |this, _, _: &DatePicked, cx| this.look(cx)));
                subscriptions
                    .push(cx.subscribe(&time, |this, _, _: &TimePicked, cx| this.look(cx)));
                Widget::Moment(date, time)
            }
            Input::Check => {
                let on = values.get(field.name).and_then(Value::as_bool);
                Widget::Check(on.unwrap_or(false))
            }
            Input::Choice(options) => {
                let current = match values.contains_key(field.name) {
                    true => value,
                    false => first_choice(field.name),
                };
                let options = options().into_iter();
                let options = options.map(|(id, label)| (id.to_owned(), label.into()));
                let options = options.collect();
                let select = cx.new(|_| Select::new(options, current));
                subscriptions.push(cx.subscribe(&select, |_, _, _: &Picked, cx| cx.notify()));
                Widget::Choice(select)
            }
        }
    }

    /// The record as it is written. `None` in the place of an hour that can't be read.
    fn values(&self, cx: &App) -> (Map<String, Value>, Option<&'static str>) {
        let mut values = self.first.clone();
        let mut unread = None;
        for (field, widget) in &self.widgets {
            let value: Value = match widget {
                Widget::Line(input) => {
                    let text = input.read(cx).value();
                    match field.input {
                        Input::Number => number(&text).into(),
                        _ => text.trim().into(),
                    }
                }
                Widget::Area(input) => input.read(cx).value().trim().into(),
                Widget::Day(date) => {
                    let day = date.read(cx).value();
                    day.map(dates::iso).unwrap_or_default().into()
                }
                Widget::Moment(date, time) => {
                    let (date, time) = (date.read(cx).value(), time.read(cx).value(cx));
                    let Some((date, time)) = date.zip(time) else {
                        unread = Some(field.label);
                        continue;
                    };
                    let at = calendar::moment(date, time);
                    // Its seconds aren't seen here: they aren't a change.
                    let was = moment(text_of(&values, field.name));
                    if was.is_some_and(|was| was.div_euclid(MINUTE) == at.div_euclid(MINUTE)) {
                        continue;
                    }
                    iso_moment(at).into()
                }
                Widget::Check(on) => (*on).into(),
                Widget::Choice(select) => select.read(cx).value().into(),
            };
            values.insert(field.name.into(), value);
        }
        for (key, select) in [("channelId", &self.project), ("ownerId", &self.owner)] {
            if let Some(select) = select {
                values.insert(key.into(), select.read(cx).value().into());
            }
        }
        (values, unread)
    }

    /// After something is written.
    fn look(&mut self, cx: &mut Context<Self>) {
        let (values, unread) = self.values(cx);
        self.wrong = wrong(self.kind, &values);
        self.wrong.extend(unread);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look(cx);
        if self.busy || !self.wrong.is_empty() {
            return;
        }
        let (mut values, _) = self.values(cx);
        if self.id.is_none() {
            values.insert("id".into(), new_id(self.kind, now_ms()).into());
        }
        let api = self.work.read(cx).host.api.clone();
        let what = async move { api.save_sales_record(values).await.map(drop) };
        self.send(what, window, cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone().filter(|_| !self.busy) else {
            return;
        };
        let api = self.work.read(cx).host.api.clone();
        let what = async move { api.delete_sales_record(&id).await };
        self.send(what, window, cx);
    }

    /// Closed once it is done.
    fn send(
        &mut self,
        what: impl Future<Output = Result<(), slack_core::api::ApiError>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        cx.notify();
        let work = self.work.clone();
        change(&work, what, window, cx, |this, done, _, cx| {
            this.busy = false;
            cx.emit(match done {
                Ok(()) => Said::Close,
                Err(err) => Said::Toast(err.message),
            });
            cx.notify();
        });
    }

    // --- Drawing -------------------------------------------------------------------------

    fn field(ix: usize, field: &Field, widget: &Widget, cx: &Context<Self>) -> Div {
        let hint = (!field.hint.is_empty()).then(|| kit::small(field.hint));
        let input: AnyElement = match widget {
            Widget::Line(input) => kit::boxed().child(Line::new(input)).into_any_element(),
            Widget::Area(input) => kit::boxed().child(Textarea::new(input)).into_any_element(),
            Widget::Day(date) => date.clone().into_any_element(),
            Widget::Choice(select) => select.clone().into_any_element(),
            Widget::Moment(date, time) => div()
                .flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(date.clone()))
                .child(div().flex_none().w(px(124.)).child(time.clone()))
                .into_any_element(),
            Widget::Check(on) => {
                let check = kit::check(("check", ix), *on, field.label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some((_, Widget::Check(on))) = this.widgets.get_mut(ix) {
                            *on = !*on;
                            cx.notify();
                        }
                    },
                ));
                return div().flex().child(check);
            }
        };
        kit::field(field.label, input).children(hint)
    }

    fn footer(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let account = self.kind == Kind::Account;
        let delete = self.id.is_some().then(|| {
            let (label, tone) = match self.deleting {
                true if account => ("Sí, eliminar el cliente y todo lo suyo", theme::DANGER),
                true => ("Sí, eliminar", theme::DANGER),
                false => ("Eliminar", theme::MUTED),
            };
            kit::link("delete", label)
                .mr_auto()
                .h(px(32.))
                .flex()
                .items_center()
                .text_color(color(tone))
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.deleting {
                        return this.delete(window, cx);
                    }
                    this.deleting = true;
                    cx.notify();
                }))
                .into_any_element()
        });
        let label = if self.busy { "Guardando…" } else { "Guardar" };
        let save = kit::primary("save", label)
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let off = self.busy || !self.wrong.is_empty();
        let last = [
            parts::cancel("Cancelar", cx),
            kit::off_if(off, save).into_any_element(),
        ];
        delete.into_iter().chain(last).collect()
    }
}

impl Render for RecordForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = self.widgets.iter().enumerate();
        let fields = fields.map(|(ix, (field, widget))| {
            let drawn = Self::field(ix, field, widget, cx).min_w_0();
            match field.is_wide() {
                true => drawn.col_span_full(),
                false => drawn,
            }
        });
        let project = self.project.clone().map(|select| {
            kit::field("Proyecto en la plataforma", select)
                .min_w_0()
                .child(kit::small(
                    "El canal donde se trabaja para este cliente: trae sus horas registradas.",
                ))
        });
        let owner = self.owner.clone();
        let owner = owner.map(|select| kit::field("Responsable", select).min_w_0());
        let grid = div()
            .grid()
            .grid_cols(2)
            .gap_3()
            .children(fields)
            .children(project)
            .children(owner);
        let wrong = (!self.wrong.is_empty()).then(|| {
            kit::small(format!("Falta: {}", self.wrong.join(", ")))
                .pt_3()
                .text_color(color(theme::WARNING))
        });
        let body = div().child(grid).children(wrong);
        kit::dialog(
            title(self.kind, self.id.is_none()),
            680.,
            &self.scroll,
            body,
            self.footer(cx),
            parts::closes(cx),
        )
    }
}
