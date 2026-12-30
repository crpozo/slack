//! AI Notes (`/app/notes`): what the AI wrote of each call of one's direct messages, the newest
//! first, with what narrows them down beside them and all of one in a panel. The web's
//! `NotesHub.tsx`. A conversation has the same card ([`in_chat`]), and opens the panel
//! ([`NotePanel`]) and what sends its action items to a board ([`SendToBoard`]) over itself.

mod call;
mod card;
mod details;
mod filters;
mod panel;
mod send;
mod topic;

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    Rgba, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, list, px,
};
use gpui_base::Scrollbar;
use gpui_base::input::{InputEvent, InputState};
use serde_json::Value;
use slack_core::apps::notes::{
    Asked, Category, Filed, Filter, Heard, Hub, Note, Stage, cut, date_group, fold,
};
use slack_core::model::Role;

use super::{AppEvent, Host, Page};
use crate::assets::{Icon, icon};
use crate::chat::{ChatEvent, now_ms};
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, Picked, Select, small};
use crate::ui::when;

use card::Brief;
use panel::NoteChanged;

pub use call::{Asks, in_chat};
pub use panel::NotePanel;
pub use send::SendToBoard;

/// From this width of the window on, the filters have a column of their own.
const WIDE: f32 = 1024.;
/// What is drawn beyond what is seen; the older notes are asked for from there.
const OVERDRAW: f32 = 400.;
/// The old notes are filed a few at a time, so many times at most.
const ROUNDS: u32 = 40;

fn is_wide(window: &Window) -> bool {
    window.viewport_size().width >= px(WIDE)
}

/// The colour of a category, the same everywhere.
fn tone_of(category: Category) -> Rgba {
    match category {
        Category::Client => color(theme::SKY),
        Category::Project => color(theme::PRIMARY),
        Category::Planning => color(theme::WARNING),
        // The web has a violet and another blue for these two.
        Category::Sales => tint(theme::WARNING, 0.5),
        Category::Technical => tint(theme::SKY, 0.5),
        Category::Support => color(theme::DANGER),
        Category::Team => color(theme::ONLINE),
        Category::Other => color(theme::MUTED),
    }
}

fn dot(category: Category, side: f32) -> Div {
    div()
        .flex_none()
        .size(px(side))
        .rounded_full()
        .bg(tone_of(category))
}

/// `kit::quiet` with an icon before its name.
fn button(id: &'static str, glyph: Icon, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_3()
        .h(px(32.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .border_1()
        .border_color(tint(theme::PRIMARY, 0.5))
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .hover(|s| s.bg(tint(theme::PRIMARY, 0.15)))
        .child(icon(glyph, 14.).text_color(color(theme::ACCENT)))
        .child(label.into())
}

/// One of the AI's tags.
fn tag(text: &str) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(2.))
        .rounded_md()
        .text_size(px(11.))
        .line_height(px(15.))
        .text_color(color(theme::MUTED))
        .child(format!("#{text}"))
}

/// Cuts what is written over `max`, as the web's fields do. It is heard after each change.
fn keep_to(input: &Entity<InputState>, max: usize, window: &mut Window, cx: &mut App) {
    let text = input.read(cx).value();
    let kept = cut(&text, max);
    if kept.len() < text.len() {
        let kept = kept.to_owned();
        input.update(cx, |input, cx| input.set_value(kept, window, cx));
    }
}

/// Who the call was with, as it is said.
fn with(peer: &str) -> String {
    format!("with {}", if peer.is_empty() { "someone" } else { peer })
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    /// Only where they have no column.
    Filters,
    /// So many are missing their title or their category.
    Unsorted(usize),
    /// The topic whose meetings are shown.
    Topic,
    /// How many the filters let through.
    Matching(usize),
    Loading,
    Failed,
    /// There are none at all.
    Empty,
    /// A heading, and how many are under it.
    Day(String, usize),
    /// By its key.
    Note(String),
    /// None of the ones that are here.
    Nothing,
    More,
    /// The older ones didn't come.
    Error,
}

struct Open {
    panel: Entity<NotePanel>,
    _events: [Subscription; 2],
}

