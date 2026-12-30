//! AI News (packages/shared/src/news.ts and newsSocial.ts): the stories of the last two days,
//! the morning's analysis of them, the posts of the accounts it follows and the questions about
//! all of it. What the web's stores and its `lib/newsDashboard.ts` decide is here too.

mod alert;
mod words;

use std::collections::HashSet;
use std::path::PathBuf;

use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::assistant::Speaker;
use crate::api::{Api, ApiError};
use crate::model::readable;
use crate::session::data_dir;

pub use alert::{ClaudeAlert, ModelStatus, alert_of, pick_alert};
use words::cut;
pub use words::{
    clock, compact, date_label, full_date, highlight, moment_of, post_date, progress, rate_label,
    short_caption, step, time_ago, track_of, with_links,
};

/// Older than this it isn't news.
const MAX_AGE_MS: i64 = 48 * 60 * 60_000;
/// How long the server gives the same list, and so how long one is good here.
pub const CACHE_MS: i64 = 30 * 60_000;
/// An analysis that is here is asked for again after this.
pub const INSIGHTS_FRESH_MS: i64 = 5 * 60_000;
/// And the posts.
pub const SOCIAL_FRESH_MS: i64 = 300_000;
/// How long to wait for an analysis that was asked for.
pub const WAIT_MS: i64 = 7 * 60_000;
/// When the morning's analysis is written, in the company.
pub const LOCAL_TIME: &str = "06:00";
/// How many stories "Lo esencial" has.
const TOP_STORIES: usize = 6;
/// The speeds of the audio, in the order the button goes through them.
pub const RATES: [f64; 6] = [1., 1.25, 1.5, 1.75, 2., 0.75];

pub const MAX_QUESTION: usize = 1_000;
const MAX_TURN: usize = 4_000;
/// Of what was said before, so much goes with a question.
const REMEMBERED: usize = 10;

// --- What the server gives ---------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Article {
    pub title: String,
    pub link: String,
    pub snippet: String,
    pub pub_date: Option<String>,
    pub image_url: Option<String>,
    /// The publisher: "InfoQ".
    pub source_name: String,
}

/// A publisher, and whether it answered the last time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Source {
    pub name: String,
    pub connected: bool,
    pub stories: u32,
    pub with_image: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct News {
    /// Newest first.
    #[serde(deserialize_with = "readable")]
    pub articles: Vec<Article>,
    #[serde(deserialize_with = "readable")]
    pub sources: Vec<Source>,
    pub fetched_at: i64,
    /// No publisher could be read just now: these are the last ones there were.
    pub stale: bool,
}

/// A story as the page shows it: the AI's headline and summary, or the publisher's.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Story {
    pub headline: String,
    pub summary: String,
    pub why_it_matters: Option<String>,
    pub source_name: String,
    pub link: String,
    pub thumbnail_url: Option<String>,
    pub pub_date: Option<String>,
}

