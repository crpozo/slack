//! What the app and the process with a page of the web (`web/`, only on Linux) say to each
//! other: a JSON on each line, through its standard input and output.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What the window is. The first line it is told.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub width: i32,
    pub height: i32,
    /// Runs before anything of each document.
    pub script: Option<String>,
    /// Another origin whose pages may be framed in this one.
    pub frames: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToPage {
    /// Until the page has said something, and so listens, they wait.
    Post(Value),
    Focus,
    Hide,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FromPage {
    /// Each message of the page, as it is.
    Page(Value),
    CloseAsked,
    Failed(String),
}

/// `https://name:port` of an address as browsers write it. Compared whole, so that nothing
/// that only looks like the app's passes.
pub fn origin_of(url: &str) -> Option<&str> {
    let host = url.find("://")? + 3;
    let end = url[host..].find(['/', '\\', '?', '#']);
    Some(&url[..end.map_or(url.len(), |end| host + end)])
}

/// `window.chrome.webview`, as WebView2 gives it to a page: it is how the web app talks to this
/// one, on Windows and here. `post`: the name of a function that takes a text out of the page.
/// `deliver`: a name nobody else knows, both to bring a message in and to prove that one going
/// out is of the page and not of something framed in it.
pub fn port(post: &str, deliver: &str) -> String {
    const PORT: &str = r#"(() => {
  if (window.top !== window) return;
  const listeners = new Set();
  const post = POST;
  const webview = Object.freeze({
    postMessage: (message) => post(JSON.stringify({ key: KEY, message })),
    addEventListener: (type, listener) => { if (type === "message") listeners.add(listener); },
    removeEventListener: (type, listener) => { if (type === "message") listeners.delete(listener); },
  });
  const chrome = window.chrome ?? {};
  Object.defineProperty(chrome, "webview", { value: webview });
  if (!window.chrome) Object.defineProperty(window, "chrome", { value: chrome });
  Object.defineProperty(window, KEY, { value: (data) => {
    for (const listener of [...listeners]) listener({ data });
  } });
})();"#;
    PORT.replace("POST", post)
        .replace("KEY", &Value::from(deliver).to_string())
}

/// A message of the page, if it proves it is.
pub fn from_port(text: &str, deliver: &str) -> Option<Value> {
    #[derive(Deserialize)]
    struct Posted {
        key: String,
        message: Value,
    }
    let posted: Posted = serde_json::from_str(text).ok()?;
    (posted.key == deliver).then_some(posted.message)
}

/// What to run in the page for it to hear `message`.
pub fn delivery(message: &Value, deliver: &str) -> String {
    format!("window[{}]?.({message})", Value::from(deliver))
}

/// For [`port`].
pub fn secret_name() -> String {
    format!("app{:032x}", rand::random::<u128>())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_the_page_itself_is_heard() {
        let posted = r#"{"key":"app1","message":{"kind":"ready"}}"#;
        assert_eq!(from_port(posted, "app1"), Some(json!({ "kind": "ready" })));
        assert_eq!(from_port(posted, "app2"), None);
        assert_eq!(from_port(r#"{"kind":"session"}"#, "app1"), None);
        let told = delivery(&json!({ "kind": "go" }), "app1");
        assert_eq!(told, r#"window["app1"]?.({"kind":"go"})"#);
        assert_ne!(secret_name(), secret_name());
    }

    #[test]
    fn only_the_whole_origin_counts() {
        let app = Some("https://app.example");
        assert_eq!(origin_of("https://app.example/call/native?x=1"), app);
        assert_eq!(origin_of("https://app.example"), app);
        assert_eq!(
            origin_of("http://localhost:4310/call"),
            Some("http://localhost:4310")
        );
        for other in [
            "http://app.example/",
            "https://app.example:8443/",
            "https://app.example.evil.example/",
            "https://app.example@evil.example/",
            "https://evil.example/https://app.example/",
            "https://evil.example\\https://app.example/",
            "blob:https://app.example/1",
            "about:blank",
            "",
        ] {
            assert_ne!(origin_of(other), app, "{other}");
        }
    }
}
