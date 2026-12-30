//! The notice of a new Claude model, out now or on its way: from the morning's analysis and,
//! between one and the next, from the headlines themselves.

use std::cmp::Reverse;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use super::words::cut;
use super::{Article, Evidence};
use crate::model::readable;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelStatus {
    Upcoming,
    Launched,
}

/// Who says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Analysis,
    Headline,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ClaudeAlert {
    pub status: ModelStatus,
    /// Empty when the stories don't name it.
    #[serde(default)]
    pub model: String,
    pub headline: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, deserialize_with = "readable")]
    pub evidence: Vec<Evidence>,
    pub from: Origin,
}

impl ClaudeAlert {
    /// What is remembered of one that was hidden: a launch after its announcement is another.
    pub fn key(&self) -> String {
        let status = match self.status {
            ModelStatus::Upcoming => "upcoming",
            ModelStatus::Launched => "launched",
        };
        let name = match self.model.is_empty() {
            true => &self.headline,
            false => &self.model,
        };
        format!("{status}:{}", name.to_lowercase())
    }
}

fn words(alternatives: &str) -> Regex {
    Regex::new(&format!(r"(?i)\b(?:{alternatives})\b")).expect("fixed patterns")
}

/// Only these can raise it.
static ABOUT_CLAUDE: LazyLock<Regex> = LazyLock::new(|| words("anthropic|claude"));

/// A model, not an app nor a feature: its family, its number, "new model".
static A_MODEL: LazyLock<Regex> = LazyLock::new(|| {
    words(concat!(
        r"opus|sonnet|haiku|fable|mythos|claude\s+\d+(?:\.\d+)?",
        r"|new (?:ai |frontier |flagship )?models?|next[- ]gen(?:eration)?(?: model)?",
        r"|nuevos? modelos?|pr[oó]ximo modelo|siguiente modelo",
    ))
});

static LAUNCHED: LazyLock<Regex> = LazyLock::new(|| {
    words(concat!(
        r"launch(?:es|ed)?|releas(?:es|ed)|introduc(?:es|ed|ing)|unveil(?:s|ed)?|debut(?:s|ed)?",
        r"|rolls? out|rolled out|ships|now available|is here|arrives?",
        r"|lanza|lanzó|presenta|presentó|ya disponible|llega",
    ))
});

static UPCOMING: LazyLock<Regex> = LazyLock::new(|| {
    words(concat!(
        r"coming|soon|upcoming|prepar(?:es|ing)|readies|readying|plans? to",
        r"|set to (?:launch|release)|teas(?:es|ed|er)|leak(?:s|ed)?|rumou?rs?|reportedly|expected",
        r"|próximo|pronto|prepara|planea|filtra(?:do|ción)?",
    ))
});

static NAME: LazyLock<Regex> =
    LazyLock::new(|| words(r"claude\s+(?:opus|sonnet|haiku|fable|mythos)(?:\s+\d+(?:\.\d+)?)?"));

static NUMBER: LazyLock<Regex> = LazyLock::new(|| words(r"claude\s+\d+(?:\.\d+)?"));

/// "Claude Opus 6", "Claude 5": the model a text names, or nothing.
fn model_in(text: &str) -> String {
    let found = NAME.find(text).or_else(|| NUMBER.find(text));
    let words = found.map(|it| it.as_str().split_whitespace().collect::<Vec<_>>());
    words.unwrap_or_default().join(" ")
}

/// What a headline says of a new model, if it is about that. A word of the future makes it one
/// to come, whatever verb it has: "set to launch".
fn signal(article: &Article) -> Option<ModelStatus> {
    let title = &article.title;
    let about =
        ABOUT_CLAUDE.is_match(title) && A_MODEL.is_match(&format!("{title} {}", article.snippet));
    match () {
        () if !about => None,
        () if UPCOMING.is_match(title) => Some(ModelStatus::Upcoming),
        () if LAUNCHED.is_match(title) => Some(ModelStatus::Launched),
        () => None,
    }
}

