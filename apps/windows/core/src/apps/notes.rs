//! AI Notes: what the AI wrote of each call of a direct message, and its action items on their
//! way to a board. The shapes and rules of packages/shared/src/callNotes.ts and actionItems.ts,
//! and what the web keeps in store/notesHub.ts, lib/notesFilters.ts and lib/notesBoard.ts.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use time::{Date, Month, Weekday};

use super::insights::day_label;
use super::tasks::{Board, MAX_DESCRIPTION, MAX_TITLE};
use crate::api::{Api, ApiError, normalize_for_search};
use crate::model::{
    Attachment, Channel, ChannelType, Message, ServerEvent, UserProfile, dm_peer, readable,
};

/// Tasks that one card may become at once.
pub const MAX_TASKS: usize = 25;
pub const MAX_TOPIC: usize = 40;
pub const MAX_QUESTION: usize = 1000;
/// Of one person about one call.
pub const MAX_QUESTIONS: usize = 30;
/// Of the AI's tags, the most used ones that are offered.
const MAX_TAGS: usize = 12;
/// The kinds of meeting that are offered first.
const TOPICS: [&str; 6] = [
    "Daily Sync",
    "Client Call",
    "Planning",
    "Retro",
    "1:1",
    "Demo",
];
const MINUTE: i64 = 60_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Pending,
    Ready,
    Failed,
}

/// What a call was about, by the AI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Client,
    Project,
    Planning,
    Sales,
    Support,
    Technical,
    Team,
    Other,
}

impl Category {
    pub const ALL: [Self; 8] = [
        Self::Client,
        Self::Project,
        Self::Planning,
        Self::Sales,
        Self::Support,
        Self::Technical,
        Self::Team,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Client => "Client",
            Self::Project => "Project",
            Self::Planning => "Planning",
            Self::Sales => "Sales",
            Self::Support => "Support",
            Self::Technical => "Technical",
            Self::Team => "Team",
            Self::Other => "Other",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Client => {
                "a meeting with or about a client: requirements, feedback, demos, deliveries"
            }
            Self::Project => {
                "progress on a project the team is building: status, blockers, next steps"
            }
            Self::Planning => "planning and priorities: roadmaps, estimates, scheduling, scope",
            Self::Sales => "a prospect, a proposal, pricing or a negotiation",
            Self::Support => "an incident, a bug report or helping someone use a product",
            Self::Technical => "architecture, code, infrastructure or tooling decisions",
            Self::Team => "the team itself: hiring, onboarding, process, one-on-ones, admin",
            Self::Other => "anything else",
        }
    }
}

/// Where the action items went.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SentToBoard {
    pub board_id: String,
    /// As it was called then.
    pub board_name: String,
    pub count: u32,
    pub by: String,
    pub at: i64,
}

/// The recording of a call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Audio {
    pub key: String,
    pub content_type: String,
    pub size: u64,
    pub duration_ms: u64,
}

/// What a card has of a call: `aiNotes` of a message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CallNotes {
    pub call_id: String,
    #[serde(deserialize_with = "or_default")]
    pub status: State,
    /// Markdown; empty until it is ready.
    pub summary: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub participants: Vec<String>,
    /// Why it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(
        deserialize_with = "or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub sent_to_board: Option<SentToBoard>,
    /// The cards of before there were categories have neither this nor a title.
    #[serde(
        deserialize_with = "or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub category: Option<Category>,
    /// The AI's tags: what was talked about.
    #[serde(rename = "topics", skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The kind of meeting it was, chosen by whoever was in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Its minutes and its transcript are kept apart: [`Detail`].
    pub details: bool,
    #[serde(
        deserialize_with = "or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio: Option<Audio>,
}

/// A value this app doesn't know yet is as good as none: the notes are still notes.
fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    from: D,
) -> Result<T, D::Error> {
    let value = Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

impl CallNotes {
    /// How long the call was: `12:34`, `1:02:03`.
    pub fn length(&self) -> String {
        let seconds = ((self.ended_at - self.started_at).max(0) + 500) / 1000;
        let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
        match hours {
            0 => format!("{minutes:02}:{seconds:02}"),
            _ => format!("{hours}:{minutes:02}:{seconds:02}"),
        }
    }

    /// Not written by then, they are presumed lost: five minutes after the call and a tenth of
    /// what it lasted, sixteen at most.
    pub fn late_at(&self) -> i64 {
        let lasted = (self.ended_at - self.started_at).max(0);
        self.ended_at + (5 * MINUTE + lasted / 10).min(16 * MINUTE)
    }

    pub fn is_late(&self, now: i64) -> bool {
        self.status == State::Pending && now > self.late_at()
    }

    /// Ready, and without a category or a title: "Organize" gives it both.
    pub fn is_unsorted(&self) -> bool {
        let titled = self.title.as_ref().is_some_and(|title| !title.is_empty());
        self.status == State::Ready && (self.category.is_none() || !titled)
    }

    /// The recording as a file of the chat, to hear it and to save it.
    pub fn recording(&self) -> Option<Attachment> {
        let audio = self.audio.as_ref()?;
        Some(Attachment {
            key: audio.key.clone(),
            name: "Call recording".into(),
            size: audio.size,
            content_type: audio.content_type.clone(),
            duration_ms: Some(audio.duration_ms),
            ..Attachment::default()
        })
    }
}

/// How the file of a recording ends, by its type.
pub fn audio_extension(content_type: &str) -> &'static str {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    match kind.to_ascii_lowercase().as_str() {
        "audio/mp4" | "audio/x-m4a" | "audio/aac" => "m4a",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        _ => "webm",
    }
}

/// The card of a call's notes, and where it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub channel_id: String,
    pub sk: String,
    pub user_id: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(rename = "aiNotes")]
    pub notes: CallNotes,
}

impl Note {
    /// `None`: that message isn't one.
    pub fn of(message: &Message) -> Option<Self> {
        serde_json::from_value(serde_json::to_value(message).ok()?).ok()
    }

    /// Tells it apart from the others.
    pub fn key(&self) -> String {
        format!("{}|{}", self.channel_id, self.sk)
    }

    pub fn is_at(&self, channel_id: &str, sk: &str) -> bool {
        self.channel_id == channel_id && self.sk == sk
    }

    /// Who the call was with.
    pub fn peer(&self, me: &str) -> Option<&str> {
        let others = || self.notes.participants.iter().find(|id| *id != me);
        dm_peer(&self.channel_id, me).or_else(|| others().map(String::as_str))
    }

    /// The AI's title, or its first tag, or who the call was with.
    pub fn title(&self, peer: &str) -> String {
        let title = self.notes.title.as_ref().filter(|it| !it.is_empty());
        match title.or_else(|| self.notes.tags.first()) {
            Some(title) => title.clone(),
            None if peer.is_empty() => "Call".into(),
            None => format!("Call with {peer}"),
        }
    }
}

/// A kind of meeting, and how many of one's notes are filed under it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TopicCount {
    pub topic: String,
    #[serde(default)]
    pub count: u32,
}

