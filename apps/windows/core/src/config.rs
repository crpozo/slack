//! Where the server is: the web app's own `/config.json`.

use std::env::{self, VarError};
use std::fs;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use reqwest::header::CONTENT_TYPE;
use reqwest::{Client, Url, redirect};
use serde::{Deserialize, Serialize};

use crate::session::data_dir;

/// The production site. Nothing else is compiled in.
pub const SITE: &str = "https://slack.mindfultech.ec";

/// Development: a server on this computer (`http://localhost:<port>`) with
/// invented data, instead of the real one. Any other host is refused, and the
/// real session is neither read nor sent (see `session::TokenSource`).
pub const LOCAL_SERVER_VAR: &str = "MINDFULTECH_SLACK_LOCAL";

const TIMEOUT: Duration = Duration::from_secs(10);
/// The last good answer, in `session::data_dir()`.
const COPY: &str = "config.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppConfig {
    /// Where the web app is, for the call window's page.
    pub site: String,
    /// `wss://…`, or `ws://localhost…` with [`LOCAL_SERVER_VAR`].
    pub ws_url: String,
    pub user_pool_id: String,
    pub user_pool_client_id: String,
    /// The HTTP API (later phases).
    pub api_url: Option<String>,
    /// Set with [`LOCAL_SERVER_VAR`].
    pub local: bool,
}

impl AppConfig {
    /// Of no server at all: to look at the sign-in.
    pub fn nowhere() -> Self {
        Self {
            site: SITE.into(),
            ws_url: String::new(),
            user_pool_id: String::new(),
            user_pool_client_id: String::new(),
            api_url: None,
            local: true,
        }
    }
}

/// What this app needs of `/config.json`, and all it keeps of it: the file
/// also lists people's emails.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeConfig {
    ws_url: Option<String>,
    user_pool_id: Option<String>,
    user_pool_client_id: Option<String>,
    tasks_url: Option<String>,
}

/// The copy kept from last time, at once: opening the app doesn't wait for the network.
/// It almost never changes; the server is asked meanwhile, for the next start. The first
/// time there is no copy, and the answer is waited for. A local server's is never kept.
pub async fn load() -> Result<AppConfig> {
    match env::var(LOCAL_SERVER_VAR) {
        Ok(server) => {
            let site = local_site(&server)?;
            let mut config = fetch(&site, true).await?.resolve(true)?;
            config.site = site;
            Ok(config)
        }
        Err(VarError::NotUnicode(_)) => bail!("{LOCAL_SERVER_VAR} isn't valid text"),
        Err(VarError::NotPresent) => match kept() {
            Some(config) => {
                tokio::spawn(async {
                    if let Err(err) = production().await {
                        log::info!("config.json: {err:#}");
                    }
                });
                Ok(config)
            }
            None => production().await,
        },
    }
}

async fn production() -> Result<AppConfig> {
    let answer = fetch(SITE, false).await?;
    let config = answer.resolve(false)?;
    if let Err(err) = answer.keep() {
        log::warn!("config.json wasn't kept: {err:#}");
    }
    Ok(config)
}

async fn fetch(site: &str, local: bool) -> Result<RuntimeConfig> {
    // No redirects: the answer comes from this host or not at all.
    let mut client = Client::builder()
        .timeout(TIMEOUT)
        .redirect(redirect::Policy::none());
    if local {
        client = client.no_proxy();
    }
    let response = client
        .build()?
        .get(format!("{site}/config.json"))
        .send()
        .await
        .context("no connection with the server")?
        .error_for_status()?;
    // Without the file, the site answers with the web app's page.
    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("json"));
    ensure!(is_json, "the server's answer isn't JSON");
    response
        .json()
        .await
        .context("the server's answer is malformed")
}

