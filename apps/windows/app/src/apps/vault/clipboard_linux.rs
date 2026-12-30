//! Copying a password: it is wiped after a while unless something else was copied since. Under
//! Wayland what is copied stays in the program it comes from, which hands it over when it is
//! pasted: once it is wiped here, there is nothing to hand over.

use std::time::Duration;

use gpui::{App, ClipboardItem, Global, Subscription, Task, Window};
use slack_core::apps::vault::SHOWN_SECONDS;
use zeroize::Zeroizing;

/// The last password copied. Kept to know whether it is still what would be pasted.
struct Copied {
    _goes: Task<()>,
    _quitting: Subscription,
}

impl Global for Copied {}

/// `false`: the clipboard couldn't be used.
pub fn copy(password: &str, _: &Window, cx: &mut App) -> bool {
    let kept = Zeroizing::new(password.to_owned());
    cx.write_to_clipboard(ClipboardItem::new_string(password.to_owned()));
    let last = kept.clone();
    let _goes = cx.spawn(async move |cx| {
        let shown = Duration::from_secs(SHOWN_SECONDS);
        cx.background_executor().timer(shown).await;
        cx.update(|cx| wipe(&kept, cx));
    });
    // Nobody would wipe it afterwards.
    let _quitting = cx.on_app_quit(move |cx| {
        wipe(&last, cx);
        std::future::ready(())
    });
    cx.set_global(Copied { _goes, _quitting });
    true
}

/// Unless something else was copied since.
fn wipe(password: &str, cx: &mut App) {
    let there = cx.read_from_clipboard().and_then(|item| item.text());
    if there.is_some_and(|text| text == password) {
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    }
}