/// A story that something rests on.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Evidence {
    pub title: String,
    pub link: String,
    pub source_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Trend {
    pub topic: String,
    /// Its key phrases come `**like this**`: see [`highlight`].
    pub text: String,
    #[serde(deserialize_with = "readable")]
    pub evidence: Vec<Evidence>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Takeaway {
    pub lead: String,
    pub body: String,
    /// `ahora`, `trimestre` or `vigilar`.
    pub horizon: Option<String>,
    /// How this company could do it.
    pub example: Option<String>,
}

/// The story of the day, explained.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeepDive {
    pub headline: String,
    pub link: String,
    pub source_name: String,
    pub context: String,
    pub implications: Vec<String>,
    pub questions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Watched {
    pub topic: String,
    pub text: String,
}

/// The analysis, read aloud.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Audio {
    /// Signed: another one each time, for the same file.
    pub url: String,
    /// About how long it lasts.
    pub seconds: f64,
    /// `elevenlabs` or `polly`.
    pub voice: Option<String>,
    /// Why it wasn't ElevenLabs, if it was Polly.
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Insights {
    /// `YYYY-MM-DD`
    pub day: String,
    pub generated_at: i64,
    /// How many stories it was made from.
    pub story_count: usize,
    #[serde(deserialize_with = "readable")]
    pub stories: Vec<Story>,
    #[serde(deserialize_with = "readable")]
    pub trends: Vec<Trend>,
    #[serde(deserialize_with = "readable")]
    pub takeaways: Vec<Takeaway>,
    pub deep_dive: Option<DeepDive>,
    #[serde(deserialize_with = "readable")]
    pub watchlist: Vec<Watched>,
    pub audio: Option<Audio>,
    pub claude_alert: Option<ClaudeAlert>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Latest {
    /// `None` before the first one.
    pub insights: Option<Insights>,
    /// The last attempt, if it failed after that one was written.
    pub failure: Option<Failure>,
    /// It is being read aloud right now.
    pub audio_pending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Failure {
    pub error: String,
    pub at: i64,
}

/// An account of another network that is followed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    /// `instagram#evolving.ai`
    pub key: String,
    pub username: String,
    pub display_name: String,
    pub status: AccountStatus,
    pub followers: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountStatus {
    Ok,
    /// The last time it couldn't be read: what there was stays.
    Error,
    /// Not read yet, or something this version doesn't know.
    #[default]
    #[serde(other)]
    Pending,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Post {
    pub id: String,
    pub source_key: String,
    pub caption: String,
    /// Its picture is the cover: it plays there, never here.
    pub is_video: bool,
    pub is_album: bool,
    pub permalink: String,
    pub published_at: String,
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Social {
    #[serde(rename = "sources", deserialize_with = "readable")]
    pub accounts: Vec<Account>,
    /// Newest first, of all of them.
    #[serde(deserialize_with = "readable")]
    pub posts: Vec<Post>,
}

/// A story that an answer cites, by its number in the text.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Citation {
    pub n: u32,
    pub title: String,
    pub link: String,
    pub source_name: String,
}

/// A question about the news, or its answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub who: Speaker,
    pub content: String,
    pub sources: Vec<Citation>,
}

impl Api {
    /// `again`: the publishers are read now, whatever the server had.
    pub async fn news(&self, again: bool) -> Result<News, ApiError> {
        let refresh = if again { "1" } else { "" };
        self.call(Method::GET, &["news"], &[("refresh", refresh)], None)
            .await
    }

    pub async fn news_insights(&self) -> Result<Latest, ApiError> {
        self.call(Method::GET, &["news", "insights"], &[], None)
            .await
    }

    /// Asks for another analysis: [`Self::news_insights`] says when it is there. False: one was
    /// asked for a moment ago.
    pub async fn refresh_news(&self) -> Result<bool, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            queued: bool,
        }
        let path = ["news", "refresh"];
        let answer: Answer = self.call(Method::POST, &path, &[], None).await?;
        Ok(answer.queued)
    }

    pub async fn news_social(&self) -> Result<Social, ApiError> {
        self.call(Method::GET, &["news", "social"], &[], None).await
    }

    /// `before`: what was said until now, without the question.
    pub async fn ask_news(&self, question: &str, before: &[Said]) -> Result<Said, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            answer: String,
            #[serde(default, deserialize_with = "readable")]
            sources: Vec<Citation>,
        }
        let body = json!({
            "question": cut(question, MAX_QUESTION),
            "history": history(before),
        });
        let answer: Answer = self
            .call(Method::POST, &["news", "ask"], &[], Some(body))
            .await?;
        Ok(Said {
            who: Speaker::Assistant,
            content: answer.answer,
            sources: answer.sources,
        })
    }
}

// --- The list ----------------------------------------------------------------------------

impl News {
    /// An old list as the server would give it now: without what is no longer news.
    fn still_news(mut self, now: i64) -> Self {
        self.stale = false;
        self.articles.retain(|it| {
            let at = it.pub_date.as_deref().and_then(moment_of);
            at.is_some_and(|at| at >= now - MAX_AGE_MS)
        });
        self
    }

    /// Whether the server would answer the same.
    pub fn is_fresh(&self, now: i64) -> bool {
        (now - self.fetched_at).abs() < CACHE_MS
    }
}

/// `None`: Windows doesn't say where.
fn file() -> Option<PathBuf> {
    Some(data_dir().ok()?.join("news.json"))
}

/// The last list this computer was given: it is on screen while the server reads every
/// publisher again, which takes it some seconds. It reads the disk.
pub fn kept(now: i64) -> Option<News> {
    let json = std::fs::read(file()?).ok()?;
    let news: News = serde_json::from_slice(&json).ok()?;
    let news = news.still_news(now);
    (!news.articles.is_empty()).then_some(news)
}

/// Keeps it for the next time. It isn't anybody's: the same for everyone, as in the papers.
pub fn keep(news: &News) {
    if news.stale {
        return;
    }
    let (Some(file), Ok(json)) = (file(), serde_json::to_vec(news)) else {
        return;
    };
    if let Err(err) = std::fs::write(file, json) {
        log::warn!("the news weren't kept: {}", err.kind());
    }
}

