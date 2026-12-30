//! Sales (`/app/sales`): the team's sales assistant. The clients with their opportunities and
//! meetings, what is expected to be sold, and what the assistant writes about all of it. The
//! web's `SalesView.tsx`, in Spanish as there.

mod accounts;
mod panels;
mod parts;
mod prompt;
mod record_form;
mod result;
mod roi;
mod slides;
mod tools;
mod work;

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, ClickEvent, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, MouseButton, NavigationDirection, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, canvas, div, point, px,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use slack_core::apps::sales::book::{Book, in_order};
use slack_core::apps::sales::forecast::{Period, Priority};
use slack_core::apps::sales::place::{Address, Answer, Place, Tab, obey};
use slack_core::apps::sales::text::{DAY_MS, Known, utc_day};
use slack_core::apps::sales::{About, Ask, Flow, Kind, Lead, Person, can_use, leads};
use slack_core::dates::{self, now_ms};

use super::{AppEvent, Host, Page};
use crate::assets::Icon;
use crate::theme::{self, color};
use crate::ui::kit::{self, DateField, DatePicked, Picked, Select};
use crate::ui::tip;
use prompt::{Prompt, Question};
use record_form::{RecordForm, Target};
use result::ResultView;
use roi::RoiSheet;
use work::Work;

/// What a pop-up did, or asks for.
pub(crate) enum Said {
    Close,
    Toast(String),
    /// Where a record is.
    Open(String),
    /// What was asked for, in words, for the assistant to write.
    Write(String),
}

/// The opportunities behind a number.
struct Drill {
    name: String,
    ids: Vec<String>,
}

/// Something the assistant can be asked to write. The last one it wrote about the same is opened
/// if there is one, unless it needs to be told something each time.
struct Writes {
    flow: Flow,
    label: &'static str,
    about: About,
    since: String,
    asks: Option<Question>,
    /// The main one of its place.
    main: bool,
}

impl Writes {
    fn new(flow: Flow, label: &'static str, about: About) -> Self {
        Self {
            flow,
            label,
            about,
            since: String::new(),
            asks: None,
            main: false,
        }
    }

    fn main(self, main: bool) -> Self {
        Self { main, ..self }
    }

    fn since(self, since: String) -> Self {
        Self { since, ..self }
    }

    fn asking(self, asks: &'static str, example: &'static str) -> Self {
        Self {
            asks: Some(Question { asks, example }),
            ..self
        }
    }
}

type Shown = (Entity<ResultView>, Subscription);

/// So many places are remembered, to go back to them.
const PAST: usize = 30;

pub struct Sales {
    host: Host,
    work: Entity<Work>,
    place: Place,
    /// Where one was before, the latest last.
    past: Vec<Place>,
    /// What an address asks for besides its place, until the records are here.
    address: Option<Address>,

    // Of the panels.
    period: Period,
    /// Whose. Empty: everyone's.
    owner: Entity<Select>,
    drill: Option<Drill>,
    priorities: Vec<Priority>,

    // Of the clients.
    query: Entity<InputState>,
    /// All, mine, the ones I follow or the strategic ones.
    kept: Entity<Select>,
    segment: Entity<Select>,
    /// How many of them are drawn.
    drawn: usize,
    /// The channel that is becoming a client.
    adopting: Option<String>,
    /// What changed in one, from when.
    since: Entity<DateField>,

    // Of the prospecting.
    ideal: Entity<TextareaState>,
    sources: Entity<TextareaState>,
    lead_segment: Entity<Select>,
    /// What was found, and whether it is a client already.
    leads: Vec<(Lead, bool)>,
    picked: HashSet<usize>,
    adding: bool,

    question: Entity<TextareaState>,
    /// The answer, under what was asked for.
    answer: Option<Shown>,
    /// Over the page. It is kept after it is closed: opened again, it is as it was left.
    result: Option<Shown>,
    result_open: bool,
    sheet: Option<(AnyView, Subscription)>,
    /// What the open pop-up is asking about.
    asking: Option<Ask>,
    /// Something has to be brought into view the next time it is drawn.
    seek: Rc<Cell<bool>>,
    scroll: ScrollHandle,
    result_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AppEvent> for Sales {}

impl Page for Sales {
    /// The sidebar's address: back to one's own panel.
    fn go(&mut self, _: &[String], window: &mut Window, cx: &mut Context<Self>) {
        self.open("", window, cx);
    }