/// The same topic however it is written: without case, accents or extra spaces.
pub fn fold(text: &str) -> String {
    let flat = normalize_for_search(text);
    flat.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What is offered to file a meeting under: the usual kinds, and one's own, each once.
pub fn topic_options(mine: &[TopicCount]) -> Vec<String> {
    let usual = TOPICS.into_iter().map(str::to_owned);
    let own = mine.iter().map(|it| it.topic.clone());
    let mut seen = HashSet::new();
    usual
        .chain(own)
        .filter(|topic| seen.insert(fold(topic)))
        .collect()
}

/// A question about a call, and what the AI answered from its minutes. Only for who asked.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub question: String,
    pub answer: String,
    #[serde(default)]
    pub asked_at: i64,
}

/// All there is of a call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Detail {
    /// `[mm:ss] Name: text`, a line for each phrase.
    pub raw_transcript: String,
    /// The minutes. `None`: they weren't written.
    pub polished_text: Option<String>,
    /// The oldest first.
    #[serde(deserialize_with = "readable")]
    pub questions: Vec<Question>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotesPage {
    /// The newest first.
    #[serde(deserialize_with = "readable")]
    pub notes: Vec<Note>,
    /// `None`: there are no more.
    pub next_cursor: Option<String>,
}

/// How a round of filing the old notes went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Sorted {
    pub classified: u32,
    pub remaining: u32,
}

// --- What is looked for --------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filed {
    #[default]
    Anywhere,
    /// Without a category yet.
    Nowhere,
    In(Category),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub filed: Filed,
    /// One of the AI's; empty: any.
    pub tag: String,
    /// Words of the summary, the tags or the other person's name.
    pub query: String,
}

impl Filter {
    pub fn is_on(&self) -> bool {
        self.filed != Filed::Anywhere || !self.tag.is_empty() || !self.query.trim().is_empty()
    }

    pub fn passes(&self, notes: &CallNotes, peer: &str) -> bool {
        let filed = match self.filed {
            Filed::Anywhere => true,
            Filed::Nowhere => notes.category.is_none(),
            Filed::In(category) => notes.category == Some(category),
        };
        let tag = fold(&self.tag);
        if !filed || !tag.is_empty() && !notes.tags.iter().any(|it| fold(it) == tag) {
            return false;
        }
        let asked = fold(&self.query);
        if asked.is_empty() {
            return true;
        }
        let text = fold(&format!(
            "{} {} {peer}",
            notes.summary,
            notes.tags.join(" ")
        ));
        asked.split(' ').all(|word| text.contains(word))
    }
}

/// How many there are of each category, of those with any.
pub fn category_counts(notes: &[&Note]) -> Vec<(Category, usize)> {
    let of = |category| {
        let same = |note: &&&Note| note.notes.category == Some(category);
        notes.iter().filter(same).count()
    };
    let counts = Category::ALL.map(|category| (category, of(category)));
    counts.into_iter().filter(|(_, count)| *count > 0).collect()
}

/// The tags used the most, as they were first written.
pub fn top_tags(notes: &[&Note]) -> Vec<(String, usize)> {
    let mut tags: Vec<(String, String, usize)> = Vec::new();
    for note in notes {
        let mut seen = HashSet::new();
        for tag in &note.notes.tags {
            let key = fold(tag);
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            match tags.iter_mut().find(|(known, ..)| *known == key) {
                Some((.., count)) => *count += 1,
                None => tags.push((key, tag.clone(), 1)),
            }
        }
    }
    tags.sort_by(|(a, _, one), (b, _, other)| other.cmp(one).then_with(|| a.cmp(b)));
    tags.truncate(MAX_TAGS);
    tags.into_iter()
        .map(|(_, tag, count)| (tag, count))
        .collect()
}