impl From<&Article> for Story {
    fn from(article: &Article) -> Self {
        Self {
            headline: article.title.clone(),
            summary: article.snippet.clone(),
            why_it_matters: None,
            source_name: article.source_name.clone(),
            link: article.link.clone(),
            thumbnail_url: article.image_url.clone(),
            pub_date: article.pub_date.clone(),
        }
    }
}

/// "Lo esencial", which the analysis chose (without one, the newest), and all the others.
pub fn dashboard(insights: Option<&Insights>, articles: &[Article]) -> (Vec<Story>, Vec<Story>) {
    let chosen = insights.map(|it| it.stories.as_slice());
    let mut top = match chosen.filter(|it| !it.is_empty()) {
        Some(chosen) => chosen.to_vec(),
        None => articles.iter().map(Story::from).collect(),
    };
    top.truncate(TOP_STORIES);
    let above: HashSet<String> = top.iter().map(|it| page_of(&it.link)).collect();
    let others = articles
        .iter()
        .filter(|it| !above.contains(&page_of(&it.link)));
    let others = others.map(Story::from).collect();
    (top, others)
}

/// The same page, whatever its address carries to count visits.
fn page_of(link: &str) -> String {
    let Ok(url) = Url::parse(link) else {
        return link.to_owned();
    };
    let host = url.host_str().unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host);
    format!("{host}{}", url.path().trim_end_matches('/')).to_lowercase()
}

impl Takeaway {
    /// When it is for.
    pub fn when(&self) -> Option<&'static str> {
        match self.horizon.as_deref()? {
            "ahora" => Some("Esta semana"),
            "trimestre" => Some("Este trimestre"),
            "vigilar" => Some("Vigilar"),
            _ => None,
        }
    }
}

// --- An analysis that was asked for ------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wait {
    GoesOn,
    Arrived,
    Failed(String),
}

impl Latest {
    /// Of one asked for at `since`, when the one on screen was written at `before`.
    pub fn answers(&self, before: i64, since: i64) -> Wait {
        if let Some(failure) = self.failure.as_ref().filter(|it| it.at >= since) {
            return Wait::Failed(format!(
                "El análisis no se pudo escribir: {}",
                failure.error
            ));
        }
        match &self.insights {
            Some(insights) if insights.generated_at > before => Wait::Arrived,
            _ => Wait::GoesOn,
        }
    }
}

// --- The questions -----------------------------------------------------------------------

/// What goes with a question: the last things said, each as long as the server takes.
fn history(said: &[Said]) -> Vec<Value> {
    said[said.len().saturating_sub(REMEMBERED)..]
        .iter()
        .map(|it| json!({ "role": it.who, "content": cut(&it.content, MAX_TURN) }))
        .collect()
}

