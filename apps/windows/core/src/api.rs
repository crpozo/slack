//! The HTTP API: what doesn't go through the socket. Signed in with the same token.

use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::{Client, Method, Response, Url, redirect};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::model::{Attachment, Message, Role, readable};
use crate::session::{TokenError, TokenSource};
use crate::writing::VaultDraft;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A transcription takes a while; API Gateway itself gives up after 30 seconds.
const TIMEOUT: Duration = Duration::from_secs(35);
const TRANSCRIPT_TRIES: usize = 12;
const TRANSCRIPT_WAIT: Duration = Duration::from_millis(2500);
const MIN_TERM: usize = 2;
const MAX_TERM: usize = 40;
const MAX_QUERY: usize = 100;

/// Too common to be indexed: a search made only of them finds nothing. The list of
/// packages/shared/src/search.ts.
const STOP_WORDS: &str = "to of in on is it at as be by or an if we us my me do so no up \
    de el la en un lo se al es su mi tu ya le si ni \
    the and for are but not you all any can her was one our out has had his how its may new now \
    see two who did get him let say she too use that with this from they will have your what when \
    there their which would about been into than them then were some just also more like over \
    las los del que por con una para como pero sus les mas ese esa esto esta este eso hay muy \
    sin sobre entre cuando todo nos fue era han son ser porque donde quien desde hasta";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    /// HTTP's; 0 when the server couldn't be reached.
    pub status: u16,
    /// To show to the person.
    pub message: String,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

/// The answer to a search: packages/shared/src/search.ts.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    /// Newest first.
    #[serde(deserialize_with = "readable")]
    pub results: Vec<SearchResult>,
    /// What was searched for: the query without short and common words.
    #[serde(default)]
    pub terms: Vec<String>,
    /// There may be older matches than these.
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub channel_id: String,
    pub message_id: String,
    pub sk: String,
    /// A thread reply: the thread to open.
    #[serde(default)]
    pub parent_sk: Option<String>,
    pub user_id: String,
    pub created_at: i64,
    pub snippet: Snippet,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Snippet {
    pub text: String,
    /// Where the words found start and end, in UTF-16 units, as JavaScript counts.
    #[serde(default)]
    pub highlights: Vec<(usize, usize)>,
}

/// Where something was shared: the message to go to.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shared {
    pub channel_id: String,
    pub message_sk: String,
    #[serde(default)]
    pub parent_sk: Option<String>,
    pub user_id: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SharedFile {
    #[serde(flatten)]
    pub from: Shared,
    pub attachment: Attachment,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SharedLink {
    #[serde(flatten)]
    pub from: Shared,
    pub url: String,
    pub domain: String,
    #[serde(default)]
    pub snippet: String,
}

/// Some of a conversation's files or links, the newest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Where the next page starts; `None`: this is the last one.
    pub cursor: Option<String>,
}

/// Who was invited by their email.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Invited {
    pub role: Role,
    /// They had no account: they get an email with a password for the first time.
    #[serde(default)]
    pub created: bool,
}

/// What a link's page says of itself. The server reads it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LinkPreview {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    pub site: String,
}

/// Its futures run on the [`Background`](crate::Background) thread.
#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    base: String,
    tokens: Arc<dyn TokenSource>,
    /// Built the first time it is needed, and only once: TLS takes memory.
    client: OnceLock<Client>,
}

impl Api {
    /// `base`: `AppConfig::api_url`.
    pub fn new(base: String, tokens: Arc<dyn TokenSource>) -> Self {
        Self(Arc::new(Inner {
            base,
            tokens,
            client: OnceLock::new(),
        }))
    }

    /// Messages with every word of `q`, or that start like it, wherever this person can read.
    pub async fn search(&self, q: &str) -> Result<SearchResponse, ApiError> {
        let query: String = q.trim().chars().take(MAX_QUERY).collect();
        if search_terms(&query).is_empty() {
            return Ok(SearchResponse::default());
        }
        let mut url = self.url(&["search"])?;
        url.query_pairs_mut().append_pair("q", &query);
        // Spaces as the web app sends them: a "+" may reach the server as a plus sign.
        let encoded = url.query().unwrap_or_default().replace('+', "%20");
        url.set_query(Some(&encoded));
        json(self.request(Method::GET, url).await?).await
    }

