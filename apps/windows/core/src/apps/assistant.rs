//! Asking the AI about a conversation: it reads its messages on the server, and answers.

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{Api, ApiError};

/// Of what was said before, so much goes with a question.
const REMEMBERED: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speaker {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    #[serde(rename = "role")]
    pub who: Speaker,
    pub content: String,
    /// How many messages it read to answer.
    #[serde(skip)]
    pub read: Option<u32>,
}

#[derive(Deserialize)]
struct Answer {
    answer: String,
    #[serde(default)]
    read: Option<u32>,
}

impl Api {
    /// `before`: what was said until now, without the question.
    pub async fn ask_channel(
        &self,
        channel_id: &str,
        question: &str,
        before: &[Turn],
    ) -> Result<Turn, ApiError> {
        let last = &before[before.len().saturating_sub(REMEMBERED)..];
        let body = json!({ "question": question, "history": last });
        let answer: Answer = self
            .call(
                Method::POST,
                &["channels", channel_id, "ask"],
                &[],
                Some(body),
            )
            .await?;
        Ok(Turn {
            who: Speaker::Assistant,
            content: answer.answer,
            read: answer.read,
        })
    }
}