/// Without the question that got no answer: another one takes its place.
pub fn answered(said: &[Said]) -> Vec<Said> {
    let is_answer = |ix: usize| {
        let it = said.get(ix);
        it.is_some_and(|it| it.who == Speaker::Assistant)
    };
    let kept = said.iter().enumerate();
    kept.filter(|(ix, _)| is_answer(*ix) || is_answer(ix + 1))
        .map(|(_, it)| it.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(n: usize) -> Article {
        Article {
            title: format!("Story {n}"),
            link: format!("https://techcrunch.com/{n}/"),
            snippet: format!("Snippet {n}"),
            source_name: "TechCrunch".into(),
            ..Article::default()
        }
    }

    fn chosen(n: usize, link: &str) -> Story {
        Story {
            headline: format!("Titular {n}"),
            link: link.into(),
            ..Story::default()
        }
    }

    fn headlines(stories: &[Story]) -> Vec<&str> {
        stories.iter().map(|it| it.headline.as_str()).collect()
    }

    #[test]
    fn the_chosen_go_first_and_nothing_is_there_twice() {
        let articles: Vec<Article> = (1..=7).map(article).collect();
        let insights = Insights {
            stories: vec![
                chosen(3, "https://techcrunch.com/3/"),
                // The same page by another address.
                chosen(5, "https://www.techcrunch.com/5?utm_source=rss"),
            ],
            ..Insights::default()
        };
        let (top, others) = dashboard(Some(&insights), &articles);
        assert_eq!(headlines(&top), ["Titular 3", "Titular 5"]);
        assert_eq!(
            headlines(&others),
            ["Story 1", "Story 2", "Story 4", "Story 6", "Story 7"]
        );
        // Without an analysis, or with an empty one, the newest six as they are.
        for insights in [None, Some(&Insights::default())] {
            let (top, others) = dashboard(insights, &articles);
            assert_eq!(top.len(), 6);
            assert_eq!(top[0].summary, "Snippet 1");
            assert_eq!(headlines(&others), ["Story 7"]);
        }
    }

    #[test]
    fn an_old_list_loses_what_is_no_longer_news() {
        let now = moment_of("2026-12-26T12:00:00.000Z").unwrap();
        let of = |date: Option<&str>| Article {
            pub_date: date.map(str::to_owned),
            ..article(1)
        };
        let news = News {
            articles: vec![
                of(Some("2026-12-26T07:00:00.000Z")),
                of(Some("2026-12-23T11:00:00.000Z")),
                of(None),
            ],
            stale: true,
            fetched_at: now - 3 * 60 * 60_000,
            ..News::default()
        };
        assert!(!news.is_fresh(now));
        assert!(news.is_fresh(now - 3 * 60 * 60_000 + CACHE_MS - 1));
        let news = news.still_news(now);
        assert_eq!(news.articles.len(), 1);
        assert!(!news.stale);
    }

    #[test]
    fn answers_are_read_even_with_something_odd_in_them() {
        let latest: Latest = serde_json::from_value(json!({ "insights": {
            "day": "2026-10-28", "generatedAt": 5, "storyCount": 2,
            "stories": [{ "headline": "Uno", "summary": "s", "sourceName": "InfoQ",
                "link": "https://e.com/a", "thumbnailUrl": null, "pubDate": null }, 7],
            "trends": [{ "topic": "Agentes", "text": "t" }],
            "takeaways": [{ "lead": "l", "body": "b", "horizon": "ahora" }],
            "articles": [], "source": "InfoQ",
            "claudeAlert": { "status": "launched", "model": "", "headline": "h", "summary": "",
                "evidence": [], "from": "analysis" },
        }, "audioPending": true }))
        .unwrap();
        let insights = latest.insights.unwrap();
        assert_eq!((insights.stories.len(), insights.watchlist.len()), (1, 0));
        assert_eq!(insights.takeaways[0].when(), Some("Esta semana"));
        assert!(latest.audio_pending && insights.audio.is_none());
        let none: Latest = serde_json::from_value(json!({ "insights": null })).unwrap();
        assert_eq!(none, Latest::default());
        let social: Social = serde_json::from_value(json!({
            "sources": [{ "key": "instagram#a", "status": "ok" }, { "status": "later" }],
            "posts": [{ "id": "p", "imageUrl": null }],
        }))
        .unwrap();
        assert_eq!(social.accounts[0].status, AccountStatus::Ok);
        assert_eq!(social.accounts[1].status, AccountStatus::Pending);
    }

    #[test]
    fn the_wait_ends_with_a_newer_one_or_with_why_not() {
        let of = |generated_at: i64, failed_at: Option<i64>| Latest {
            insights: Some(Insights {
                generated_at,
                ..Insights::default()
            }),
            failure: failed_at.map(|at| Failure {
                error: "El servicio de IA está ocupado.".into(),
                at,
            }),
            audio_pending: false,
        };
        assert_eq!(Latest::default().answers(0, 100), Wait::GoesOn);
        assert_eq!(of(50, None).answers(50, 100), Wait::GoesOn);
        assert_eq!(of(120, None).answers(50, 100), Wait::Arrived);
        // One that failed before this was asked says nothing of it.
        assert_eq!(of(50, Some(90)).answers(50, 100), Wait::GoesOn);
        assert_eq!(
            of(50, Some(110)).answers(50, 100),
            Wait::Failed("El análisis no se pudo escribir: El servicio de IA está ocupado.".into())
        );
    }

    #[test]
    fn a_question_goes_with_what_was_answered_before() {
        let say = |who, content: &str| Said {
            who,
            content: content.into(),
            sources: Vec::new(),
        };
        let said = [
            say(Speaker::User, "Primera"),
            say(Speaker::Assistant, "Ahora sí."),
            say(Speaker::User, "Sin respuesta"),
        ];
        let kept = answered(&said);
        assert_eq!(kept.len(), 2);
        assert_eq!(
            history(&kept),
            [
                json!({ "role": "user", "content": "Primera" }),
                json!({ "role": "assistant", "content": "Ahora sí." }),
            ]
        );
        let long = vec![say(Speaker::User, &"x".repeat(5_000)); 14];
        let sent = history(&long);
        assert_eq!(sent.len(), REMEMBERED);
        assert_eq!(sent[0]["content"].as_str().unwrap().len(), MAX_TURN);
    }
}