/// The first paragraph of a summary, in plain text: until a heading or a list.
pub fn preview(summary: &str) -> String {
    let mut lines = Vec::new();
    for line in summary.lines().map(str::trim) {
        let heading = heading_of(line).is_some_and(|it| it.level < LOOSE);
        match (line.is_empty() || heading, lines.is_empty()) {
            // A "Summary" above it.
            (true, true) => {}
            (true, false) => break,
            (false, _) if list_item(line).is_some() => break,
            (false, _) => lines.push(line),
        }
    }
    let text = lines.join(" ").replace("**", "").replace("__", "");
    let text = text.replace('`', "");
    let text = LINK.replace_all(&text, "$1");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The bullets that models like (`•`, `–`), as Markdown knows them.
pub fn as_markdown(text: &str) -> String {
    let lines = text.lines().map(|line| {
        let body = line.trim_start();
        let odd = body.strip_prefix(['•', '●', '◦', '▪', '‣', '–']);
        match odd.filter(|rest| rest.starts_with(char::is_whitespace)) {
            Some(rest) => format!("{}-{rest}", &line[..line.len() - body.len()]),
            None => line.to_owned(),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The heading of a meeting's day: `Hoy`, `Ayer`, `Esta semana` (from Monday), and then its
/// month: `Octubre 2026`.
pub fn date_group(day: Date, today: Date) -> String {
    let this_week = i64::from(today.weekday().number_days_from_monday());
    match (today - day).whole_days() {
        ..=0 => "Hoy".into(),
        1 => "Ayer".into(),
        ago if ago <= this_week => "Esta semana".into(),
        _ => {
            let month = match day.month() {
                Month::January => "Enero",
                Month::February => "Febrero",
                Month::March => "Marzo",
                Month::April => "Abril",
                Month::May => "Mayo",
                Month::June => "Junio",
                Month::July => "Julio",
                Month::August => "Agosto",
                Month::September => "Septiembre",
                Month::October => "Octubre",
                Month::November => "Noviembre",
                Month::December => "Diciembre",
            };
            format!("{month} {}", day.year())
        }
    }
}

/// When a meeting was, for its card: `10:00` today and yesterday, `lun 2 nov · 10:00` before.
pub fn moment(day: Date, time: &str, today: Date) -> String {
    if (today - day).whole_days() <= 1 {
        return time.to_owned();
    }
    let weekday = match day.weekday() {
        Weekday::Monday => "lun",
        Weekday::Tuesday => "mar",
        Weekday::Wednesday => "mié",
        Weekday::Thursday => "jue",
        Weekday::Friday => "vie",
        Weekday::Saturday => "sáb",
        Weekday::Sunday => "dom",
    };
    format!("{weekday} {} · {time}", day_label(day))
}

// --- What is on screen ---------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Loading,
    Ready,
    Failed,
}

/// Some notes asked for: where from, and of which topic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub cursor: Option<String>,
    pub topic: Option<String>,
    /// To see what happened while nothing was heard: what there is stays meanwhile.
    again: bool,
    turn: u64,
}

/// What an event did to the notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    Nothing,
    Changed,
    /// One went to another topic: how many each has changed too.
    Refiled,
}

/// The notes of this person's calls, a page at a time.
#[derive(Debug, Default)]
pub struct Hub {
    /// The newest first.
    notes: Vec<Note>,
    cursor: Option<String>,
    /// Only the meetings of this one. The server knows them all, not only the ones here.
    topic: Option<String>,
    pub topics: Vec<TopicCount>,
    stage: Stage,
    loading_more: bool,
    error: Option<String>,
    /// An answer to what was asked before this is late.
    turn: u64,
}

impl Hub {
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    pub fn note(&self, key: &str) -> Option<&Note> {
        let (channel_id, sk) = key.split_once('|')?;
        self.notes.iter().find(|note| note.is_at(channel_id, sk))
    }

    pub fn topic(&self) -> Option<&str> {
        self.topic.as_deref()
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn has_more(&self) -> bool {
        self.cursor.is_some()
    }

    pub fn is_loading_more(&self) -> bool {
        self.loading_more
    }

    fn asks(&mut self, cursor: Option<String>, again: bool) -> Asked {
        self.error = None;
        Asked {
            cursor,
            topic: self.topic.clone(),
            again,
            turn: self.turn,
        }
    }

    /// The first page, or once more after it failed.
    pub fn load(&mut self) -> Asked {
        self.turn += 1;
        self.stage = Stage::Loading;
        self.loading_more = false;
        self.asks(None, false)
    }

    /// The first page again, for what wasn't heard.
    pub fn refresh(&mut self) -> Asked {
        if self.stage != Stage::Ready {
            return self.load();
        }
        self.turn += 1;
        self.loading_more = false;
        self.asks(None, true)
    }

    /// `None`: there are no more, or they are on their way.
    pub fn load_more(&mut self) -> Option<Asked> {
        if self.loading_more || self.stage != Stage::Ready {
            return None;
        }
        let cursor = self.cursor.clone()?;
        self.loading_more = true;
        Some(self.asks(Some(cursor), false))
    }

    /// Only one topic's, or all of them. False: they are what is shown.
    pub fn show(&mut self, topic: Option<String>) -> bool {
        let same = topic.as_deref().map(fold) == self.topic.as_deref().map(fold);
        if !same {
            self.topic = topic;
            self.notes.clear();
            self.cursor = None;
        }
        !same
    }

    /// False: it was late.
    pub fn answered(&mut self, asked: &Asked, answer: Result<NotesPage, String>) -> bool {
        if asked.turn != self.turn {
            return false;
        }
        self.loading_more = false;
        match answer {
            Ok(page) => {
                self.stage = Stage::Ready;
                match (&asked.cursor, asked.again) {
                    (Some(_), _) => self.add_older(page),
                    (None, true) => self.renew(page),
                    (None, false) => (self.notes, self.cursor) = (page.notes, page.next_cursor),
                }
            }
            Err(error) => {
                if asked.cursor.is_none() && !asked.again {
                    self.stage = Stage::Failed;
                }
                self.error = Some(error);
            }
        }
        true
    }

    fn add_older(&mut self, page: NotesPage) {
        self.cursor = page.next_cursor;
        for note in page.notes {
            if !self
                .notes
                .iter()
                .any(|it| it.is_at(&note.channel_id, &note.sk))
            {
                self.notes.push(note);
            }
        }
    }

    /// The first page takes the place of what it covers; the older ones stay, unless more came
    /// than it brings.
    fn renew(&mut self, page: NotesPage) {
        let oldest = page.notes.last().map(|note| note.sk.clone());
        let known = |sk: &String| self.notes.iter().any(|note| note.sk == *sk);
        match oldest.filter(|sk| page.next_cursor.is_some() && known(sk)) {
            Some(oldest) => {
                self.notes.retain(|note| note.sk < oldest);
                self.notes.splice(0..0, page.notes);
            }
            None => (self.notes, self.cursor) = (page.notes, page.next_cursor),
        }
    }

    /// An event of [`heard_in`].
    pub fn hear(&mut self, kind: &str, event: &Value) -> Heard {
        match News::read(kind, event) {
            Some(News::Posted(note)) => self.posted(*note),
            Some(News::Changed(channel_id, sk, notes)) => self.changed(&channel_id, &sk, *notes),
            Some(News::Gone(channel_id, sk)) => {
                let before = self.notes.len();
                self.notes.retain(|note| !note.is_at(&channel_id, &sk));
                match self.notes.len() == before {
                    true => Heard::Nothing,
                    false => Heard::Changed,
                }
            }
            None => Heard::Nothing,
        }
    }

    fn posted(&mut self, note: Note) -> Heard {
        let topic = self.topic.as_deref().map(fold);
        let elsewhere = topic.is_some_and(|topic| {
            let its = note.notes.topic.as_deref().unwrap_or_default();
            fold(its) != topic
        });
        // Not loaded yet: it will come with the page.
        if self.stage != Stage::Ready || elsewhere {
            return Heard::Nothing;
        }
        self.notes
            .retain(|it| !it.is_at(&note.channel_id, &note.sk));
        self.notes.push(note);
        // `<milliseconds>#<ulid>`: they are in order as text.
        self.notes.sort_by(|a, b| b.sk.cmp(&a.sk));
        Heard::Changed
    }

    /// The card as it is now.
    pub fn changed(&mut self, channel_id: &str, sk: &str, notes: CallNotes) -> Heard {
        let there = |it: &&mut Note| it.is_at(channel_id, sk);
        let Some(note) = self.notes.iter_mut().find(there) else {
            return Heard::Nothing;
        };
        if note.notes == notes {
            return Heard::Nothing;
        }
        let refiled = note.notes.topic != notes.topic;
        note.notes = notes;
        match refiled {
            true => Heard::Refiled,
            false => Heard::Changed,
        }
    }
}

/// What the server says of a card.
pub enum News {
    Posted(Box<Note>),
    /// Conversation, key and what it says now.
    Changed(String, String, Box<CallNotes>),
    Gone(String, String),
}

impl News {
    /// From an event of [`heard_in`]. `None`: it isn't about notes.
    pub fn read(kind: &str, event: &Value) -> Option<Self> {
        let text = |name: &str| event[name].as_str().unwrap_or_default().to_owned();
        match kind {
            "message.new" => {
                let note = Note::deserialize(&event["message"]).ok()?;
                Some(Self::Posted(Box::new(note)))
            }
            "message.updated" if event["deletedAt"].is_null() => {
                let notes = CallNotes::deserialize(&event["aiNotes"]).ok()?;
                let whole = !notes.call_id.is_empty();
                whole.then(|| Self::Changed(text("channelId"), text("sk"), Box::new(notes)))
            }
            "message.updated" | "message.deleted" => {
                Some(Self::Gone(text("channelId"), text("sk")))
            }
            _ => None,
        }
    }
}

/// What an event of the chat's says of a card of notes, as the apps hear theirs: its type and
/// all of it. `None`: nothing.
pub fn heard_in(event: &ServerEvent) -> Option<(&'static str, Value)> {
    match event {
        ServerEvent::MessageNew { message, .. } if message.ai_notes.is_some() => {
            Some(("message.new", json!({ "message": message })))
        }
        ServerEvent::MessageUpdated {
            channel_id,
            sk,
            deleted_at,
            ai_notes,
            ..
        } if ai_notes.is_some() || deleted_at.is_some() => Some((
            "message.updated",
            json!({ "channelId": channel_id, "sk": sk, "deletedAt": deleted_at,
                "aiNotes": ai_notes }),
        )),
        ServerEvent::MessageDeleted { channel_id, sk } => Some((
            "message.deleted",
            json!({ "channelId": channel_id, "sk": sk }),
        )),
        _ => None,
    }
}

// --- The action items ----------------------------------------------------------------------

// The AI is asked for "a bulleted list of Action Items" and writes in the language of the call:
// the section is headed "Action Items", "Next steps", "Tareas"… as `##`, in bold or `Label:`.

/// What opens a section of action items, without accents or marks. It may go on after it.
const ACTIONS: &[&str] = &[
    "action items",
    "action item",
    "action points",
    "actions",
    "next steps",
    "next actions",
    "to do",
    "to dos",
    "todo",
    "todos",
    "tasks",
    "follow ups",
    "follow up",
    "assigned tasks",
    "deliverables",
    "tareas",
    "acciones",
    "elementos de accion",
    "puntos de accion",
    "items de accion",
    "proximos pasos",
    "siguientes pasos",
    "pasos a seguir",
    "pendientes",
    "compromisos",
    "asignaciones",
    "seguimiento",
    "entregables",
];

/// The other sections. Any other bold line among the items is who does the next ones.
const OTHERS: &[&str] = &[
    "summary",
    "overview",
    "decisions",
    "key decisions",
    "key points",
    "highlights",
    "notes",
    "discussion",
    "topics",
    "open questions",
    "questions",
    "risks",
    "blockers",
    "next meeting",
    "participants",
    "attendees",
    "context",
    "conclusion",
    "conclusions",
    "resumen",
    "sumario",
    "decisiones",
    "acuerdos",
    "puntos clave",
    "notas",
    "discusion",
    "temas",
    "preguntas abiertas",
    "preguntas",
    "riesgos",
    "bloqueos",
    "proxima reunion",
    "participantes",
    "asistentes",
    "contexto",
    "conclusiones",
];

const BULLETS: [char; 9] = ['-', '*', '+', '•', '●', '◦', '▪', '‣', '–'];
/// The level of a heading in bold or with a colon: under any `#`.
const LOOSE: u8 = 7;

/// A name: one to three words of letters.
const NAME: &str = r"[\p{L}][\p{L}'.-]*(?:\s[\p{L}][\p{L}'.-]*){0,2}";

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"\[([^\]]+)\]\([^)]*\)"));

/// The marks of Markdown and HTML in a line, and what stays of each. Those of one character take
/// the one after them too: a second time, for the ones side by side.
static MARKS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    let stars = r"(^|[^\w*])\*([^\s*](?:[^*]*[^\s*])?)\*($|[^\w*])";
    let lines = r"(^|\W)_([^\s_](?:[^_]*[^\s_])?)_($|\W)";
    [
        (r"!\[([^\]]*)\]\([^)]*\)", "${1}"),
        (r"\[([^\]]+)\]\([^)]*\)", "${1}"),
        (r"`([^`]*)`", "${1}"),
        (r"\*\*(.+?)\*\*|__(.+?)__", "${1}${2}"),
        (stars, "${1}${2}${3}"),
        (stars, "${1}${2}${3}"),
        (lines, "${1}${2}${3}"),
        (lines, "${1}${2}${3}"),
        (r"~~(.+?)~~", "${1}"),
        (r"(?i)</?[a-z][^>]*>", ""),
    ]
    .into_iter()
    .map(|(pattern, stays)| (regex(pattern), stays))
    .collect()
});