    /// Someone by their email, to a private channel. An address the team doesn't know gets an
    /// account that sees this channel and nothing else.
    pub async fn invite_by_email(
        &self,
        channel_id: &str,
        email: &str,
    ) -> Result<Invited, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            invited: Invited,
        }
        let path = ["channels", channel_id, "invites"];
        let body = json!({ "email": email.trim() });
        let answer: Answer = self.call(Method::POST, &path, &[], Some(body)).await?;
        Ok(answer.invited)
    }

    /// 404: it was already gone.
    pub async fn delete_message(&self, channel_id: &str, sk: &str) -> Result<(), ApiError> {
        let url = self.url(&["messages", channel_id, sk])?;
        self.request(Method::DELETE, url).await.map(drop)
    }

    /// What a voice message says; empty if nothing was heard. Someone else may have asked
    /// already (409): theirs is on its way.
    pub async fn transcribe(&self, channel_id: &str, sk: &str) -> Result<String, ApiError> {
        for _ in 0..TRANSCRIPT_TRIES {
            match self.transcribe_once(channel_id, sk).await {
                Err(err) if err.status == 409 => tokio::time::sleep(TRANSCRIPT_WAIT).await,
                answer => return answer,
            }
        }
        self.transcribe_once(channel_id, sk).await
    }

    async fn transcribe_once(&self, channel_id: &str, sk: &str) -> Result<String, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            transcript: String,
        }
        let url = self.url(&["messages", channel_id, sk, "transcribe"])?;
        let answer: Answer = json(self.request(Method::POST, url).await?).await?;
        Ok(answer.transcript)
    }

    /// Keeps a password in the Vault, for whoever is in this conversation. `card`: also says so
    /// there. The name it got, and whether the card was posted.
    pub async fn keep_secret(
        &self,
        channel_id: &str,
        draft: VaultDraft,
        card: bool,
    ) -> Result<(String, bool), ApiError> {
        #[derive(Deserialize)]
        struct Named {
            name: String,
        }
        #[derive(Deserialize)]
        struct Answer {
            secret: Named,
            #[serde(default)]
            shared: bool,
        }
        let mut body = json!({
            "channelId": channel_id,
            "name": draft.name,
            "password": draft.password.as_str(),
        });
        body[if card { "share" } else { "withChannel" }] = true.into();
        if let Some(username) = draft.username {
            body["username"] = username.into();
        }
        let answer: Answer = self.call(Method::POST, &["vault"], &[], Some(body)).await?;
        Ok((answer.secret.name, answer.shared))
    }

    /// A conversation's pinned messages, the last one pinned first.
    pub async fn pins(&self, channel_id: &str) -> Result<Vec<Message>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            messages: Vec<Message>,
        }
        let url = self.url(&["channels", channel_id, "pins"])?;
        let answer: Answer = json(self.request(Method::GET, url).await?).await?;
        Ok(answer.messages)
    }

    pub async fn files(
        &self,
        channel_id: &str,
        cursor: Option<&str>,
    ) -> Result<Page<SharedFile>, ApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            files: Vec<SharedFile>,
            #[serde(default)]
            next_cursor: Option<String>,
        }
        let url = self.page_url(channel_id, "files", cursor)?;
        let answer: Answer = json(self.request(Method::GET, url).await?).await?;
        Ok(Page {
            items: answer.files,
            cursor: answer.next_cursor,
        })
    }

    pub async fn links(
        &self,
        channel_id: &str,
        cursor: Option<&str>,
    ) -> Result<Page<SharedLink>, ApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            links: Vec<SharedLink>,
            #[serde(default)]
            next_cursor: Option<String>,
        }
        let url = self.page_url(channel_id, "links", cursor)?;
        let answer: Answer = json(self.request(Method::GET, url).await?).await?;
        Ok(Page {
            items: answer.links,
            cursor: answer.next_cursor,
        })
    }

    /// `None`: the page has nothing to show, or it couldn't be read.
    pub async fn link_preview(&self, link: &str) -> Result<Option<LinkPreview>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            preview: Option<LinkPreview>,
        }
        let mut url = self.url(&["link-preview"])?;
        url.query_pairs_mut().append_pair("url", link);
        let answer: Answer = json(self.request(Method::GET, url).await?).await?;
        Ok(answer.preview)
    }

    fn page_url(
        &self,
        channel_id: &str,
        what: &str,
        cursor: Option<&str>,
    ) -> Result<Url, ApiError> {
        let mut url = self.url(&["channels", channel_id, what])?;
        if let Some(cursor) = cursor {
            url.query_pairs_mut().append_pair("cursor", cursor);
        }
        Ok(url)
    }

    /// Each part is escaped: a message's key has a "#".
    fn url(&self, path: &[&str]) -> Result<Url, ApiError> {
        let mut url = Url::parse(&self.0.base).map_err(|_| broken())?;
        url.path_segments_mut()
            .map_err(|()| broken())?
            .pop_if_empty()
            .extend(path);
        Ok(url)
    }

    /// A request of the apps: `path` in parts, each escaped; of `query`, what isn't empty.
    pub(crate) async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<T, ApiError> {
        json(self.ask(method, path, query, body).await?).await
    }

    /// The same, when the answer says nothing.
    pub(crate) async fn tell(
        &self,
        method: Method,
        path: &[&str],
        body: Option<Value>,
    ) -> Result<(), ApiError> {
        self.ask(method, path, &[], body).await.map(drop)
    }

    async fn ask(
        &self,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Response, ApiError> {
        let mut url = self.url(path)?;
        let given: Vec<_> = query
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .collect();
        if !given.is_empty() {
            url.query_pairs_mut().extend_pairs(given);
            // Spaces as the web app sends them, as in `search`.
            let encoded = url.query().unwrap_or_default().replace('+', "%20");
            url.set_query(Some(&encoded));
        }
        self.send(method, url, body).await
    }

    async fn request(&self, method: Method, url: Url) -> Result<Response, ApiError> {
        self.send(method, url, None).await
    }

    /// What the server says, whatever it is, for who reads its refusals too. `header`: one more,
    /// of the app's own.
    pub(crate) async fn reply(
        &self,
        method: Method,
        path: &[&str],
        header: Option<(&'static str, &str)>,
        body: Option<Value>,
    ) -> Result<(u16, Zeroizing<Vec<u8>>), ApiError> {
        let url = self.url(path)?;
        let response = self.raw(method, url, header, body).await?;
        let status = response.status().as_u16();
        let said = response.bytes().await.map_err(|_| unreachable_server())?;
        Ok((status, Zeroizing::new(said.to_vec())))
    }

    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<Value>,
    ) -> Result<Response, ApiError> {
        let response = self.raw(method, url, None, body).await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            return Ok(response);
        }
        if status == 401 {
            return Err(expired());
        }
        #[derive(Deserialize)]
        struct Refusal {
            message: String,
        }
        let said = response.json::<Refusal>().await;
        Err(ApiError {
            status,
            message: said.map_or_else(|_| format!("Request failed ({status})"), |r| r.message),
        })
    }

    async fn raw(
        &self,
        method: Method,
        url: Url,
        header: Option<(&'static str, &str)>,
        body: Option<Value>,
    ) -> Result<Response, ApiError> {
        let token = self.0.tokens.id_token().await.map_err(|err| match err {
            TokenError::Expired => expired(),
            TokenError::Unavailable => unreachable_server(),
        })?;
        let mut sent = self.client()?.request(method, url).bearer_auth(token);
        if let Some((name, value)) = header {
            sent = sent.header(name, value);
        }
        if let Some(body) = body {
            sent = sent.json(&body);
        }
        // The error itself could quote the address: it isn't logged.
        sent.send().await.map_err(|_| unreachable_server())
    }

    fn client(&self) -> Result<Client, ApiError> {
        if let Some(client) = self.0.client.get() {
            return Ok(client.clone());
        }
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TIMEOUT)
            // The token goes to this server or nowhere.
            .redirect(redirect::Policy::none())
            // Requests are rare: an idle connection only costs memory and wake-ups.
            .pool_max_idle_per_host(0)
            .build()
            .map_err(|_| broken())?;
        Ok(self.0.client.get_or_init(|| client).clone())
    }
}