    fn asked(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open(query, window, cx);
    }

    fn reconnected(&mut self, cx: &mut Context<Self>) {
        if self.is_allowed(cx) && self.work.read(cx).error.is_some() {
            self.work.update(cx, |work, cx| work.load(cx));
        }
    }

    fn dismiss(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.sheet.take().is_some() || std::mem::take(&mut self.result_open);
        if open {
            self.asking = None;
            cx.notify();
        }
        open
    }
}

/// What a list to filter by has, after the one that doesn't.
fn named(
    all: &'static str,
    names: impl IntoIterator<Item = (String, String)>,
) -> Vec<(String, SharedString)> {
    let names = names.into_iter();
    let names = names.map(|(id, name)| (id, SharedString::from(name)));
    std::iter::once((String::new(), all.into()))
        .chain(names)
        .collect()
}

impl Sales {
    /// `query`: what follows the `?` of the address.
    pub fn new(
        host: Host,
        _path: &[String],
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let work = cx.new(|_| Work::new(host.clone()));
        let address = Address::read(query);
        let search = kit::input("Buscar cliente…", "", window, cx);
        let kept = [
            ("todas", "Todos los que veo"),
            ("mias", "Mis clientes"),
            ("seguimiento", "Mi lista de seguimiento"),
            ("estrategicas", "Estratégicas"),
        ];
        let kept = kept.map(|(id, label)| (id.to_owned(), SharedString::from(label)));
        let kept = cx.new(|_| Select::new(kept.to_vec(), "todas"));
        let [owner, segment, lead_segment] =
            [(); 3].map(|()| cx.new(|_| Select::new(Vec::new(), "")));
        let month_ago = dates::parse(&utc_day(now_ms() - 30 * DAY_MS));
        let since = cx.new(|_| DateField::new(month_ago, false));
        let ideal = kit::area(
            "Distribuidoras en Ecuador con 50 a 500 empleados que toman pedidos por WhatsApp. \
             Cargo objetivo: gerente de operaciones.",
            "",
            (5, 12),
            window,
            cx,
        );
        let sources = kit::area(
            "Directorio de la Cámara de Comercio (2026-11):\nDistribuidora X — Guayaquil — \
             distribuidorax.com — 120 empleados…",
            "",
            (5, 12),
            window,
            cx,
        );
        let question = kit::area("Escribe la pregunta del cliente…", "", (3, 8), window, cx);

        let mut _subscriptions = vec![
            cx.observe_in(&work, window, |this, _, window, cx| this.settle(window, cx)),
            cx.subscribe(&work, |_, _, event: &AppEvent, cx| cx.emit(event.clone())),
            cx.subscribe(&since, |_, _, _: &DatePicked, cx| cx.notify()),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.drawn = accounts::DRAWN;
                    cx.notify();
                }
            }),
        ];
        for select in [&owner, &kept, &segment, &lead_segment] {
            _subscriptions.push(cx.subscribe(select, |this, _, _: &Picked, cx| {
                this.drawn = accounts::DRAWN;
                cx.notify();
            }));
        }
        for input in [&ideal, &sources, &question] {
            _subscriptions.push(cx.subscribe(input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        let this = Self {
            host,
            work,
            place: address.place.clone(),
            past: Vec::new(),
            address: Some(address),
            period: Period::default(),
            owner,
            drill: None,
            priorities: Vec::new(),
            query: search,
            kept,
            segment,
            drawn: accounts::DRAWN,
            adopting: None,
            since,
            ideal,
            sources,
            lead_segment,
            leads: Vec::new(),
            picked: HashSet::new(),
            adding: false,
            question,
            answer: None,
            result: None,
            result_open: false,
            sheet: None,
            asking: None,
            seek: Rc::default(),
            scroll: ScrollHandle::new(),
            result_scroll: ScrollHandle::new(),
            _subscriptions,
        };
        if this.is_allowed(cx) {
            this.work.update(cx, |work, cx| work.load(cx));
        }
        this
    }

    /// Another address of sales, while it is open: `/ventas` in the chat, or the sidebar's.
    pub fn open(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.sheet = None;
        let address = Address::read(query);
        self.go(address.place.clone(), window, cx);
        self.address = Some(address);
        self.settle(window, cx);
    }

    /// Sales is for the team.
    fn is_allowed(&self, cx: &App) -> bool {
        can_use(self.host.chat.read(cx).store.me().role)
    }

    /// Who sees everyone's, and says whose a record is.
    fn is_leader(&self, cx: &App) -> bool {
        leads(self.host.chat.read(cx).store.me().role)
    }

    fn book<'a>(&self, cx: &'a App) -> Option<&'a Book> {
        self.work.read(cx).book.as_ref()
    }

    // --- Going around --------------------------------------------------------------------

    /// To where one was.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.past.pop() {
            let past = std::mem::take(&mut self.past);
            self.go(place, window, cx);
            self.past = past;
        }
    }

    fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if place != self.place {
            if self.past.len() == PAST {
                self.past.remove(0);
            }
            self.past.push(self.place.clone());
        }
        if place.tab != self.place.tab {
            self.drill = None;
            self.period = Period::default();
            self.picked.clear();
            self.owner.update(cx, |owner, cx| owner.set("", cx));
        }
        self.seek.set(!place.focus.is_empty());
        if place.focus.is_empty() {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        self.place = place;
        self.result_open = false;
        self.settle(window, cx);
    }

    /// What a click that goes to a place does.
    fn goes(
        &self,
        place: Place,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
        let view = cx.weak_entity();
        move |_, window, cx| {
            let _ = view.update(cx, |this, cx| this.go(place.clone(), window, cx));
        }
    }

    fn open_record(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let place = self
            .book(cx)
            .and_then(|book| book.record(id))
            .map(Place::of);
        if let Some(place) = place {
            self.go(place, window, cx);
        }
    }

    /// In the middle of what is seen, the first time it is drawn after it is asked for.
    fn brings_into_view(&self) -> impl IntoElement + use<> {
        let (seek, scroll) = (self.seek.clone(), self.scroll.clone());
        canvas(
            move |at, window, _| {
                if !seek.take() {
                    return;
                }
                let below = at.center().y - scroll.bounds().center().y;
                let offset = scroll.offset();
                scroll.set_offset(point(offset.x, (offset.y - below).min(px(0.))));
                window.on_next_frame(|window, _| window.refresh());
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }

    // --- What is worked out --------------------------------------------------------------

    /// After the records, or the place, are others.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let me = self.host.me(cx).to_owned();
        let everyone = match self.is_leader(cx) {
            true => "Todo el equipo",
            false => "Todo lo que veo",
        };
        let Some(book) = self.work.read(cx).book.as_ref() else {
            return;
        };
        let same = |name: String| (name.clone(), name);
        let owners = book.owners().into_iter();
        let owners = owners.map(|Person { user_id, name }| (user_id, name));
        let owners = named(everyone, owners);
        let segments = named("Todos los segmentos", book.segments().into_iter().map(same));
        self.priorities = match self.place.tab {
            Tab::Panel => book.priorities(&me, now_ms()),
            _ => Vec::new(),
        };
        let answer = match self.place.tab {
            Tab::Prospecting => book.latest_of(Flow::Discovery, &me),
            Tab::Knowledge => book.latest_of(Flow::Answer, &me),
            _ => None,
        };
        let found = answer
            .map(|it| it.result.leads.as_slice())
            .unwrap_or_default();
        let known = Known::new(book.accounts());
        let found = found.iter().map(|lead| {
            let known = known.has(&lead.company, &lead.domain);
            (lead.clone(), known)
        });
        self.leads = found.collect();
        let industries = in_order(self.leads.iter().map(|(lead, _)| lead.industry.as_str()));
        let industries = named("Todos los segmentos", industries.into_iter().map(same));
        let kept = match (&self.answer, answer) {
            (Some((view, _)), Some(answer)) => view.read(cx).is_of(answer),
            (None, None) => true,
            _ => false,
        };
        let answer = answer.filter(|_| !kept).cloned();

        for (select, options) in [
            (&self.owner, owners),
            (&self.segment, segments),
            (&self.lead_segment, industries),
        ] {
            select.update(cx, |select, cx| {
                // What it was on may be gone.
                if !options.iter().any(|(id, _)| id == select.value()) {
                    select.set("", cx);
                }
                select.set_options(options, cx);
            });
        }
        if !kept {
            self.answer = answer.map(|artifact| {
                let work = self.work.clone();
                let view = cx.new(|cx| ResultView::new(work, artifact, window, cx));
                let events = cx.subscribe_in(&view, window, Self::hear);
                (view, events)
            });
        }
        if let Some(address) = self.address.take() {
            self.arrive(address, window, cx);
        }
    }

    /// The records are here: does what the address asked for.
    fn arrive(&mut self, address: Address, window: &mut Window, cx: &mut Context<Self>) {
        self.seek.set(!address.place.focus.is_empty());
        if !address.result.is_empty() {
            self.show_result(&address.result, window, cx);
        }
        let Some((name, does)) = address.order else {
            return;
        };
        let Some(book) = self.book(cx) else { return };
        match obey(book, &name, &does, now_ms()) {
            Answer::Unknown(says) => cx.emit(AppEvent::Toast(says)),
            Answer::Open(id, then) => {
                self.go(Place::account(&id), window, cx);
                match then {
                    Some(Ok(ask)) => self.write(ask, window, cx),
                    Some(Err(why)) => cx.emit(AppEvent::Toast(why.into())),
                    None => {}
                }
            }
        }
    }

    // --- The assistant -------------------------------------------------------------------

    /// Asks for it, and opens what comes.
    fn write(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(ask, window, cx, |this, id, window, cx| {
            this.show_result(&id, window, cx);
        });
    }

    /// `then` is given what was written, by its id.
    fn ask(
        &mut self,
        ask: Ask,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.work.read(cx).running.is_some() {
            return;
        }
        self.work.update(cx, |work, cx| {
            work.running = Some(ask.key());
            cx.notify();
        });
        let api = self.host.api.clone();
        let asked = ask.clone();
        let what = async move { api.ask_sales(&asked).await };
        self.host
            .clone()
            .ask_in(what, window, cx, move |this, answer, window, cx| {
                let (artifact, why) = match answer {
                    Ok(artifact) => (Some(artifact), None),
                    Err(err) => (None, Some(err.message)),
                };
                let id = artifact.as_ref().map(|artifact| artifact.id.clone());
                this.work.update(cx, |work, cx| work.wrote(artifact, cx));
                if let Some(why) = why {
                    cx.emit(AppEvent::Toast(why));
                }
                let Some(id) = id else { return };
                // What it was told in a pop-up isn't needed any more.
                if this.asking.as_ref().is_some_and(|it| it.key() == ask.key()) {
                    this.asking = None;
                    this.sheet = None;
                }
                then(this, id, window, cx);
            });
    }

    fn show_result(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(artifact) = self.book(cx).and_then(|book| book.artifact(id)).cloned() else {
            return;
        };
        let same = |(view, _): &Shown| view.read(cx).is_of(&artifact);
        if !self.result.as_ref().is_some_and(same) {
            let work = self.work.clone();
            let view = cx.new(|cx| ResultView::new(work, artifact, window, cx));
            let events = cx.subscribe_in(&view, window, Self::hear);
            self.result = Some((view, events));
            self.result_scroll = ScrollHandle::new();
        }
        self.result_open = true;
        cx.notify();
    }

    /// What a pop-up says.
    fn hear<V: 'static>(
        &mut self,
        _: &Entity<V>,
        said: &Said,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match said {
            Said::Close => {
                self.sheet = None;
                self.asking = None;
                cx.notify();
            }
            Said::Toast(text) => cx.emit(AppEvent::Toast(text.clone())),
            Said::Open(id) => self.open_record(id, window, cx),
            Said::Write(input) => {
                if let Some(ask) = &self.asking {
                    let input = input.clone();
                    let ask = Ask {
                        input,
                        ..ask.clone()
                    };
                    self.write(ask, window, cx);
                }
            }
        }
    }

    // --- The pop-ups ---------------------------------------------------------------------

    fn show_sheet<V: Render + EventEmitter<Said>>(
        &mut self,
        view: Entity<V>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = cx.subscribe_in(&view, window, Self::hear);
        self.asking = None;
        self.sheet = Some((view.into(), events));
        cx.notify();
    }

    fn open_form(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let work = self.work.clone();
        let view = cx.new(|cx| RecordForm::new(work, target, window, cx));
        self.show_sheet(view, window, cx);
    }

    fn edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let record = self.book(cx).and_then(|book| book.record(id)).cloned();
        if let Some(record) = record {
            self.open_form(Target::edit(record), window, cx);
        }
    }

    /// The button that changes a record.
    fn edits(&self, id: &str, label: &'static str, cx: &Context<Self>) -> AnyElement {
        let key = SharedString::from(format!("edit-{label}-{id}"));
        let id = id.to_owned();
        parts::button(key, label, false)
            .on_click(cx.listener(move |this, _, window, cx| this.edit(&id, window, cx)))
            .into_any_element()
    }

    /// The button that writes a new record. `account_id`: empty, of none.
    fn adds(
        &self,
        kind: Kind,
        label: &'static str,
        account_id: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let account_id = account_id.to_owned();
        parts::button(label, label, false)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_form(Target::of(kind, &account_id), window, cx);
            }))
            .into_any_element()
    }

    fn open_roi(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(book) = self.book(cx) else { return };
        let Some(opportunity) = book.opportunity(id).cloned() else {
            return;
        };
        let account = book.account(&opportunity.account_id);
        let account = account.map(|it| it.name.clone()).unwrap_or_default();
        let work = self.work.clone();
        let view = cx.new(|cx| RoiSheet::new(work, opportunity, account, window, cx));
        self.show_sheet(view, window, cx);
    }

    fn start_asking(
        &mut self,
        ask: Ask,
        label: &'static str,
        question: Question,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let work = self.work.clone();
        let view = cx.new(|cx| Prompt::new(work, label, question, window, cx));
        self.show_sheet(view, window, cx);
        self.asking = Some(ask);
    }

    /// The button of something to be written: it opens the last one there is, with another to
    /// write it again.
    fn writes(&self, it: Writes, cx: &Context<Self>) -> AnyElement {
        let Writes {
            flow,
            label,
            about,
            since,
            asks,
            main,
        } = it;
        let work = self.work.read(cx);
        let there_is = work.book.as_ref().filter(|_| asks.is_none());
        let there_is = there_is.and_then(|book| book.latest(flow, &about));
        let there_is = there_is.map(|artifact| artifact.id.clone());
        let ask = Ask {
            flow,
            about,
            since,
            input: String::new(),
        };
        let key = ask.key();
        let off = work.running.is_some();
        let says: SharedString = match &there_is {
            _ if work.running.as_ref() == Some(&key) => "Generando…".into(),
            Some(_) => format!("Ver: {label}").into(),
            None => label.into(),
        };
        let again = there_is.is_some().then(|| {
            let ask = ask.clone();
            let id = SharedString::from(format!("again-{key}"));
            let says = "Generar de nuevo con los datos actuales";
            let again = kit::tool(id, Icon::Refresh, says)
                .size(px(26.))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.write(ask.clone(), window, cx);
                }));
            kit::off_if(off, again)
        });
        let button = parts::button(SharedString::from(key), says, main).on_click(cx.listener(
            move |this, _, window, cx| {
                if this.work.read(cx).running.is_some() {
                    return;
                }
                match (&there_is, asks) {
                    (Some(id), _) => this.show_result(id, window, cx),
                    (None, Some(asks)) => {
                        this.start_asking(ask.clone(), label, asks, window, cx);
                    }
                    (None, None) => this.write(ask.clone(), window, cx),
                }
            },
        ));
        div()
            .flex()
            .items_center()
            .child(kit::off_if(off, button))
            .children(again)
            .into_any_element()
    }

    // --- Drawing -------------------------------------------------------------------------

    fn header(&self, cx: &Context<Self>) -> Div {
        let header = kit::header(Icon::Sales, "Sales · Asistente comercial");
        if !self.is_allowed(cx) {
            return header;
        }
        let work = self.work.read(cx);
        let updating = work.loading && work.book.is_some();
        let on = work.with_demo;
        let knob = div()
            .size(px(14.))
            .rounded_full()
            .bg(color(theme::BACKGROUND));
        let track = div()
            .flex_none()
            .w(px(34.))
            .h(px(20.))
            .p(px(3.))
            .flex()
            .rounded_full()
            .bg(color(if on { theme::PRIMARY } else { theme::BORDER }));
        let track = match on {
            true => track.justify_end().child(knob),
            false => track.child(knob),
        };
        let says = "Muestra u oculta los datos ficticios de la demo (solo para ti)";
        let demo = div()
            .id("demo")
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .tooltip(tip(says.into()))
            .child(kit::small("Datos demo"))
            .child(track)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.work.update(cx, |work, cx| work.show_demo(!on, cx));
            }));
        header
            .children(updating.then(|| kit::small("Actualizando…")))
            .child(kit::off_if(work.loading, demo))
    }

    fn tabs(&self, cx: &Context<Self>) -> Div {
        let leader = self.is_leader(cx);
        let tabs = Tab::ALL.into_iter();
        let tabs = tabs.filter(|tab| leader || *tab != Tab::Leadership);
        let tabs: Vec<Tab> = tabs.collect();
        let names: Vec<SharedString> = tabs.iter().map(|tab| tab.label().into()).collect();
        let current = tabs.iter().position(|tab| *tab == self.place.tab);
        let view = cx.weak_entity();
        // The leadership of an address of someone who has none: no tab is on.
        let current = current.unwrap_or(usize::MAX);
        kit::tabs("tabs", &names, current, move |ix, window, cx| {
            let place = Place::tab(tabs[ix]);
            let _ = view.update(cx, |this, cx| this.go(place, window, cx));
        })
    }

    fn content(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let work = self.work.read(cx);
        let error = work.error.clone().map(|error| kit::told(error, false));
        let content = match &work.book {
            None if error.is_some() => None,
            None => Some(kit::muted("Cargando…")),
            Some(book) => Some(match self.place.tab {
                Tab::Panel => self.panel(book, cx),
                Tab::Accounts => match book.account(&self.place.account) {
                    Some(account) => self.account(book, account, cx),
                    None => self.accounts(book, window, cx),
                },
                Tab::Forecast => self.forecast(book, cx),
                Tab::Leadership => self.leadership(book, cx),
                Tab::Prospecting => self.prospecting(cx),
                Tab::Knowledge => self.knowledge(book, cx),
                Tab::Demo => self.demo(book, cx),
            }),
        };
        div()
            .p_4()
            .pb(px(48.))
            .flex()
            .flex_col()
            .gap_3()
            .children(error)
            .children(content)
            .into_any_element()
    }

    fn over(&self, window: &Window, cx: &Context<Self>) -> Vec<AnyElement> {
        let result = self.result.as_ref().filter(|_| self.result_open);
        let result = result.map(|(view, _)| {
            let this = cx.weak_entity();
            let close = move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.result_open = false;
                    cx.notify();
                });
            };
            let shut = close.clone();
            let shut = kit::quiet("close", "Cerrar")
                .on_click(move |_, window, cx| shut(window, cx))
                .into_any_element();
            let name = view.read(cx).title().to_owned();
            let scroll = &self.result_scroll;
            let body = view.clone();
            kit::over(
                kit::dialog(name, 760., scroll, body, vec![shut], close),
                window,
            )
        });
        let sheet = self.sheet.as_ref();
        let sheet = sheet.map(|(view, _)| kit::over(view.clone(), window));
        result.into_iter().chain(sheet).collect()
    }
}

impl Render for Sales {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(cx);
        if !self.is_allowed(cx) {
            let says = "Ventas es para el equipo de MindfulTech.";
            return kit::page(header, kit::muted(says).p_6());
        }
        let content = self.content(window, cx);
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py(px(6.))
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .flex()
                    .items_center()
                    .gap_1()
                    .children((!self.past.is_empty()).then(|| {
                        kit::tool("back", Icon::ChevronLeft, "Volver a donde estabas")
                            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)))
                    }))
                    .child(self.tabs(cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(kit::scrolls("sales", &self.scroll, content)),
            );
        kit::page(header, body)
            // The mouse's own button.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.back(window, cx)),
            )
            .children(self.over(window, cx))
    }
}