/// How an item says whose it is, and which of its parts are the name and the rest.
static OWNED: LazyLock<[(Regex, usize, usize); 3]> = LazyLock::new(|| {
    [
        // **Ana**: call the bank
        (
            regex(&format!(
                r"^(?:\*\*|__)\s*@?({NAME})\s*:?\s*(?:\*\*|__)\s*[:–—-]?\s+(.+)$"
            )),
            1,
            2,
        ),
        // Ana: call the bank
        (regex(&format!(r"^@?({NAME})\s*:\s+(.+)$")), 1, 2),
        // Call the bank (owner: Ana)
        (
            regex(&format!(
                r"(?i)^(.+?)\s*[(\[]\s*(?:owner|assignee|assigned to|responsable|encargad[oa]|asignad[oa] a)?\s*:?\s*@?({NAME})\s*[)\]]\s*\.?$"
            )),
            2,
            1,
        ),
    ]
});
static DASHED: LazyLock<Regex> = LazyLock::new(|| regex(r"^(.+?)\s+[–—]\s+(.+)$"));
static ONLY_NAME: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^@?({NAME})\.?$")));

/// Something to do, as the AI wrote it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionItem {
    pub title: String,
    /// What was under it.
    pub details: Vec<String>,
    /// Whose it may be, the likeliest first.
    pub owners: Vec<OwnerHint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerHint {
    pub name: String,
    /// The item without the name.
    pub rest: String,
}

/// An action item as the task it will be.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub title: String,
    pub description: String,
    pub assignee_id: Option<String>,
}

