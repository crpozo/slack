//! Signed URLs, to upload a file and to download it: asked for through the socket,
//! answered by an event. They are secrets: never logged.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::channel::oneshot;

use crate::model::{ClientAction, ServerEvent, error_text, is_usable_url};

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_KEPT: usize = 200;

#[derive(Clone, PartialEq, Eq)]
pub struct Signed {
    pub url: String,
    /// Where the file is, or will be, in the server's storage.
    pub key: String,
}

impl fmt::Debug for Signed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Signed { .. }")
    }
}

type Answer = Result<Signed, String>;

/// Its futures run on the [`Background`](crate::Background) thread: they need its clock.
#[derive(Clone)]
pub struct Presigner(Arc<Inner>);

struct Inner {
    send: Box<dyn Fn(ClientAction) + Send + Sync>,
    /// By request id.
    waiting: Mutex<HashMap<String, oneshot::Sender<Answer>>>,
    /// Download URLs still good, the oldest first.
    kept: Mutex<VecDeque<Kept>>,
}

struct Kept {
    key: String,
    download: Option<String>,
    url: String,
}

impl Presigner {
    /// `send`: hands the action to the connection. The connection's events go to
    /// [`Self::on_event`].
    pub fn new(send: impl Fn(ClientAction) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Inner {
            send: Box::new(send),
            waiting: Mutex::default(),
            kept: Mutex::default(),
        }))
    }

    /// Where to upload a new file of a conversation.
    pub async fn put(
        &self,
        channel_id: &str,
        name: &str,
        content_type: &str,
        size: u64,
    ) -> Result<Signed, String> {
        self.ask(|request_id| ClientAction::PresignPut {
            request_id,
            channel_id: channel_id.to_owned(),
            name: name.to_owned(),
            content_type: content_type.to_owned(),
            size,
        })
        .await
    }

    /// Where to download a file. `download`: the name to save it under; without it, the
    /// URL opens it in place.
    pub async fn get(&self, key: &str, download: Option<&str>) -> Result<String, String> {
        if let Some(url) = self.kept(key, download) {
            return Ok(url);
        }
        let signed = self
            .ask(|request_id| ClientAction::PresignGet {
                request_id,
                key: key.to_owned(),
                download: download.map(str::to_owned),
            })
            .await?;
        let mut kept = lock(&self.0.kept);
        if kept.len() == MAX_KEPT {
            kept.pop_front();
        }
        kept.push_back(Kept {
            key: key.to_owned(),
            download: download.map(str::to_owned),
            url: signed.url.clone(),
        });
        Ok(signed.url)
    }

    /// Whether the event was an answer to this, and nobody else's business.
    pub fn on_event(&self, event: &ServerEvent) -> bool {
        let (request_id, answer) = match event {
            ServerEvent::PresignResult {
                url,
                key,
                request_id,
            } => {
                let (url, key) = (url.clone(), key.clone());
                (request_id, Ok(Signed { url, key }))
            }
            ServerEvent::Error {
                code,
                message,
                request_id: Some(request_id),
            } => (request_id, Err(error_text(code, message.as_deref()))),
            _ => return false,
        };
        let waiting = lock(&self.0.waiting).remove(request_id);
        match waiting {
            Some(waiting) => {
                // It fails if whoever asked has given up.
                let _ = waiting.send(answer);
                true
            }
            // Too late, but still nobody else's.
            None => answer.is_ok(),
        }
    }

    fn kept(&self, key: &str, download: Option<&str>) -> Option<String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let mut kept = lock(&self.0.kept);
        kept.retain(|k| is_usable_url(&k.url, now.as_millis() as i64));
        kept.iter()
            .find(|k| k.key == key && k.download.as_deref() == download)
            .map(|k| k.url.clone())
    }

    async fn ask(&self, action: impl FnOnce(String) -> ClientAction) -> Answer {
        let request_id = ulid::Ulid::new().to_string();
        let (sender, answer) = oneshot::channel();
        {
            let mut waiting = lock(&self.0.waiting);
            // Those that gave up: timed out, or nobody wanted the file any more.
            waiting.retain(|_, sender| !sender.is_canceled());
            waiting.insert(request_id.clone(), sender);
        }
        (self.0.send)(action(request_id));
        match tokio::time::timeout(TIMEOUT, answer).await {
            Ok(Ok(answer)) => answer,
            _ => Err("The server didn't respond. Please try again.".into()),
        }
    }
}

/// Nothing panics while holding these.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn each_answer_reaches_whoever_asked() {
        let (sent, mut actions) = futures::channel::mpsc::unbounded();
        let presigner = Presigner::new(move |action| {
            let _ = sent.unbounded_send(action);
        });
        let answers = async {
            for refused in [false, true] {
                let action = futures::StreamExt::next(&mut actions).await;
                let Some(ClientAction::PresignGet { request_id, .. }) = action else {
                    panic!("not asked")
                };
                let event = if refused {
                    ServerEvent::Error {
                        code: "FILE_NOT_FOUND".into(),
                        message: None,
                        request_id: Some(request_id),
                    }
                } else {
                    ServerEvent::PresignResult {
                        url: "https://files.test/k".into(),
                        key: "k".into(),
                        request_id,
                    }
                };
                assert!(presigner.on_event(&event));
                // Somebody else's error isn't taken.
                assert!(!refused || !presigner.on_event(&event));
            }
        };
        let asked = async {
            // Without an expiry it isn't kept: asked for again.
            let first = presigner.get("k", None).await;
            (first, presigner.get("k", None).await)
        };
        let (_, (first, second)) = futures::join!(answers, asked);
        assert_eq!(first.as_deref(), Ok("https://files.test/k"));
        assert_eq!(second, Err("That file no longer exists.".to_owned()));
    }
}