pub struct Notes {
    host: Host,
    hub: Hub,
    filter: Filter,
    query: Entity<InputState>,
    /// Only the calls with them.
    person: Entity<Select>,
    /// Who the calls were with, by name.
    people: Vec<(String, String)>,
    /// All the tags are shown, not only the most used.
    all_tags: bool,
    /// The AI is filing the old ones.
    sorting: bool,
    rows: Vec<Row>,
    list: ListState,
    /// What the cards say that takes reading all of a summary, by their keys.
    briefs: HashMap<String, Brief>,
    open: Option<Open>,
    side: ScrollHandle,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<AppEvent> for Notes {}

impl Page for Notes {
    fn heard(&mut self, kind: &str, event: &Value, cx: &mut Context<Self>) {
        let heard = self.hub.hear(kind, event);
        self.follow(heard, cx);
    }

    fn reconnected(&mut self, cx: &mut Context<Self>) {
        if self.is_guest(cx) {
            return;
        }
        let asked = self.hub.refresh();
        self.ask(asked, cx);
        self.load_topics(cx);
        self.changed(cx);
    }

    fn dismiss(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        if !open.panel.update(cx, |panel, cx| panel.dismiss(cx)) {
            self.open = None;
            cx.notify();
        }
        true
    }
}

impl Notes {
    /// `path`: only `["notes"]`, as in the web.
    pub fn new(host: Host, _path: &[String], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = kit::input("Search summaries, topics and people", "", window, cx);
        let person = cx.new(|_| Select::new(vec![everyone()], ""));
        let _subscriptions = [
            cx.subscribe(&query, |this, query, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter.query = query.read(cx).value().to_string();
                    this.settle(cx);
                }
            }),
            cx.subscribe(&person, |this, _, _: &Picked, cx| this.settle(cx)),
            cx.subscribe(&host.chat, |this, _, event, cx| {
                // The names may have come, or changed.
                if matches!(event, ChatEvent::Sidebar) && this.people != this.people_now(cx) {
                    this.settle(cx);
                }
            }),
        ];
        let mut this = Self {
            host,
            hub: Hub::default(),
            filter: Filter::default(),
            query,
            person,
            people: Vec::new(),
            all_tags: false,
            sorting: false,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            briefs: HashMap::new(),
            open: None,
            side: ScrollHandle::new(),
            _subscriptions,
        };
        if !this.is_guest(cx) {
            this.load(cx);
        }
        this
    }

    /// From outside the team: the notes aren't for them.
    fn is_guest(&self, cx: &Context<Self>) -> bool {
        self.host.chat.read(cx).store.me().role == Role::Guest
    }

    // --- The server ------------------------------------------------------------------------

    fn load(&mut self, cx: &mut Context<Self>) {
        let asked = self.hub.load();
        self.ask(asked, cx);
        self.load_topics(cx);
        self.changed(cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if let Some(asked) = self.hub.load_more() {
            self.ask(asked, cx);
            self.settle(cx);
        }
    }

    fn ask(&self, asked: Asked, cx: &mut Context<Self>) {
        let (api, wanted) = (self.host.api.clone(), asked.clone());
        let work = async move { api.notes(&wanted).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            if this.hub.answered(&asked, answer.map_err(|err| err.message)) {
                this.changed(cx);
            }
        });
    }

    fn load_topics(&self, cx: &mut Context<Self>) {
        let api = self.host.api.clone();
        let work = async move { api.note_topics().await };
        self.host.ask(work, cx, |this, answer, cx| {
            // Without them the list still works: there is only nothing to choose.
            if let Ok(topics) = answer {
                this.hub.topics = topics;
                cx.notify();
            }
        });
    }

    /// The AI gives the old notes a title and a category. Each is then heard as a change.
    fn sort(&mut self, cx: &mut Context<Self>) {
        if !self.sorting {
            self.sorting = true;
            self.sort_all(cx);
            cx.notify();
        }
    }

    /// All of them, one request after another: it goes on if the page is left.
    fn sort_all(&self, cx: &mut Context<Self>) {
        let api = self.host.api.clone();
        let work = async move {
            for _ in 0..ROUNDS {
                let did = api.sort_notes().await?;
                if did.remaining == 0 || did.classified == 0 {
                    break;
                }
            }
            Ok(())
        };
        self.host
            .ask(work, cx, move |this, answer: Result<(), _>, cx| {
                if let Err(err) = answer {
                    cx.emit(AppEvent::Toast(err.message));
                }
                this.sorting = false;
                cx.notify();
            });
    }

    fn follow(&mut self, heard: Heard, cx: &mut Context<Self>) {
        match heard {
            Heard::Nothing => {}
            Heard::Changed => self.changed(cx),
            Heard::Refiled => {
                self.load_topics(cx);
                self.changed(cx);
            }
        }
    }

    // --- What is shown -----------------------------------------------------------------------

    fn name_of_peer(&self, note: &Note, cx: &Context<Self>) -> String {
        let peer = note.peer(self.host.me(cx));
        peer.map_or_else(String::new, |id| self.host.name_of(id, cx))
    }

    fn people_now(&self, cx: &Context<Self>) -> Vec<(String, String)> {
        let me = self.host.me(cx);
        let mut ids: Vec<&str> = self
            .hub
            .notes()
            .iter()
            .filter_map(|it| it.peer(me))
            .collect();
        // Whoever was chosen stays there with none of their notes loaded.
        let chosen = self.person.read(cx).value();
        ids.extend((!chosen.is_empty()).then_some(chosen));
        ids.sort_unstable();
        ids.dedup();
        let named = ids
            .into_iter()
            .map(|id| (id.to_owned(), self.host.name_of(id, cx)));
        let mut people: Vec<_> = named.collect();
        people.sort_by_cached_key(|(_, name)| fold(name));
        people
    }

    /// The notes of the person chosen, or of everyone.
    fn of_person(&self, cx: &Context<Self>) -> Vec<&Note> {
        let (me, person) = (self.host.me(cx), self.person.read(cx).value());
        let theirs = |note: &&Note| person.is_empty() || note.peer(me) == Some(person);
        self.hub.notes().iter().filter(theirs).collect()
    }

    /// The notes changed: also what was read of them.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.briefs.clear();
        self.settle(cx);
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let people = self.people_now(cx);
        if people != self.people {
            let named = people.iter();
            let named = named.map(|(id, name)| (id.clone(), SharedString::from(name.clone())));
            let options: Vec<_> = std::iter::once(everyone()).chain(named).collect();
            self.person
                .update(cx, |person, cx| person.set_options(options, cx));
            self.people = people;
        }
        let rows = self.rows_now(cx);
        self.put(rows);
        cx.notify();
    }

    fn rows_now(&self, cx: &Context<Self>) -> Vec<Row> {
        let (notes, stage) = (self.hub.notes(), self.hub.stage());
        let mut rows = Vec::new();
        if self.has_filters() {
            rows.push(Row::Filters);
        }
        let unsorted = notes.iter().filter(|it| it.notes.is_unsorted()).count();
        if unsorted > 0 {
            rows.push(Row::Unsorted(unsorted));
        }
        if self.hub.topic().is_some() {
            rows.push(Row::Topic);
        }
        let mut shown = self.of_person(cx);
        if self.filter.is_on() {
            shown.retain(|note| {
                let peer = self.name_of_peer(note, cx);
                self.filter.passes(&note.notes, &peer)
            });
            rows.push(Row::Matching(shown.len()));
        }
        match stage {
            Stage::Loading if notes.is_empty() => rows.push(Row::Loading),
            Stage::Failed => rows.push(Row::Failed),
            Stage::Ready if notes.is_empty() => rows.push(Row::Empty),
            _ => {}
        }
        let today = when::day_of(now_ms());
        // Where the heading of the last ones is.
        let mut heading = None;
        for note in &shown {
            let day = date_group(when::day_of(note.created_at), today);
            match heading.and_then(|at: usize| rows.get_mut(at)) {
                Some(Row::Day(label, count)) if *label == day => *count += 1,
                _ => {
                    heading = Some(rows.len());
                    rows.push(Row::Day(day, 1));
                }
            }
            rows.push(Row::Note(note.key()));
        }
        if stage == Stage::Ready {
            if shown.is_empty() && !notes.is_empty() {
                rows.push(Row::Nothing);
            }
            if self.hub.has_more() {
                rows.push(Row::More);
            }
            if self.hub.error().is_some() {
                rows.push(Row::Error);
            }
        }
        rows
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

    fn has_filters(&self) -> bool {
        !self.hub.notes().is_empty() || self.hub.topic().is_some()
    }

    // --- What is chosen ----------------------------------------------------------------------

    /// The meetings of one topic, all of them; the same one again, or none: every meeting.
    fn pick_topic(&mut self, topic: Option<String>, cx: &mut Context<Self>) {
        self.open = None;
        let current = self.hub.topic().map(fold);
        let topic = topic.filter(|topic| Some(fold(topic)) != current);
        match self.hub.show(topic) {
            true => self.load(cx),
            false => cx.notify(),
        }
    }

    fn pick_category(&mut self, filed: Filed, cx: &mut Context<Self>) {
        self.filter.filed = filed;
        self.filter.tag.clear();
        self.settle(cx);
    }

    fn pick_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        self.filter.tag = tag;
        self.settle(cx);
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query
            .update(cx, |query, cx| query.set_value("", window, cx));
        self.filter = Filter::default();
        self.settle(cx);
    }

    fn show(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.hub.note(key).cloned() else {
            return;
        };
        let host = self.host.clone();
        let panel = cx.new(|cx| NotePanel::new(host, note, window, cx));
        let _events = [
            cx.subscribe(&panel, |this, _, event: &AppEvent, cx| match event {
                AppEvent::Close => {
                    this.open = None;
                    cx.notify();
                }
                event => cx.emit(event.clone()),
            }),
            cx.subscribe(&panel, |this, _, event: &NoteChanged, cx| {
                let (note, notes) = (&event.0, event.0.notes.clone());
                let heard = this.hub.changed(&note.channel_id, &note.sk, notes);
                this.follow(heard, cx);
            }),
        ];
        self.open = Some(Open { panel, _events });
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------------

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let wide = is_wide(window);
        let centred = |text: String| {
            kit::muted(text)
                .pt(px(40.))
                .text_center()
                .into_any_element()
        };
        let content = match row {
            Row::Filters if wide => div().into_any_element(),
            Row::Filters => self.filters(false, cx).pt_4().into_any_element(),
            Row::Unsorted(count) => self.unsorted(count, cx),
            Row::Topic => self.topic_shown(cx),
            Row::Matching(count) => self.matching(count, cx),
            Row::Loading => div().h(px(240.)).child(kit::loading()).into_any_element(),
            Row::Failed => self.failed(cx),
            Row::Empty => match self.hub.topic() {
                Some(topic) => centred(format!("No meetings filed under {topic}.")),
                None => div()
                    .h(px(340.))
                    .child(kit::empty(
                        Icon::Sparkles,
                        "No AI notes yet",
                        "Turn on ✨ AI notes during a call in a direct message. When the call \
                         ends, its summary and action items appear here and in the conversation.",
                    ))
                    .into_any_element(),
            },
            Row::Day(label, count) => day(&label, count).into_any_element(),
            Row::Note(key) => match self.hub.note(&key).cloned() {
                Some(note) => self.card(&note, wide, cx),
                None => div().into_any_element(),
            },
            Row::Nothing => {
                let person = self.person.read(cx).value().to_owned();
                centred(match (self.filter.is_on(), person.is_empty()) {
                    (true, _) => {
                        "No notes loaded so far match. Older ones load as you scroll.".into()
                    }
                    (_, false) => {
                        let name = self.host.name_of(&person, cx);
                        format!("No notes with {name} loaded yet.")
                    }
                    _ => "No notes.".into(),
                })
            }
            Row::More => self.more(cx),
            Row::Error => {
                let error = self.hub.error().unwrap_or_default().to_owned();
                div()
                    .pt_3()
                    .text_center()
                    .text_color(color(theme::DANGER))
                    .child(error)
                    .into_any_element()
            }
        };
        let last = ix + 1 == self.rows.len();
        div()
            .w_full()
            .px_6()
            .pb(px(if last { 40. } else { 0. }))
            .child(content)
            .into_any_element()
    }

    fn unsorted(&self, count: usize, cx: &Context<Self>) -> AnyElement {
        let text = match count {
            1 => "1 note is missing its title or category.".to_owned(),
            count => format!("{count} notes are missing their title or category."),
        };
        let label = match self.sorting {
            true => "Organizing…",
            false => "Organize",
        };
        let sort = button("organize", Icon::Refresh, label)
            .on_click(cx.listener(|this, _, _, cx| this.sort(cx)));
        div()
            .pt_4()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(tint(theme::PRIMARY, 0.25))
                    .bg(tint(theme::PRIMARY, 0.06))
                    .child(icon(Icon::Sparkles, 15.).text_color(color(theme::ACCENT)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .child(format!("{text} AI can fill them in from each summary.")),
                    )
                    .child(kit::off_if(self.sorting, sort)),
            )
            .into_any_element()
    }

    fn topic_shown(&self, cx: &Context<Self>) -> AnyElement {
        let topic = self.hub.topic().unwrap_or_default().to_owned();
        let count = self.hub.notes().len();
        let count = match (self.hub.stage(), self.hub.has_more(), count) {
            (Stage::Ready, true, count) => format!("{count}+ meetings"),
            (Stage::Ready, false, 1) => "1 meeting".into(),
            (Stage::Ready, false, count) => format!("{count} meetings"),
            _ => String::new(),
        };
        div()
            .pt_4()
            .flex()
            .items_center()
            .gap_2()
            .child(icon(Icon::Folder, 14.).text_color(color(theme::ACCENT)))
            .child(kit::strong(topic))
            .child(small(count))
            .child(
                undo("all-meetings", "All meetings")
                    .on_click(cx.listener(|this, _, _, cx| this.pick_topic(None, cx))),
            )
            .into_any_element()
    }

    fn matching(&self, count: usize, cx: &Context<Self>) -> AnyElement {
        let text = match count {
            1 => "1 note match".to_owned(),
            count => format!("{count} notes match"),
        };
        div()
            .pt_4()
            .flex()
            .items_center()
            .gap_2()
            .child(small(text))
            .child(
                undo("clear-filters", "Clear filters")
                    .on_click(cx.listener(|this, _, window, cx| this.clear_filters(window, cx))),
            )
            .into_any_element()
    }

    fn failed(&self, cx: &Context<Self>) -> AnyElement {
        let error = self.hub.error().unwrap_or("Couldn't load the notes.");
        div()
            .pt(px(40.))
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(error.to_owned())
            .child(
                kit::primary("load-again", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
            .into_any_element()
    }

    /// The older ones are asked for as soon as this is about to be seen, unless they have just
    /// been refused.
    fn more(&self, cx: &mut Context<Self>) -> AnyElement {
        let loading = self.hub.is_loading_more();
        if !loading && self.hub.error().is_none() {
            let view = cx.weak_entity();
            // Not in the middle of drawing.
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| this.load_more(cx));
            });
        }
        let label = if loading {
            "Loading…"
        } else {
            "Load older notes"
        };
        let more = kit::quiet("older", label);
        div()
            .pt_6()
            .flex()
            .justify_center()
            .child(kit::off_if(
                loading,
                more.on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
            ))
            .into_any_element()
    }

    /// The heading of the notes that are seen, once it has scrolled away.
    fn day_above(&self) -> Option<Div> {
        let top = self.list.logical_scroll_top();
        let above = &self.rows[..self.rows.len().min(top.item_ix + 1)];
        let mut days = above.iter().enumerate().rev();
        let (at, label, count) = days.find_map(|(at, row)| match row {
            Row::Day(label, count) => Some((at, label, *count)),
            _ => None,
        })?;
        let gone = at < top.item_ix || top.offset_in_item > px(0.);
        gone.then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right(px(14.))
                .px_6()
                .bg(color(theme::BACKGROUND))
                .child(day(label, count).pt_2())
        })
    }
}