/// Only letters and numbers, with a space between words.
fn label(text: &str) -> String {
    let flat = normalize_for_search(text);
    let words = flat.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

fn digits_of(text: &str) -> usize {
    text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len()
}

/// Whether `text` is one of `list`, or goes on after it: "2. Action Items (this week)".
fn opens(text: &str, list: &[&str]) -> bool {
    let text = text.trim_start();
    let digits = digits_of(text);
    let numbered = text[digits..].strip_prefix(['.', ')']);
    let numbered = numbered.filter(|rest| rest.starts_with(char::is_whitespace));
    let text = label(match numbered {
        Some(rest) if (1..=2).contains(&digits) => rest,
        _ => text,
    });
    let after = |heading: &&str| text.strip_prefix(*heading);
    let whole = |rest: &str| rest.is_empty() || rest.starts_with(' ');
    list.iter().filter_map(after).any(whole)
}

/// A line without Markdown: links keep their name.
fn plain(markdown: &str) -> String {
    let mut text = markdown.to_owned();
    for (mark, stays) in MARKS.iter() {
        text = mark.replace_all(&text, *stays).into_owned();
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Heading {
    level: u8,
    text: String,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// `## Tareas`, `**Tareas:**` or `Tareas:`.
fn heading_of(line: &str) -> Option<Heading> {
    let body = line.trim();
    let level = body.len() - body.trim_start_matches('#').len();
    let hashed = (1..=6).contains(&level) && body[level..].starts_with(char::is_whitespace);
    if indent(line) > 3 {
        return None;
    }
    let (level, text) = match hashed {
        true => (level as u8, body[level..].trim_end_matches('#').trim()),
        false => (LOOSE, bold_line(body).or_else(|| label_line(body))?),
    };
    Some(Heading {
        level,
        text: plain(text),
    })
}

/// A line that is all in bold, with a colon after it or not.
fn bold_line(body: &str) -> Option<&str> {
    let mark = ["**", "__"].into_iter().find(|it| body.starts_with(it))?;
    let rest = &body[mark.len()..];
    let rest = rest.strip_suffix(':').unwrap_or(rest).trim_end();
    rest.strip_suffix(mark).filter(|text| !text.is_empty())
}

/// A few words with a colon, and nothing after it.
fn label_line(body: &str) -> Option<&str> {
    let text = body.strip_suffix(':')?;
    let marked = text.starts_with(['-', '*', '+', '•', '#', '>', '`', '|']);
    let short = (1..60).contains(&text.chars().count());
    (short && !marked && !text.contains(':')).then_some(text)
}

/// How far in it is, and its text.
fn list_item(line: &str) -> Option<(usize, &str)> {
    let body = line.trim_start();
    let rest = match digits_of(body) {
        0 => body.strip_prefix(BULLETS)?,
        digits @ 1..=3 => body[digits..].strip_prefix(['.', ')'])?,
        _ => return None,
    };
    let spaced = rest.starts_with(char::is_whitespace);
    spaced.then(|| (indent(line), rest.trim_start()))
}

/// `---`, `* * *`
fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first @ ('-' | '*' | '_')) = marks.next() else {
        return false;
    };
    let rest: Vec<char> = marks.collect();
    indent(line) <= 3 && rest.len() >= 2 && rest.iter().all(|c| *c == first)
}

/// `[x] text`: whether it is done, and the text.
fn checkbox(text: &str) -> Option<(bool, &str)> {
    let boxes = [("[ ]", false), ("[x]", true), ("[X]", true)];
    let mut found = boxes
        .into_iter()
        .filter_map(|(mark, done)| Some((done, text.strip_prefix(mark)?)));
    let (done, rest) = found.next()?;
    let spaced = rest.starts_with(char::is_whitespace);
    spaced.then(|| (done, rest.trim_start()))
}

fn owners_of(raw: &str) -> Vec<OwnerHint> {
    let mut hints = Vec::new();
    let mut add = |name: &str, rest: &str| {
        let (name, rest) = (plain(name), plain(rest));
        let name = name.strip_prefix('@').unwrap_or(&name).to_owned();
        if !name.is_empty() && !rest.is_empty() {
            hints.push(OwnerHint { name, rest });
        }
    };
    for (pattern, name, rest) in OWNED.iter() {
        if let Some(found) = pattern.captures(raw) {
            add(&found[*name], &found[*rest]);
        }
    }
    // `task — Ana` or `Ana — task`: who is on the board says which.
    if let Some(found) = DASHED.captures(raw) {
        let (left, right) = (&found[1], &found[2]);
        if ONLY_NAME.is_match(&plain(right)) {
            add(right, left);
        }
        if ONLY_NAME.is_match(&plain(left)) {
            add(left, right);
        }
    }
    hints
}

/// `None`: it is empty, or done already.
fn item_of(raw: &str, group: Option<&str>) -> Option<ActionItem> {
    let text = match checkbox(raw) {
        Some((true, _)) => return None,
        Some((false, text)) => text,
        None => raw,
    };
    let title = plain(text);
    if title.is_empty() {
        return None;
    }
    let mut owners = owners_of(text);
    owners.extend(group.map(|name| OwnerHint {
        name: name.to_owned(),
        rest: title.clone(),
    }));
    Some(ActionItem {
        title,
        details: Vec::new(),
        owners,
    })
}

/// The items of the sections of a summary headed like "Action Items" or "Tareas". A section ends
/// at a heading of its level or above, at another section that is known, or at a rule; the
/// headings under it say who does what follows. Nothing outside of them is taken.
pub fn action_items(markdown: &str) -> Vec<ActionItem> {
    let mut items: Vec<ActionItem> = Vec::new();
    // The level of the section's heading, inside of one.
    let mut section = None;
    let mut group: Option<String> = None;
    let mut margin = None;
    // The last item takes what comes under it.
    let mut open = false;
    let mut right_under = false;
    let mut in_code = false;
    for line in markdown.lines() {
        let line = line.replace('\t', "    ");
        let body = line.trim_start();
        if body.starts_with("```") || body.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        if body.is_empty() {
            right_under = false;
            continue;
        }
        if is_rule(&line) {
            section = None;
            open = false;
            continue;
        }
        if let Some((indent, text)) = list_item(&line) {
            if section.is_none() {
                continue;
            }
            right_under = true;
            if margin.is_none_or(|margin| indent <= margin) {
                margin = Some(indent);
                let item = item_of(text, group.as_deref());
                open = item.is_some();
                items.extend(item);
            } else if open && let Some(item) = items.last_mut() {
                let detail = plain(checkbox(text).map_or(text, |(_, text)| text));
                item.details.extend((!detail.is_empty()).then_some(detail));
            }
            continue;
        }
        if let Some(heading) = heading_of(&line) {
            right_under = false;
            open = false;
            if opens(&heading.text, ACTIONS) {
                section = Some(heading.level);
                group = None;
                margin = None;
                continue;
            }
            let Some(level) = section else { continue };
            let person = label(&heading.text).split(' ').count() <= 3;
            let under = heading.level > level;
            let beside = heading.level == LOOSE && level == LOOSE && person;
            if opens(&heading.text, OTHERS) || !(under || beside) {
                section = None;
                continue;
            }
            let name = heading.text.strip_prefix('@').unwrap_or(&heading.text);
            group = (person && !name.is_empty()).then(|| name.to_owned());
            margin = None;
            continue;
        }
        if section.is_none() {
            continue;
        }
        // The rest of a long line; or something said after the list, which isn't an item.
        open &= right_under || line.starts_with(char::is_whitespace);
        if open && let Some(item) = items.last_mut() {
            let more = plain(&line);
            match item.details.last_mut() {
                Some(detail) => *detail = format!("{detail} {more}"),
                None => {
                    item.title = format!("{} {more}", item.title);
                    for owner in &mut item.owners {
                        owner.rest = format!("{} {more}", owner.rest);
                    }
                }
            }
        }
    }
    // The same one under two people is one task.
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(label(&item.title)));
    items
}

/// Who `name` is of `people`: by their whole name, the first one or their email's. `None` too if
/// it could be two of them.
fn owner_in<'a>(name: &str, people: &'a [UserProfile]) -> Option<&'a str> {
    let wanted = label(name);
    let is = |person: &&UserProfile| {
        let name = label(&person.display_name);
        let mailbox = label(person.email.split('@').next().unwrap_or_default());
        wanted == name || Some(wanted.as_str()) == name.split(' ').next() || wanted == mailbox
    };
    let mut found = people.iter().filter(is);
    let first = found.next().filter(|_| !wanted.is_empty())?;
    let only = found.all(|other| other.user_id == first.user_id);
    only.then_some(first.user_id.as_str())
}

/// The part of `text` that fits in `max`, counted as the server does.
pub fn cut(text: &str, max: usize) -> &str {
    let mut units = 0;
    let over = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > max
    });
    &text[..over.map_or(text.len(), |(at, _)| at)]
}

