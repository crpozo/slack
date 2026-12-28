//! The PIN: its four boxes, the screen that keeps the Vault closed until it is right, and the
//! pop-up that asks for it anywhere else.

use std::time::Duration;

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, ParentElement as _, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    px,
};
use slack_core::apps::vault::{PIN_LENGTH, PinStatus, Refused, Unlocked, pin_problem};
use zeroize::Zeroizing;

use super::ask;
use super::hello::{self, Hello};
use super::lock::Lock;
use crate::apps::Host;
use crate::assets::{Icon, icon};
use crate::chat::now_ms;
use crate::theme::{self, color, tint};
use crate::ui::{handle_of, kit, when};

// --- The four boxes ----------------------------------------------------------------------

pub enum PinEvent {
    Changed,
    /// The fourth digit.
    Full,
    /// Nobody else had a use for that key.
    Escape,
}

/// Its own field, and not one of text: those keep copies of what is written, to undo it.
pub struct Pin {
    digits: Zeroizing<String>,
    focus: FocusHandle,
    off: bool,
    wrong: bool,
}

impl EventEmitter<PinEvent> for Pin {}

/// With room for all of it from the start: growing would leave a copy behind.
fn no_digits() -> Zeroizing<String> {
    Zeroizing::new(String::with_capacity(PIN_LENGTH))
}

impl Pin {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            digits: no_digits(),
            focus: cx.focus_handle().tab_stop(true),
            off: false,
            wrong: false,
        }
    }

    pub fn value(&self) -> Zeroizing<String> {
        self.digits.clone()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    /// Without saying so to who listens.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.digits = no_digits();
        cx.notify();
    }

    /// `off`: it can't be written now. `wrong`: in red.
    pub fn set(&mut self, off: bool, wrong: bool, cx: &mut Context<Self>) {
        if (self.off, self.wrong) != (off, wrong) {
            (self.off, self.wrong) = (off, wrong);
            cx.notify();
        }
    }

    fn pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, held) = (&event.keystroke, event.keystroke.modifiers);
        if key.key == "escape" {
            return cx.emit(PinEvent::Escape);
        }
        if self.off {
            return;
        }
        let shortcut = held.control || held.alt || held.platform;
        if key.key == "backspace" {
            self.digits.pop();
        } else if key.key == "v" && held.control && !held.alt {
            let Some(copied) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                return;
            };
            let copied = Zeroizing::new(copied);
            let digits = copied.chars().filter(char::is_ascii_digit);
            self.digits = no_digits();
            self.digits.extend(digits.take(PIN_LENGTH));
        } else if let (false, Some(digit)) = (shortcut, digit_of(key)) {
            if self.digits.len() < PIN_LENGTH {
                self.digits.push(digit);
            }
        } else {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
        cx.emit(PinEvent::Changed);
        if self.digits.len() == PIN_LENGTH {
            cx.emit(PinEvent::Full);
        }
    }
}

/// `None`: any other key.
fn digit_of(key: &Keystroke) -> Option<char> {
    let only = |text: &str| {
        let mut chars = text.chars();
        let first = chars.next()?;
        (first.is_ascii_digit() && chars.next().is_none()).then_some(first)
    };
    only(&key.key).or_else(|| only(key.key_char.as_deref()?))
}

impl Render for Pin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filled = self.digits.len();
        let here = self.focus.is_focused(window) && !self.off;
        let boxes = (0..PIN_LENGTH).map(|ix| {
            let edge = match () {
                () if self.wrong => tint(theme::DANGER, 0.7),
                () if here && ix == filled => color(theme::ACCENT),
                () => color(theme::BORDER),
            };
            div()
                .w(px(48.))
                .h(px(56.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .border_1()
                .border_color(edge)
                .bg(color(theme::BACKGROUND))
                .text_size(px(24.))
                .children((ix < filled).then_some("•"))
        });
        div()
            .id("pin")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::pressed))
            .on_click(cx.listener(|this, _, window, cx| this.focus(window, cx)))
            .flex()
            .gap_3()
            .cursor_pointer()
            .opacity(if self.off { 0.6 } else { 1. })
            .children(boxes)
    }
}

