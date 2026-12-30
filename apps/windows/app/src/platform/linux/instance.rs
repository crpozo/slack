//! One copy of the app per person signed in: the first one has a name on the session's bus, and
//! the others ask it to show itself.

use std::sync::{Arc, Mutex, PoisonError};

use futures::channel::mpsc::UnboundedSender;
use futures::executor::block_on;
use zbus::fdo::{RequestNameFlags, RequestNameReply};

use super::bus;
use crate::platform::{Activation, TrayEvent};

const NAME: &str = "ec.mindfultech.slack.native";
/// Against a server on this computer it is another app: it runs beside the real one.
const NAME_LOCAL: &str = "ec.mindfultech.slack.native.local";
const PATH: &str = "/ec/mindfultech/slack/native";

/// What was asked before anyone listened, and who listens now.
#[derive(Default)]
struct Asked {
    waiting: Option<Activation>,
    sender: Option<UnboundedSender<TrayEvent>>,
}

#[derive(Clone, Default)]
struct Shows(Arc<Mutex<Asked>>);

#[zbus::interface(name = "ec.mindfultech.slack.native")]
impl Shows {
    /// `token`: the right to be in front, or nothing.
    fn show(&self, token: String) {
        let activation = Some(token).filter(|token| !token.is_empty());
        let mut asked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &asked.sender {
            Some(sender) => {
                let _ = sender.unbounded_send(TrayEvent::Open(activation));
            }
            None => asked.waiting = Some(activation),
        }
    }
}

#[zbus::proxy(
    interface = "ec.mindfultech.slack.native",
    default_path = "/ec/mindfultech/slack/native"
)]
trait FirstCopy {
    fn show(&self, token: &str) -> zbus::Result<()>;
}

/// This is the only copy. It holds until the process ends, not until it is dropped.
pub struct Instance {
    shows: Shows,
}

/// `None`: another one runs, and it was asked to show itself.
pub fn acquire() -> Option<Instance> {
    let shows = Shows::default();
    match block_on(is_first(shows.clone())) {
        Ok(false) => None,
        Ok(true) => Some(Instance { shows }),
        Err(err) => {
            log::warn!("couldn't tell whether the app is already open: {err}");
            Some(Instance { shows })
        }
    }
}

async fn is_first(shows: Shows) -> zbus::Result<bool> {
    let name = match std::env::var_os(slack_core::config::LOCAL_SERVER_VAR) {
        Some(_) => NAME_LOCAL,
        None => NAME,
    };
    let bus = bus::session().await?;
    // In place before the name: whoever finds the name may call at once.
    bus.object_server().at(PATH, shows).await?;
    let flags = RequestNameFlags::DO_NOT_QUEUE;
    match bus.request_name_with_flags(name, flags).await {
        Ok(RequestNameReply::Exists) | Err(zbus::Error::NameTaken) => {}
        Ok(_) => return Ok(true),
        Err(err) => return Err(err),
    }
    // The person just opened this copy, so it may hand over the right to be in front.
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let first = FirstCopyProxy::builder(&bus)
        .destination(name)
        .build()
        .await?;
    first.show(&token).await?;
    Ok(false)
}

impl Instance {
    /// Sends [`TrayEvent::Open`] each time the app is opened again, also if that
    /// happened before this call.
    pub fn on_show(&self, sender: UnboundedSender<TrayEvent>) {
        let mut asked = self.shows.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(activation) = asked.waiting.take() {
            let _ = sender.unbounded_send(TrayEvent::Open(activation));
        }
        asked.sender = Some(sender);
    }
}

/// The Tauri app (apps/desktop) was never made for Linux.
pub fn old_app_running() -> bool {
    false
}