/// The same, at the end of a word and with "…".
fn clip(text: &str, max: usize) -> String {
    if cut(text, max).len() == text.len() {
        return text.to_owned();
    }
    let kept = cut(text, max - 1);
    let words = kept.rfind(' ').map(|at| &kept[..at]);
    // Unless it is one very long word.
    let words = words.filter(|words| words.len() * 10 > kept.len() * 6);
    format!("{}…", words.unwrap_or(kept).trim_end())
}

impl ActionItem {
    /// As a task for a board with these `people`: whoever it names does it, if they are there.
    pub fn draft(&self, people: &[UserProfile]) -> Draft {
        let owner = self.owners.iter().find_map(|hint| {
            let user_id = owner_in(&hint.name, people)?;
            Some((user_id.to_owned(), &hint.rest))
        });
        let (assignee_id, whole) = match owner {
            Some((user_id, rest)) => (Some(user_id), rest),
            None => (None, &self.title),
        };
        let title = clip(whole, MAX_TITLE);
        // In one line: a task's fields have no line breaks.
        let whole = (title != *whole).then_some(whole);
        let parts: Vec<&str> = whole
            .into_iter()
            .chain(&self.details)
            .map(String::as_str)
            .collect();
        Draft {
            title,
            description: clip(&parts.join(" · "), MAX_DESCRIPTION),
            assignee_id,
        }
    }
}

/// The board that is offered first: a project's that everyone in the call is in, or the one used
/// last, or the first.
pub fn preferred_board<'a>(
    boards: &[Board],
    channels: impl Iterator<Item = &'a Channel>,
    participants: &[String],
    last: Option<&str>,
) -> Option<String> {
    let mine = |id: &str| boards.iter().any(|board| board.board_id == id);
    let shared = channels.filter(|channel| {
        let all_in = || participants.iter().all(|id| channel.members.contains(id));
        channel.is_project
            && !channel.archived
            && channel.linked_board_id.as_deref().is_some_and(mine)
            && (channel.kind == ChannelType::Public || all_in())
    });
    let shared = shared.min_by(|a, b| {
        let order = |it: &Channel| (it.created_at, it.channel_id.clone());
        order(a).cmp(&order(b))
    });
    shared
        .and_then(|channel| channel.linked_board_id.clone())
        .or_else(|| last.filter(|id| mine(id)).map(str::to_owned))
        .or_else(|| boards.first().map(|board| board.board_id.clone()))
}

// --- The requests --------------------------------------------------------------------------

impl Api {
    pub async fn notes(&self, asked: &Asked) -> Result<NotesPage, ApiError> {
        let query = [
            ("cursor", asked.cursor.as_deref().unwrap_or_default()),
            ("topic", asked.topic.as_deref().unwrap_or_default()),
        ];
        self.call(Method::GET, &["notes"], &query, None).await
    }

