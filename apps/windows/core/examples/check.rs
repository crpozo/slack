//! Whether this app understands what the real server has, with the session of the app on this
//! computer:
//!
//!   cargo run -p slack-core --example check
//!
//! It only reads, and says how many of each thing there are: never a name, a text or a token.
//! What can't be read is told by the app's own warnings.

use std::fmt::Display;
use std::sync::Arc;

use anyhow::Context as _;
use slack_core::api::Api;
use slack_core::apps::notes::Asked;
use slack_core::dates::{add_days, company_date, now_ms};
use slack_core::session::Session;

struct Warnings;

impl log::Log for Warnings {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        if record.level() <= log::Level::Warn && record.target().starts_with("slack_core") {
            println!("  ! {}", record.args());
        }
    }

    fn flush(&self) {}
}

fn say<T, E: Display>(what: &str, answer: Result<T, E>, count: impl Fn(&T) -> String) -> Option<T> {
    match answer {
        Ok(answer) => {
            println!("{what}: {}", count(&answer));
            Some(answer)
        }
        Err(err) => {
            println!("{what}: FAILED, {err}");
            None
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    log::set_logger(&Warnings).ok();
    log::set_max_level(log::LevelFilter::Warn);
    let config = slack_core::config::load().await?;
    let session = Session::restore(&config).context("sign in with the app first")?;
    let url = config.api_url.context("this server has no API")?;
    let api = Api::new(url, Arc::new(session));
    let today = company_date(now_ms());

    let boards = say("boards", api.boards().await, |it| it.len().to_string());
    for (ix, board) in boards.iter().flatten().enumerate() {
        let tasks = api.board_tasks(&board.board_id).await;
        say(&format!("  tasks of board {ix}"), tasks, |it| {
            it.len().to_string()
        });
    }
    let events = api
        .calendar_events(add_days(today, -45), add_days(today, 45))
        .await;
    say("calendar, three months", events, |it| it.len().to_string());
    let balances = api.vacation_balances(today.year()).await;
    say("vacation balances", balances, |_| "ok".into());
    let notes = say("notes", api.notes(&Asked::default()).await, |it| {
        it.notes.len().to_string()
    });
    say("topics of the notes", api.note_topics().await, |it| {
        it.len().to_string()
    });
    if let Some(note) = notes.as_ref().and_then(|page| page.notes.first()) {
        say(
            "  one note, whole",
            api.note_detail(&note.notes.call_id).await,
            |_| "ok".into(),
        );
    }
    say("news", api.news(false).await, |it| {
        it.articles.len().to_string()
    });
    say("the news' analysis", api.news_insights().await, |_| {
        "ok".into()
    });
    say("the news' posts", api.news_social().await, |it| {
        it.posts.len().to_string()
    });
    say("music rooms", api.music().await, |it| {
        it.rooms.len().to_string()
    });
    let skills = say("skills", api.skills().await, |it| it.len().to_string());
    if let Some(skill) = skills.as_ref().and_then(|all| all.first()) {
        say(
            "  one skill, whole",
            api.skill(&skill.about.id).await,
            |_| "ok".into(),
        );
    }
    say("sales", api.sales().await, |it| {
        it.records.len().to_string()
    });
    say("the Vault's PIN", api.vault_pin_status().await, |_| {
        "ok".into()
    });
    if say(
        "may see the insights",
        api.insights_access().await,
        bool::to_string,
    ) == Some(true)
    {
        say("insights", api.insights().await, |_| "ok".into());
    }
    say("team", api.team().await, |it| it.len().to_string());
    say(
        "hours of #general",
        api.time_log("ch_general").await,
        |_| "ok".into(),
    );
    Ok(())
}