/// What the headlines say: the newest one of a launch, or else of one to come.
pub fn alert_of(articles: &[Article]) -> Option<ClaudeAlert> {
    let of = |status: ModelStatus| {
        let mut same = articles.iter().filter(|it| signal(it) == Some(status));
        let first = same.next()?;
        let summary: Vec<&str> = first.snippet.split_whitespace().collect();
        let summary = summary.join(" ");
        let short = cut(&summary, 240);
        let summary = match short.len() < summary.len() {
            true => format!("{}…", cut(&summary, 237).trim_end()),
            false => summary,
        };
        let evidence = std::iter::once(first).chain(same).take(3);
        Some(ClaudeAlert {
            status,
            model: model_in(&format!("{} {}", first.title, first.snippet)),
            headline: first.title.clone(),
            summary,
            evidence: evidence
                .map(|it| Evidence {
                    title: it.title.clone(),
                    link: it.link.clone(),
                    source_name: it.source_name.clone(),
                })
                .collect(),
            from: Origin::Headline,
        })
    };
    of(ModelStatus::Launched).or_else(|| of(ModelStatus::Upcoming))
}

/// A launch before an announcement and, of two alike, the analysis's own words.
pub fn pick_alert(
    analysis: Option<ClaudeAlert>,
    headlines: Option<ClaudeAlert>,
) -> Option<ClaudeAlert> {
    let both = analysis.into_iter().chain(headlines);
    both.min_by_key(|it| {
        Reverse((
            it.status == ModelStatus::Launched,
            it.from == Origin::Analysis,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(title: &str, snippet: &str) -> Article {
        Article {
            title: title.into(),
            snippet: snippet.into(),
            source_name: "TechCrunch".into(),
            ..Article::default()
        }
    }

    #[test]
    fn a_launch_one_to_come_and_what_is_neither() {
        use ModelStatus::{Launched, Upcoming};
        for (title, says) in [
            ("Anthropic launches Claude Opus 6", Some(Launched)),
            (
                "Anthropic releases Claude 6 with a 2M context",
                Some(Launched),
            ),
            ("Anthropic lanza Claude Sonnet 6", Some(Launched)),
            ("Anthropic presentó Claude Sonnet 6", Some(Launched)),
            (
                "Anthropic is set to launch Claude Opus 6 next week",
                Some(Upcoming),
            ),
            (
                "Leaked docs show Anthropic readying a new model",
                Some(Upcoming),
            ),
            ("Anthropic prepara su próximo modelo Claude", Some(Upcoming)),
            // An app or a feature.
            ("Anthropic launches Claude for Chrome", None),
            ("Claude gets a new memory feature", None),
            // Someone else's.
            ("OpenAI launches GPT-6, a new model", None),
            ("How Claude Opus 5 compares with GPT-5", None),
        ] {
            assert_eq!(signal(&article(title, "")), says, "{title}");
        }
        assert_eq!(
            model_in("Anthropic launches Claude  Opus 6 today"),
            "Claude Opus 6"
        );
        assert_eq!(model_in("Claude 6 is here"), "Claude 6");
        assert_eq!(model_in("Anthropic readies a new model"), "");
    }

    #[test]
    fn the_headlines_raise_it_and_a_launch_wins() {
        let articles = [
            article("Nvidia invests again", ""),
            article(
                "Anthropic is set to launch Claude Opus 6",
                "Expected next week.",
            ),
            article(
                "Anthropic launches Claude Opus 6",
                "Available  today in the API.",
            ),
            article("Claude Opus 6 arrives with better coding", ""),
        ];
        let live = alert_of(&articles).unwrap();
        assert_eq!(live.key(), "launched:claude opus 6");
        assert_eq!(live.summary, "Available today in the API.");
        assert_eq!(live.evidence.len(), 2);
        assert_eq!(alert_of(&articles[..1]), None);

        let told = ClaudeAlert {
            status: ModelStatus::Upcoming,
            from: Origin::Analysis,
            ..live.clone()
        };
        let soon = ClaudeAlert {
            status: ModelStatus::Upcoming,
            ..live.clone()
        };
        assert_eq!(
            pick_alert(Some(told.clone()), Some(live.clone())),
            Some(live)
        );
        assert_eq!(pick_alert(Some(told.clone()), Some(soon)), Some(told));
        assert_eq!(pick_alert(None, None), None);
    }
}