fn badge(glyph: Icon) -> Div {
    div()
        .size(px(56.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(16.))
        .border_1()
        .border_color(tint(theme::PRIMARY, 0.4))
        .bg(tint(theme::PRIMARY, 0.15))
        .child(icon(glyph, 26.).text_color(color(theme::ACCENT)))
}

// --- The closed Vault --------------------------------------------------------------------

/// Nothing of the Vault is seen until the PIN is right. The first time it is chosen here,
/// twice. The server closes it for a while after five wrong ones.
pub struct Door {
    host: Host,
    lock: Entity<Lock>,
    pin: Entity<Pin>,
    /// `None`: not known yet.
    status: Option<PinStatus>,
    unreachable: Option<String>,
    /// The PIN being chosen, while it is written again.
    first: Option<Zeroizing<String>>,
    busy: bool,
    error: Option<String>,
    locked_until: Option<i64>,
    lifts: Option<Task<()>>,
    /// Absent if this computer can't tell its owner.
    hello: Option<Hello>,
    /// The PIN was right, and the next time it could be the fingerprint.
    offer: Option<Unlocked>,
    _looks: Task<()>,
    _typed: Subscription,
}

impl Door {
    pub fn new(
        host: Host,
        lock: Entity<Lock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pin = cx.new(Pin::new);
        pin.update(cx, |pin, cx| pin.focus(window, cx));
        let _typed = cx.subscribe(&pin, |this, _, event, cx| match event {
            PinEvent::Changed => {
                if this.error.take().is_some() {
                    this.sync(cx);
                }
            }
            PinEvent::Full => this.submit(cx),
            PinEvent::Escape => {}
        });
        // Asking Windows takes a moment.
        let look = cx.background_executor().spawn(async { Hello::look() });
        let _looks = cx.spawn(async move |this, cx| {
            let hello = look.await;
            let _ = this.update(cx, |this, cx| {
                this.hello = hello;
                cx.notify();
            });
        });
        let mut this = Self {
            host,
            lock,
            pin,
            status: None,
            unreachable: None,
            first: None,
            busy: false,
            error: None,
            locked_until: None,
            lifts: None,
            hello: None,
            offer: None,
            _looks,
            _typed,
        };
        this.look(cx);
        this
    }

    /// Whether there is a PIN, and whether it can be tried.
    fn look(&mut self, cx: &mut Context<Self>) {
        let api = self.host.api.clone();
        let work = async move { api.vault_pin_status().await };
        ask(&self.host, work, cx, |this, answer, cx| {
            match answer {
                Ok(status) => {
                    this.unreachable = None;
                    if let Some(until) = status.locked_until {
                        this.shut_until(until, cx);
                    }
                    this.status = Some(status);
                }
                Err(no) => this.unreachable = Some(no.says(when::time_of)),
            }
            this.sync(cx);
        });
    }

    /// The boxes, as everything else is.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let off = self.busy || self.locked_until.is_some();
        let wrong = self.error.is_some();
        self.pin.update(cx, |pin, cx| pin.set(off, wrong, cx));
        cx.notify();
    }

    fn shut_until(&mut self, until: i64, cx: &mut Context<Self>) {
        let left = u64::try_from(until - now_ms()).unwrap_or(0);
        self.locked_until = Some(until);
        self.lifts = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(left))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.lifts = None;
                this.locked_until = None;
                this.sync(cx);
            });
        }));
    }

    fn creating(&self) -> bool {
        self.status.as_ref().is_some_and(|status| !status.has_pin)
    }

    /// To write it again.
    fn again(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.error = error;
        self.pin.update(cx, |pin, cx| pin.clear(cx));
        self.sync(cx);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.locked_until.is_some() || self.status.is_none() {
            return;
        }
        let (creating, pin) = (self.creating(), self.pin.read(cx).value());
        if creating {
            match self.first.take() {
                None => {
                    let problem = pin_problem(&pin).map(str::to_owned);
                    if problem.is_none() {
                        self.first = Some(pin);
                    }
                    return self.again(problem, cx);
                }
                Some(first) if first != pin => {
                    let says = "The PINs don't match. Choose your PIN again.";
                    return self.again(Some(says.into()), cx);
                }
                Some(_) => {}
            }
        }
        self.busy = true;
        self.error = None;
        self.sync(cx);
        let api = self.host.api.clone();
        let work = async move {
            match creating {
                true => api.vault_set_pin(pin).await,
                false => api.vault_unlock(pin).await,
            }
        };
        ask(&self.host, work, cx, move |this, answer, cx| {
            this.busy = false;
            match answer {
                Ok(open) => this.opened(open, cx),
                Err(no) => {
                    this.refused(&no, cx);
                    // It may have been chosen somewhere else.
                    if creating {
                        this.look(cx);
                    }
                }
            }
        });
    }

    fn refused(&mut self, no: &Refused, cx: &mut Context<Self>) {
        if let Some(until) = no.locked_until {
            self.shut_until(until, cx);
        }
        self.again(Some(no.says(when::time_of)), cx);
    }

    fn opened(&mut self, open: Unlocked, cx: &mut Context<Self>) {
        self.again(None, cx);
        let known = self.passkeys();
        let offers = self.hello.as_ref().is_some_and(|it| it.offers(known));
        match offers {
            true => {
                self.offer = Some(open);
                cx.notify();
            }
            false => self.let_in(open, cx),
        }
    }

    fn let_in(&mut self, open: Unlocked, cx: &mut Context<Self>) {
        self.lock.update(cx, |lock, cx| lock.open(open, cx));
    }

    // --- The fingerprint -----------------------------------------------------------------

    fn passkeys(&self) -> &[String] {
        let known = self.status.as_ref();
        known.map_or(&[][..], |status| &status.passkeys[..])
    }

    fn fingerprint(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (false, Some(owner)) = (self.busy, handle_of(window)) else {
            return;
        };
        self.busy = true;
        self.error = None;
        self.sync(cx);
        let work = hello::unlock(self.host.api.clone(), owner);
        ask(&self.host, work, cx, |this, answer, cx| {
            this.busy = false;
            match answer {
                Ok(Some(open)) => this.let_in(open, cx),
                // The person thought better of it.
                Ok(None) => {}
                Err(no) => this.error = Some(no.says(when::time_of)),
            }
            this.sync(cx);
        });
    }

    fn enroll(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (false, Some(owner), Some(open)) = (self.busy, handle_of(window), self.offer.clone())
        else {
            return;
        };
        self.busy = true;
        self.sync(cx);
        let me = self.host.chat.read(cx).store.me().clone();
        let work = hello::enroll(self.host.api.clone(), open, owner, me.user_id, me.email);
        ask(&self.host, work, cx, |this, _, cx| {
            // Set up or not, the PIN was right and goes on working.
            this.busy = false;
            this.sync(cx);
            if let Some(open) = this.offer.take() {
                this.let_in(open, cx);
            }
        });
    }

    fn decline(&mut self, cx: &mut Context<Self>) {
        if let (false, Some(open)) = (self.busy, self.offer.take()) {
            hello::decline();
            self.let_in(open, cx);
        }
    }

    // --- Drawing -------------------------------------------------------------------------

    fn offered(&self, cx: &Context<Self>) -> Div {
        let yes = match self.busy {
            true => "Waiting for your fingerprint…",
            false => "Use fingerprint on this device",
        };
        card()
            .child(badge(Icon::Fingerprint))
            .child(words(
                "Open the Vault with your fingerprint?",
                "Next time, Touch ID (or this device's own unlock) opens the Vault here instead \
                 of the PIN. Your PIN keeps working, and is what other devices ask for.",
            ))
            .child(
                kit::off_if(self.busy, kit::primary("enroll", yes))
                    .w_full()
                    .justify_center()
                    .on_click(cx.listener(|this, _, window, cx| this.enroll(window, cx))),
            )
            .child(
                kit::link("not-now", "Not now")
                    .on_click(cx.listener(|this, _, _, cx| this.decline(cx))),
            )
    }

    fn closed(&self, cx: &Context<Self>) -> Div {
        let creating = self.creating();
        let title = match (&self.status, creating, &self.first) {
            (None, ..) => "Vault",
            (_, true, None) => "Create your Vault PIN",
            (_, true, Some(_)) => "Confirm your Vault PIN",
            _ => "Enter your Vault PIN",
        };
        let about = match creating {
            true => "4 digits that open the Vault and every password in it. Avoid 1234 or 0000.",
            false => {
                "The Vault is locked. Your PIN opens it, and is asked again for each password."
            }
        };
        let boxes = match (&self.unreachable, &self.status) {
            (Some(error), _) => div()
                .text_center()
                .text_color(color(theme::DANGER))
                .child(error.clone()),
            (None, None) => div().h(px(56.)),
            (None, Some(_)) => div().child(self.pin.clone()),
        };
        let (tone, says) = match self.locked_until {
            Some(until) => (
                theme::WARNING,
                Some(format!(
                    "Too many wrong PINs. Try again at {}.",
                    when::time_of(until)
                )),
            ),
            None => (theme::DANGER, self.error.clone()),
        };
        let here = self.hello.as_ref();
        let finger = here.is_some_and(|it| it.opens(self.passkeys())) && !creating;
        card()
            .child(badge(Icon::Lock))
            .child(words(title, about))
            .child(boxes)
            .child(
                div()
                    .min_h(px(20.))
                    .text_center()
                    .text_color(color(tone))
                    .children(says),
            )
            .children(finger.then(|| {
                kit::off_if(self.busy, kit::primary("finger", "Unlock with fingerprint"))
                    .w_full()
                    .justify_center()
                    .on_click(cx.listener(|this, _, window, cx| this.fingerprint(window, cx)))
            }))
            .children(
                (self.status.is_some() && !creating)
                    .then(|| kit::small("Forgot your PIN? An admin can reset it for you.")),
            )
    }
}