impl RuntimeConfig {
    fn resolve(&self, local: bool) -> Result<AppConfig> {
        let ws_url = given(&self.ws_url).context("wsUrl is missing")?;
        let user_pool_id = given(&self.user_pool_id).context("userPoolId is missing")?;
        let user_pool_client_id =
            given(&self.user_pool_client_id).context("userPoolClientId is missing")?;
        let api_url = given(&self.tasks_url)
            .map(|raw| endpoint(raw, "https", "http", local).context("tasksUrl"))
            .transpose()?;
        Ok(AppConfig {
            site: SITE.into(),
            ws_url: endpoint(ws_url, "wss", "ws", local).context("wsUrl")?,
            user_pool_id: user_pool_id.into(),
            user_pool_client_id: user_pool_client_id.into(),
            api_url: api_url.map(|url| url.trim_end_matches('/').into()),
            local,
        })
    }

    fn keep(&self) -> Result<()> {
        let path = data_dir()?.join(COPY);
        let json = serde_json::to_vec(self)?;
        // It almost never changes: spare the disk a write at every start.
        if !fs::read(&path).is_ok_and(|kept| kept == json) {
            fs::write(&path, json)?;
        }
        Ok(())
    }
}

fn kept() -> Option<AppConfig> {
    let json = fs::read(data_dir().ok()?.join(COPY)).ok()?;
    let config: RuntimeConfig = serde_json::from_slice(&json).ok()?;
    config.resolve(false).ok()
}

fn given(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The token travels to this address: `secure` anywhere, `plain` only to this
/// computer and only in development. Errors don't quote it.
fn endpoint(raw: &str, secure: &str, plain: &str, local: bool) -> Result<String> {
    let url = Url::parse(raw).context("not a valid URL")?;
    let allowed =
        url.scheme() == secure || (local && url.scheme() == plain && is_this_computer(&url));
    ensure!(allowed, "it must use {secure}://");
    ensure!(
        is_bare(&url),
        "it can't include credentials, a query or a fragment"
    );
    Ok(url.into())
}

/// The origin of a local server, without a trailing slash.
fn local_site(raw: &str) -> Result<String> {
    let url = Url::parse(raw.trim()).ok().filter(|url| {
        url.scheme() == "http" && is_this_computer(url) && is_bare(url) && url.path() == "/"
    });
    match url {
        Some(url) => Ok(url.origin().ascii_serialization()),
        None => bail!("{LOCAL_SERVER_VAR} only takes http://localhost:<port>"),
    }
}

fn is_this_computer(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

fn is_bare(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_server_is_only_ever_this_computer() {
        for good in [
            "http://localhost:4310",
            "http://127.0.0.1:4310/",
            "http://[::1]:4310",
        ] {
            assert_eq!(local_site(good).unwrap(), good.trim_end_matches('/'));
        }
        for bad in [
            "",
            "localhost:4310",
            "https://localhost:4310",
            "http://localhost.example.test",
            "http://localhost@example.test",
            "http://192.168.1.10:4310",
            "http://localhost:4310/other",
            "http://localhost:4310/?a=b",
        ] {
            assert!(local_site(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plain_text_addresses_need_a_local_server() {
        let config = |ws_url: &str| RuntimeConfig {
            ws_url: Some(ws_url.into()),
            user_pool_id: Some("pool".into()),
            user_pool_client_id: Some("client".into()),
            tasks_url: Some("https://api.test/".into()),
        };
        let secure = config(" wss://ws.test/prod ").resolve(false).unwrap();
        assert_eq!(secure.ws_url, "wss://ws.test/prod");
        assert_eq!(secure.api_url.as_deref(), Some("https://api.test"));

        let local = config("ws://localhost:4310/ws");
        assert!(local.resolve(true).is_ok());
        assert!(local.resolve(false).is_err());
        assert!(config("ws://ws.test/prod").resolve(true).is_err());
        assert!(config("wss://ws.test/prod?a=b").resolve(false).is_err());
        assert!(config("").resolve(false).is_err());
    }
}
