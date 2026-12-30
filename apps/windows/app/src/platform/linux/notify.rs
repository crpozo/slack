//! Notifications, asked of the desktop over D-Bus. GPUI's own on Linux can't replace one nor
//! take it away, and keep a thread for each.

use std::collections::HashMap;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{StreamExt as _, select_biased};
use gpui::{App, Global, SharedString, SystemNotification, SystemNotificationResponse};
use zbus::Variant;

use super::bus;
use crate::platform::Activation;
use crate::updates::APP_ID;

/// What a click on the notification itself is called.
const DEFAULT: &str = "default";
/// It stays until it is answered.
const CRITICAL: u8 = 2;
const NORMAL: u8 = 1;

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Variant<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    fn close_notification(&self, id: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;

    /// Just before the one above: the right to be in front.
    #[zbus(signal)]
    fn activation_token(&self, id: u32, activation_token: String) -> zbus::Result<()>;
}

enum Command {
    Show(SystemNotification),
    Dismiss(SharedString),
}

struct Notifier(UnboundedSender<Command>);

impl Global for Notifier {}

/// `clicked`: a notification, or one of its buttons. Once, before any of them.
pub fn install(
    cx: &mut App,
    clicked: impl Fn(SystemNotificationResponse, Activation, &mut App) + 'static,
) {
    let (sender, commands) = unbounded();
    let (answers, mut answered) = unbounded();
    cx.set_global(Notifier(sender));
    cx.background_executor()
        .spawn(async move {
            if let Err(err) = run(commands, answers).await {
                log::warn!("no notifications: {err}");
            }
        })
        .detach();
    cx.spawn(async move |cx| {
        while let Some((response, activation)) = answered.next().await {
            cx.update(|cx| clicked(response, activation, cx));
        }
    })
    .detach();
}

/// It takes the place of the one with the same tag.
pub fn show(notification: SystemNotification, cx: &mut App) {
    send(Command::Show(notification), cx);
}

pub fn dismiss(tag: &str, cx: &mut App) {
    send(Command::Dismiss(tag.to_owned().into()), cx);
}

fn send(command: Command, cx: &mut App) {
    if let Some(notifier) = cx.try_global::<Notifier>() {
        let _ = notifier.0.unbounded_send(command);
    }
}

type Answer = (SystemNotificationResponse, Activation);

async fn run(
    mut commands: UnboundedReceiver<Command>,
    answers: UnboundedSender<Answer>,
) -> zbus::Result<()> {
    let server = NotificationsProxy::new(&bus::session().await?).await?;
    let mut actions = server.receive_action_invoked().await?.fuse();
    let mut tokens = server.receive_activation_token().await?.fuse();
    // Also those that have been closed: that may be told before the click that closed them, and
    // taking the place of one that isn't there does no harm.
    let mut shown: HashMap<SharedString, u32> = HashMap::new();
    let mut activation: Option<(u32, String)> = None;
    loop {
        // In this order: the right to be in front comes before the click it is for.
        select_biased! {
            command = commands.next() => match command {
                Some(Command::Show(notification)) => {
                    let before = shown.get(&notification.tag).copied().unwrap_or(0);
                    match ask(&server, &notification, before).await {
                        Ok(id) => {
                            shown.insert(notification.tag, id);
                        }
                        Err(err) => log::warn!("a notification wasn't shown: {err}"),
                    }
                }
                Some(Command::Dismiss(tag)) => {
                    if let Some(id) = shown.remove(&tag) {
                        // It fails if it is gone already.
                        let _ = server.close_notification(id).await;
                    }
                }
                None => return Ok(()),
            },
            signal = tokens.select_next_some() => {
                let signal = signal.args()?;
                activation = Some((signal.id, signal.activation_token));
            },
            signal = actions.select_next_some() => {
                let signal = signal.args()?;
                // The signal is for everyone: it may be another app's.
                let Some(tag) = tag_of(&shown, signal.id) else { continue };
                let activation = activation.take().filter(|(id, _)| *id == signal.id);
                let action = signal.action_key;
                let response = SystemNotificationResponse {
                    tag,
                    action_id: (action != DEFAULT).then(|| action.into()),
                };
                let _ = answers.unbounded_send((response, activation.map(|(_, token)| token)));
            },
            complete => return Ok(()),
        }
    }
}

fn tag_of(shown: &HashMap<SharedString, u32>, id: u32) -> Option<SharedString> {
    let mut shown = shown.iter();
    shown.find_map(|(tag, shown)| (*shown == id).then(|| tag.clone()))
}

async fn ask(
    server: &NotificationsProxy<'_>,
    notification: &SystemNotification,
    before: u32,
) -> zbus::Result<u32> {
    let mut actions = vec![DEFAULT, "Open"];
    for action in &notification.actions {
        actions.extend([action.id.as_ref(), action.label.as_ref()]);
    }
    // One with something to answer waits for the answer.
    let urgency = match notification.actions.is_empty() {
        true => NORMAL,
        false => CRITICAL,
    };
    let hints = HashMap::from([
        ("desktop-entry", APP_ID.into()),
        ("urgency", urgency.into()),
        // The app makes its own.
        ("suppress-sound", true.into()),
    ]);
    server
        .notify(
            "MindfulTech Slack",
            before,
            "mindfultech-slack",
            &notification.title,
            &escaped(&notification.body),
            &actions,
            hints,
            -1,
        )
        .await
}

/// The body is markup, and what is in it was written by other people.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::escaped;

    #[test]
    fn a_message_is_never_markup() {
        assert_eq!(
            escaped(r#"a <b>& <a href="x">"#),
            r#"a &lt;b&gt;&amp; &lt;a href="x"&gt;"#
        );
    }
}