fn everyone() -> (String, SharedString) {
    (String::new(), "Everyone".into())
}

fn day(label: &str, count: usize) -> Div {
    div()
        .pt_4()
        .pb_2()
        .flex()
        .items_baseline()
        .gap_2()
        .child(small(label.to_uppercase()).font_weight(FontWeight::SEMIBOLD))
        .child(small(count.to_string()).opacity(0.7))
}

/// Takes back something that was chosen.
fn undo(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(6.))
        .py(px(2.))
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::HOVER)))
        .child(icon(Icon::Close, 12.))
        .child(small(label))
}

impl Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = kit::header(Icon::Sparkles, "AI Notes");
        if self.is_guest(cx) {
            let text = kit::muted("AI Notes are for the MindfulTech team").p_6();
            return kit::page(header, text);
        }
        let choose = self.people.len() > 1 || !self.person.read(cx).value().is_empty();
        let header = header
            .children(choose.then(|| div().w(px(200.)).flex_none().child(self.person.clone())));
        let side = (self.has_filters() && is_wide(window)).then(|| {
            let filters = self.filters(true, cx).p_4();
            div()
                .w(px(264.))
                .h_full()
                .flex_none()
                .border_r_1()
                .border_color(color(theme::BORDER))
                .child(kit::scrolls("note-filters", &self.side, filters))
        });
        let rows = list(self.list.clone(), cx.processor(Self::row)).size_full();
        let body = div().size_full().flex().children(side).child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(rows)
                .children(self.day_above())
                .child(Scrollbar::vertical(&self.list)),
        );
        let open = self.open.as_ref();
        let open = open.map(|open| kit::over(open.panel.clone(), window));
        kit::page(header, body).children(open)
    }
}