fn card() -> Div {
    kit::card()
        .w(px(384.))
        .max_w_full()
        .p_8()
        .flex()
        .flex_col()
        .items_center()
        .gap_4()
}

fn words(title: &'static str, about: &'static str) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .text_center()
        .child(
            div()
                .text_size(px(19.))
                .font_weight(FontWeight::BOLD)
                .child(title),
        )
        .child(kit::muted(about))
}

impl Render for Door {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inside = match self.offer {
            Some(_) => self.offered(cx),
            None => self.closed(cx),
        };
        div()
            .size_full()
            .p_4()
            .flex()
            .items_center()
            .justify_center()
            .child(inside)
    }
}

// --- Asking for it anywhere else ---------------------------------------------------------

pub enum PromptEvent {
    /// The Vault is open now.
    Opened,
    Close,
}

/// A pop-up that asks for the PIN before something of the Vault's.
pub struct PinPrompt {
    host: Host,
    lock: Entity<Lock>,
    title: String,
    pin: Entity<Pin>,
    busy: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _typed: Subscription,
}

impl EventEmitter<PromptEvent> for PinPrompt {}

impl PinPrompt {
    pub fn new(
        host: Host,
        lock: Entity<Lock>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pin = cx.new(Pin::new);
        pin.update(cx, |pin, cx| pin.focus(window, cx));
        let _typed = cx.subscribe(&pin, |this, _, event, cx| match event {
            PinEvent::Changed => {
                this.error = None;
                this.sync(cx);
            }
            PinEvent::Full => this.submit(cx),
            PinEvent::Escape => cx.emit(PromptEvent::Close),
        });
        Self {
            host,
            lock,
            title,
            pin,
            busy: false,
            error: None,
            scroll: ScrollHandle::new(),
            _typed,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let (off, wrong) = (self.busy, self.error.is_some());
        self.pin.update(cx, |pin, cx| pin.set(off, wrong, cx));
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let pin = self.pin.read(cx).value();
        if self.busy || pin.len() != PIN_LENGTH {
            return;
        }
        self.busy = true;
        self.error = None;
        self.sync(cx);
        let api = self.host.api.clone();
        let work = async move { api.vault_unlock(pin).await };
        ask(&self.host, work, cx, |this, answer, cx| {
            this.busy = false;
            this.pin.update(cx, |pin, cx| pin.clear(cx));
            match answer {
                Ok(open) => {
                    this.lock.update(cx, |lock, cx| lock.open(open, cx));
                    cx.emit(PromptEvent::Opened);
                }
                Err(no) => this.error = Some(no.says(when::time_of)),
            }
            this.sync(cx);
        });
    }
}

impl Render for PinPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = !self.busy && self.pin.read(cx).value().len() == PIN_LENGTH;
        let yes = if self.busy { "Checking…" } else { "Unlock" };
        let buttons = vec![
            kit::quiet("pin-no", "Cancel")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEvent::Close)))
                .into_any_element(),
            kit::off_if(!ready, kit::primary("pin-yes", yes))
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                .into_any_element(),
        ];
        let body = div()
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .child(kit::muted("Enter your Vault PIN to continue."))
            .child(self.pin.clone())
            .child(
                div()
                    .min_h(px(20.))
                    .text_center()
                    .text_color(color(theme::DANGER))
                    .children(self.error.clone()),
            );
        let view = cx.weak_entity();
        kit::dialog(
            self.title.clone(),
            400.,
            &self.scroll,
            body,
            buttons,
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(PromptEvent::Close));
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_digit_is_written() {
        let pressed = |key: &str, typed: Option<&str>| {
            digit_of(&Keystroke {
                key: key.into(),
                key_char: typed.map(str::to_owned),
                ..Keystroke::default()
            })
        };
        assert_eq!(pressed("4", Some("4")), Some('4'));
        // A keyboard whose digits need Shift.
        assert_eq!(pressed("&", Some("1")), Some('1'));
        assert_eq!(pressed("a", Some("a")), None);
        assert_eq!(pressed("f1", None), None);
        assert_eq!(pressed("enter", None), None);
    }
}