    /// The topics of this person's meetings, the most used first.
    pub async fn note_topics(&self) -> Result<Vec<TopicCount>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            topics: Vec<TopicCount>,
        }
        let path = ["notes", "topics"];
        let answer: Answer = self.call(Method::GET, &path, &[], None).await?;
        Ok(answer.topics)
    }

    /// Files a few of the old notes; each one is then heard as a change.
    pub async fn sort_notes(&self) -> Result<Sorted, ApiError> {
        let path = ["notes", "classify"];
        self.call(Method::POST, &path, &[], None).await
    }

    /// For everyone in the call. `None`: under none.
    pub async fn file_note(&self, note: &Note, topic: Option<&str>) -> Result<CallNotes, ApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            ai_notes: CallNotes,
        }
        let path = ["notes", note.notes.call_id.as_str(), "topic"];
        let body = json!({ "channelId": note.channel_id, "sk": note.sk, "topic": topic });
        let answer: Answer = self.call(Method::PUT, &path, &[], Some(body)).await?;
        Ok(answer.ai_notes)
    }

    pub async fn note_detail(&self, call_id: &str) -> Result<Detail, ApiError> {
        self.call(Method::GET, &["notes", call_id], &[], None).await
    }

    pub async fn ask_note(&self, call_id: &str, question: &str) -> Result<Question, ApiError> {
        let path = ["notes", call_id, "ask"];
        let body = json!({ "question": question });
        self.call(Method::POST, &path, &[], Some(body)).await
    }

    /// Makes tasks of a card's action items, once and for all. What the card says then.
    pub async fn tasks_from_note(
        &self,
        board_id: &str,
        note: &Note,
        tasks: &[Draft],
    ) -> Result<CallNotes, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            notes: CallNotes,
        }
        let path = ["boards", board_id, "tasks", "from-notes"];
        let body = json!({ "channelId": note.channel_id, "sk": note.sk, "tasks": tasks });
        let answer: Answer = self.call(Method::POST, &path, &[], Some(body)).await?;
        Ok(answer.notes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(sk: &str, notes: Value) -> Note {
        let mut card = json!({ "callId": sk, "status": "ready", "startedAt": 0, "endedAt": 1,
            "participants": ["ana", "leo"] });
        for (field, value) in notes.as_object().unwrap() {
            card[field] = value.clone();
        }
        serde_json::from_value(
            json!({ "channelId": "dm_ana_leo", "sk": sk, "userId": "ana",
            "createdAt": 1, "aiNotes": card }),
        )
        .unwrap()
    }

    fn page(sks: &[&str], cursor: Option<&str>) -> NotesPage {
        NotesPage {
            notes: sks.iter().map(|sk| note(sk, json!({}))).collect(),
            next_cursor: cursor.map(str::to_owned),
        }
    }

    fn sks(hub: &Hub) -> Vec<&str> {
        hub.notes().iter().map(|note| note.sk.as_str()).collect()
    }

    fn titles(markdown: &str) -> Vec<String> {
        let items = action_items(markdown);
        items.into_iter().map(|item| item.title).collect()
    }

    fn person(user_id: &str, name: &str, email: &str) -> UserProfile {
        UserProfile {
            user_id: user_id.into(),
            email: email.into(),
            display_name: name.into(),
            role: Default::default(),
        }
    }

    #[test]
    fn notes_from_another_version_are_still_notes() {
        let odd = note(
            "1#a",
            json!({ "status": "thinking", "category": "gardening", "audio": 7, "details": true }),
        );
        assert_eq!(odd.notes.status, State::Pending);
        assert_eq!((odd.notes.category, odd.notes.audio.clone()), (None, None));
        assert!(odd.notes.details);
        assert_eq!(odd.peer("ana"), Some("leo"));
        assert_eq!(odd.title("Leo"), "Call with Leo");
        assert_eq!(note("1", json!({ "topics": ["AWS"] })).title("Leo"), "AWS");
    }

    #[test]
    fn how_long_a_call_was_and_how_long_to_wait() {
        let call = |ms: i64| CallNotes {
            ended_at: ms,
            ..CallNotes::default()
        };
        assert_eq!(call(754_400).length(), "12:34");
        assert_eq!(call(3_723_000).length(), "1:02:03");
        assert!(!call(MINUTE).is_late(6 * MINUTE + 6_000));
        assert!(call(MINUTE).is_late(6 * MINUTE + 6_001));
        // However long it was.
        assert_eq!(call(600 * MINUTE).late_at(), 616 * MINUTE);
    }

    #[test]
    fn notes_are_found_by_category_tag_and_words() {
        let all = [
            note(
                "a",
                json!({ "category": "client", "topics": ["Facturación", "Pagos"],
                    "summary": "Revisamos la factura de octubre." }),
            ),
            note(
                "b",
                json!({ "category": "client", "topics": ["facturacion"], "title": "Precios",
                    "summary": "Nuevo plan de precios." }),
            ),
            note("c", json!({ "category": "technical", "topics": ["AWS"] })),
            note("d", json!({ "status": "pending" })),
        ];
        let find = |filter: Filter, peer: &str| -> Vec<&str> {
            let found = all.iter().filter(|it| filter.passes(&it.notes, peer));
            found.map(|it| it.sk.as_str()).collect()
        };
        let filed = |filed| Filter {
            filed,
            ..Filter::default()
        };
        let words = |query: &str| Filter {
            query: query.into(),
            ..Filter::default()
        };
        assert_eq!(find(Filter::default(), ""), ["a", "b", "c", "d"]);
        assert_eq!(find(filed(Filed::In(Category::Client)), ""), ["a", "b"]);
        assert_eq!(find(filed(Filed::Nowhere), ""), ["d"]);
        let tag = Filter {
            tag: "FACTURACIÓN".into(),
            ..Filter::default()
        };
        assert_eq!(find(tag, ""), ["a", "b"]);
        assert_eq!(find(words("  pagos  octubre "), ""), ["a"]);
        assert_eq!(find(words("rené"), "René").len(), 4);

        let all: Vec<&Note> = all.iter().collect();
        assert_eq!(
            category_counts(&all),
            [(Category::Client, 2), (Category::Technical, 1)]
        );
        let tags = top_tags(&all);
        assert_eq!(tags[0], ("Facturación".to_owned(), 2));
        assert_eq!((tags[1].0.as_str(), tags[2].0.as_str()), ("AWS", "Pagos"));
        // Two without a title, though they have a category; the one being written, no.
        assert_eq!(all.iter().filter(|it| it.notes.is_unsorted()).count(), 2);
    }

    #[test]
    fn a_card_shows_the_first_paragraph() {
        let summary = "## Resumen\n\nCarlos y **René** revisaron [el repo](https://x.test).\n\
            Acordaron simplificar.\n\n## Action Items\n- **Carlos:** crear el repo";
        assert_eq!(
            preview(summary),
            "Carlos y René revisaron el repo. Acordaron simplificar."
        );
        assert_eq!(preview("Una línea.\n- un punto"), "Una línea.");
        assert_eq!(preview(""), "");
        assert_eq!(
            as_markdown("• uno\n  – dos\n–3 °C"),
            "- uno\n  - dos\n–3 °C"
        );
    }

    #[test]
    fn days_are_grouped_as_people_say_them() {
        let day = |text: &str| crate::dates::parse(text).unwrap();
        // A Thursday.
        let today = day("2026-11-05");
        for (date, group) in [
            ("2026-11-05", "Hoy"),
            ("2026-11-04", "Ayer"),
            ("2026-11-02", "Esta semana"),
            ("2026-11-01", "Noviembre 2026"),
            ("2025-12-31", "Diciembre 2025"),
        ] {
            assert_eq!(date_group(day(date), today), group, "{date}");
        }
        // On a Monday, Sunday is yesterday and not this week.
        assert_eq!(date_group(day("2026-11-01"), day("2026-11-02")), "Ayer");
        assert_eq!(moment(day("2026-11-04"), "10:00", today), "10:00");
        assert_eq!(
            moment(day("2026-11-02"), "10:00", today),
            "lun 2 nov · 10:00"
        );
    }

    #[test]
    fn pages_come_in_order_and_late_ones_are_ignored() {
        let mut hub = Hub::default();
        let first = hub.load();
        assert!(hub.answered(&first, Ok(page(&["3#c", "2#b"], Some("next")))));
        let more = hub.load_more().unwrap();
        assert_eq!(more.cursor.as_deref(), Some("next"));
        assert_eq!(hub.load_more(), None);
        assert!(hub.answered(&more, Ok(page(&["2#b", "1#a"], None))));
        assert_eq!(sks(&hub), ["3#c", "2#b", "1#a"]);
        assert_eq!(hub.load_more(), None);

        assert!(hub.show(Some("Planning".into())));
        assert!(!hub.show(Some("planning".into())));
        let late = hub.load();
        assert!(hub.show(Some("Retro".into())));
        let asked = hub.load();
        assert_eq!(asked.topic.as_deref(), Some("Retro"));
        assert!(!hub.answered(&late, Ok(page(&["9#z"], None))));
        assert!(hub.answered(&asked, Err("No.".into())));
        assert_eq!((hub.stage(), hub.error()), (Stage::Failed, Some("No.")));
    }

    #[test]
    fn after_a_cut_the_first_page_is_renewed() {
        let mut hub = Hub::default();
        let asked = hub.load();
        hub.answered(&asked, Ok(page(&["5#e", "4#d", "3#c", "1#a"], Some("old"))));
        // One came and another was deleted.
        let asked = hub.refresh();
        hub.answered(&asked, Ok(page(&["6#f", "5#e", "3#c"], Some("new"))));
        assert_eq!(sks(&hub), ["6#f", "5#e", "3#c", "1#a"]);
        assert_eq!(hub.load_more().unwrap().cursor.as_deref(), Some("old"));
        // So many that there would be a gap.
        let asked = hub.refresh();
        hub.answered(&asked, Ok(page(&["9#z", "8#y"], Some("gap"))));
        assert_eq!(sks(&hub), ["9#z", "8#y"]);
        // What there was stays if it can't be asked for.
        let asked = hub.refresh();
        hub.answered(&asked, Err("No.".into()));
        assert_eq!((hub.stage(), hub.notes().len()), (Stage::Ready, 2));
    }

    #[test]
    fn cards_are_posted_changed_and_deleted_live() {
        let mut hub = Hub::default();
        hub.show(Some("Planning".into()));
        let posted = |sk: &str, topic: &str| {
            json!({ "message": { "channelId": "dm_ana_leo", "sk": sk, "userId": "ana",
                "createdAt": 1, "aiNotes": { "callId": sk, "topic": topic } } })
        };
        let new = posted("4#d", "planning");
        // It will come with the page.
        assert_eq!(hub.hear("message.new", &new), Heard::Nothing);
        let asked = hub.load();
        hub.answered(&asked, Ok(page(&["5#e", "2#b"], None)));
        assert_eq!(hub.hear("message.new", &new), Heard::Changed);
        let other = posted("6#f", "Retro");
        assert_eq!(hub.hear("message.new", &other), Heard::Nothing);
        assert_eq!(sks(&hub), ["5#e", "4#d", "2#b"]);

        let changed = |more: Value| {
            let mut event = json!({ "channelId": "dm_ana_leo", "sk": "4#d", "deletedAt": null });
            event["aiNotes"] = more;
            event
        };
        let ready = changed(json!({ "callId": "4#d", "topic": "planning", "status": "ready" }));
        assert_eq!(hub.hear("message.updated", &ready), Heard::Changed);
        assert_eq!(hub.hear("message.updated", &ready), Heard::Nothing);
        let refiled = changed(json!({ "callId": "4#d", "topic": "Retro", "status": "ready" }));
        assert_eq!(hub.hear("message.updated", &refiled), Heard::Refiled);
        let gone = json!({ "channelId": "dm_ana_leo", "sk": "4#d" });
        assert_eq!(hub.hear("message.deleted", &gone), Heard::Changed);
        assert_eq!(sks(&hub), ["5#e", "2#b"]);
    }

    #[test]
    fn only_the_sections_of_things_to_do_are_read() {
        for heading in [
            "Action items (this week)",
            "2. Action Items",
            "✅ Next steps",
            "To-Do",
            "Follow-ups",
            "PRÓXIMOS PASOS",
            "Tareas pendientes",
            "📌 Pendientes",
        ] {
            assert!(opens(heading, ACTIONS), "{heading}");
        }
        for heading in ["Summary", "Taskforce update", "Acuerdos"] {
            assert!(!opens(heading, ACTIONS), "{heading}");
        }
        let summary = "## Summary\n\nAll good.\n- not a task\n\n## Action Items\n\n\
            - **Carlos**: send the notes\n- Ana: review the budget\n  - check *this* line\n\
            - Book the room\n\nA productive call.";
        let items = action_items(summary);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title, "Carlos: send the notes");
        assert_eq!(
            items[0].owners,
            [OwnerHint {
                name: "Carlos".into(),
                rest: "send the notes".into()
            }]
        );
        assert_eq!(items[1].details, ["check this line"]);
        assert!(items[2].owners.is_empty());

        assert_eq!(
            titles("**Resumen:** bien.\n\n**Tareas:**\n* Uno\n* Dos"),
            ["Uno", "Dos"]
        );
        assert_eq!(titles("Acciones a tomar:\n• Uno\n1) Dos"), ["Uno", "Dos"]);
        for ended in [
            "## Tareas\n- uno\n## Decisiones\n- no",
            "**Tareas**\n- uno\n**Decisions**\n- no",
            "Next steps:\n- uno\n---\n- no",
            "## Tareas\n- uno\n### Risks\n- no",
        ] {
            assert_eq!(titles(ended), ["uno"], "{ended}");
        }
        assert!(titles("## Summary\n\n- a\n- b").is_empty());
    }

    #[test]
    fn items_lose_their_marks_and_repeat_once() {
        assert_eq!(
            titles(
                "## To-do\n- [x] done\n- [ ] still open\n- a long item that\n  wraps here\n\
                 ```\n- code\n```\n## Next steps\n- Still open"
            ),
            ["still open", "a long item that wraps here"]
        );
        assert_eq!(
            titles("## Tasks\n- See [the spec](https://x.test) and `deploy.sh` <b>now</b>"),
            ["See the spec and deploy.sh now"]
        );
        assert_eq!(
            plain("**bold** _it_ _too_ *em* *em* snake_case_name 2 * 3 ~~old~~"),
            "bold it too em em snake_case_name 2 * 3 old"
        );
    }

    #[test]
    fn whoever_an_item_names_does_it() {
        let people = [
            person("u_ana", "Ana María Ruiz", "aruiz@example.test"),
            person("u_leo", "Leo Paz", "leo@example.test"),
        ];
        let summary = "## Tareas\n- **Leo**: enviar las notas\n  - el viernes\n\
            - Enviar la propuesta (Responsable: Ana)\n- Arreglar el tablero — Leo\n\
            - Ana — llamar al banco\n- Ambos: demo\n### Leo\n- Reservar la sala";
        let drafts: Vec<Draft> = action_items(summary)
            .iter()
            .map(|item| item.draft(&people))
            .collect();
        let told: Vec<_> = drafts
            .iter()
            .map(|it| (it.title.as_str(), it.assignee_id.as_deref()))
            .collect();
        assert_eq!(
            told,
            [
                ("enviar las notas", Some("u_leo")),
                ("Enviar la propuesta", Some("u_ana")),
                ("Arreglar el tablero", Some("u_leo")),
                ("llamar al banco", Some("u_ana")),
                ("Ambos: demo", None),
                ("Reservar la sala", Some("u_leo")),
            ]
        );
        assert_eq!(drafts[0].description, "el viernes");
        // Two of them: nobody.
        let two = [people[0].clone(), person("u_2", "Ana Vega", "avega@x.test")];
        assert_eq!(owner_in("Ana", &two), None);
        assert_eq!(owner_in("aruiz", &two), Some("u_ana"));

        let long = "Preparar el informe del trimestre ".repeat(10);
        let long = long.trim();
        let item = ActionItem {
            title: long.into(),
            ..ActionItem::default()
        };
        let draft = item.draft(&people);
        assert!(draft.title.encode_utf16().count() <= MAX_TITLE);
        assert!(draft.title.ends_with("…") && draft.description == long);
    }

    #[test]
    fn the_board_of_a_project_they_share_goes_first() {
        let board = |id: &str| Board {
            board_id: id.into(),
            ..Board::default()
        };
        let boards = [board("b_first"), board("b_web"), board("b_last")];
        let project = |board: &str, kind: &str, members: &[&str]| -> Channel {
            serde_json::from_value(json!({ "channelId": board, "name": board, "type": kind,
                "isProject": true, "linkedBoardId": board, "members": members }))
            .unwrap()
        };
        let both = ["ana".to_owned(), "leo".to_owned()];
        let prefer = |channels: &[Channel], last| {
            preferred_board(&boards, channels.iter(), &both, last).unwrap()
        };
        let shared = project("b_web", "private", &["ana", "leo"]);
        assert_eq!(prefer(&[shared], Some("b_last")), "b_web");
        assert_eq!(prefer(&[project("b_web", "public", &[])], None), "b_web");
        let others = [
            project("b_web", "private", &["ana"]),
            project("b_other", "public", &[]),
        ];
        assert_eq!(prefer(&others, Some("b_last")), "b_last");
        assert_eq!(prefer(&[], Some("b_gone")), "b_first");
        assert_eq!(preferred_board(&[], [].iter(), &both, None), None);
    }

    #[test]
    fn topics_are_offered_once() {
        let mine = ["planning", "Cierre de mes"].map(|topic| TopicCount {
            topic: topic.into(),
            count: 1,
        });
        let options = topic_options(&mine);
        assert_eq!(options.len(), TOPICS.len() + 1);
        assert_eq!(options.last().unwrap(), "Cierre de mes");
        assert_eq!(fold("  Planificación   Q4 "), "planificacion q4");
    }
}