async fn json<T: DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    let status = response.status().as_u16();
    response.json().await.map_err(|err| {
        if err.is_decode() {
            ApiError {
                status,
                message: "The server's answer couldn't be read.".into(),
            }
        } else {
            unreachable_server()
        }
    })
}

fn unreachable_server() -> ApiError {
    ApiError {
        status: 0,
        message: "Couldn't reach the server. Check your connection.".into(),
    }
}

fn expired() -> ApiError {
    ApiError {
        status: 401,
        message: "Your session expired. Please sign in again.".into(),
    }
}

/// Never seen: the address was checked when `/config.json` was read.
fn broken() -> ApiError {
    ApiError {
        status: 0,
        message: "This app can't use the server's address.".into(),
    }
}

/// The words of `text` worth searching for, in order, each once.
pub fn search_terms(text: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for word in normalize_for_search(text).split(|c: char| !c.is_alphanumeric()) {
        let term: String = word.chars().take(MAX_TERM).collect();
        let common = || STOP_WORDS.split_whitespace().any(|stop| stop == term);
        if term.chars().count() >= MIN_TERM && !common() && !terms.contains(&term) {
            terms.push(term);
        }
    }
    terms
}

/// Lowercase, accents gone ("Qué" → "que"), so either spelling finds the other.
/// shortcut: by hand for Latin letters, all this team writes; full Unicode would need
/// the tables of `unicode-normalization`.
pub fn normalize_for_search(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        // Accents written as a separate character.
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'é' | 'è' | 'ë' | 'ê' | 'ē' | 'ę' | 'ě' => 'e',
            'í' | 'ì' | 'ï' | 'î' | 'ī' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' | 'ō' | 'ő' => 'o',
            'ú' | 'ù' | 'ü' | 'û' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ñ' | 'ń' | 'ň' => 'n',
            'ç' | 'ć' | 'č' => 'c',
            'š' | 'ś' | 'ş' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ř' => 'r',
            'ğ' => 'g',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::BoxFuture;

    struct NoTokens;

    impl TokenSource for NoTokens {
        fn id_token(&self) -> BoxFuture<'_, Result<String, TokenError>> {
            Box::pin(std::future::ready(Err(TokenError::Unavailable)))
        }
    }

    #[test]
    fn a_search_has_no_accents_nor_common_words() {
        assert_eq!(
            search_terms("¿Qué diseño? El DISEÑO de Núñez"),
            ["diseno", "nunez"]
        );
        assert!(search_terms("de la y a").is_empty());
    }

    #[test]
    fn a_messages_key_is_escaped_in_the_address() {
        let api = Api::new("https://api.test/v1".into(), Arc::new(NoTokens));
        let url = api.url(&["messages", "ch_1", "thread#1#a"]).unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.test/v1/messages/ch_1/thread%231%23a"
        );
    }
}
