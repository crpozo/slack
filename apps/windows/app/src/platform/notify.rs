//! Notifications: Windows' own, which GPUI knows how to make.

use gpui::{App, SystemNotification, SystemNotificationResponse};

use super::Activation;

/// `clicked`: a notification, or one of its buttons. Once, before any of them.
pub fn install(
    cx: &mut App,
    clicked: impl Fn(SystemNotificationResponse, Activation, &mut App) + 'static,
) {
    cx.on_system_notification_response(move |response, cx| clicked(response, None, cx));
}

/// It takes the place of the one with the same tag.
pub fn show(notification: SystemNotification, cx: &mut App) {
    cx.show_system_notification(notification);
}

pub fn dismiss(tag: &str, cx: &mut App) {
    cx.dismiss_system_notification(tag).detach();
}
