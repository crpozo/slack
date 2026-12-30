//! The settings, as the web's `SettingsModal.tsx`: the name, the notifications, the devices of
//! the calls with the camera to look at, and the password.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, canvas, div, px,
    relative,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::Background;
use slack_core::model::Role;
use slack_core::session::Session;
use zeroize::Zeroizing;

use super::modal::{self, Modal, muted, quiet_button};
use super::spot::Spot;
use super::{avatar, button, open_link};
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent};
use crate::platform::sound;
use crate::settings::Settings;
use crate::theme::{self, color, tint};
use crate::webapps::{Device, Devices, WebApps, WebEvent, Which};
use std::sync::Arc;

const MAX_NAME: usize = 40;
const MIN_PASSWORD: usize = 8;
const MAX_PASSWORD: usize = 256;
/// The server says nothing for this long: the name didn't change.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often moving the volume plays what it sounds like.
const LISTEN: Duration = Duration::from_millis(250);

pub enum PreferencesEvent {
    Close,
    /// The people of the team and their roles, in the web's window.
    Team,
}

/// The list of devices that is unfolded.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choosing {
    Microphone,
    Camera,
}

struct Password {
    current: Entity<InputState>,
    new: Entity<InputState>,
    again: Entity<InputState>,
    shown: bool,
    busy: bool,
    /// What happened, and whether it is good.
    says: Option<(String, bool)>,
    _typed: [Subscription; 3],
}

pub struct Preferences {
    chat: Entity<Chat>,
    background: Background,
    session: Option<Arc<Session>>,
    web: Option<Entity<WebApps>>,
    name: Entity<InputState>,
    saving: Option<Task<()>>,
    error: Option<String>,
    devices: Option<Devices>,
    choosing: Option<Choosing>,
    password: Option<Password>,
    /// Where the volume's bar is, to know what a click on it means.
    bar: Rc<Cell<Bounds<Pixels>>>,
    listened: Option<Instant>,
    camera: Spot,
    /// The camera goes in the settings themselves.
    inside: bool,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PreferencesEvent> for Preferences {}

impl Preferences {
    /// Closes the list of microphones or cameras. False: none was open.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.choosing.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    pub fn new(
        chat: Entity<Chat>,
        background: Background,
        session: Option<Arc<Session>>,
        web: Option<Entity<WebApps>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = &chat.read(cx).store;
        let current = store.name_of(&store.me().user_id);
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("How should others see you?");
            input.set_value(current, window, cx);
            input
        });
        let mut _subscriptions = vec![
            cx.subscribe(&chat, |this, _, event, cx| {
                if matches!(event, ChatEvent::Sidebar) && this.saving.is_some() && !this.renamed(cx)
                {
                    cx.emit(PreferencesEvent::Close);
                }
            }),
            cx.subscribe(&name, |this, _, event, cx| match event {
                InputEvent::PressEnter { .. } => this.save(cx),
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        if let Some(web) = &web {
            _subscriptions.push(cx.subscribe(web, |this, _, event, cx| {
                this.devices = match event {
                    WebEvent::Devices(devices) => Some(devices.clone()),
                    WebEvent::DevicesGone => None,
                    _ => return,
                };
                cx.notify();
            }));
        }
        let parent = super::handle_of(window);
        if let (Some(web), Some(_)) = (&web, parent) {
            web.update(cx, |web, cx| web.open_devices(parent, cx));
        }
        Self {
            chat,
            background,
            session,
            web,
            name,
            saving: None,
            error: None,
            devices: None,
            choosing: None,
            password: None,
            bar: Rc::default(),
            listened: None,
            camera: Spot::default(),
            inside: parent.is_some(),
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    // --- The name ----------------------------------------------------------------------------

    fn written(&self, cx: &Context<Self>) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    /// What is written isn't the name yet.
    fn renamed(&self, cx: &Context<Self>) -> bool {
        let store = &self.chat.read(cx).store;
        store.name_of(&store.me().user_id) != self.written(cx)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        if !self.renamed(cx) {
            return cx.emit(PreferencesEvent::Close);
        }
        let name = self.written(cx);
        if name.is_empty() || name.chars().count() > MAX_NAME {
            self.error = Some(format!("Use between 1 and {MAX_NAME} characters."));
            return cx.notify();
        }
        self.chat.update(cx, |chat, _| chat.rename_me(name));
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                this.error = Some("The server didn't respond. Please try again.".into());
                cx.notify();
            });
        }));
        cx.notify();
    }

    // --- The volume --------------------------------------------------------------------------

    fn turn_volume(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let bar = self.bar.get();
        if bar.size.width <= px(0.) || !cx.global::<Settings>().sounds {
            return;
        }
        let part = f32::from(at.x - bar.left()) / f32::from(bar.size.width);
        // By steps of 5 %, as in the web.
        let volume = (part.clamp(0., 1.) * 20.).round() / 20.;
        if volume != cx.global::<Settings>().volume {
            Settings::change(cx, |s| s.volume = volume);
            cx.notify();
        }
        if self.listened.is_none_or(|at| at.elapsed() >= LISTEN) {
            self.listened = Some(Instant::now());
            sound::message(volume);
        }
    }

    // --- The password ------------------------------------------------------------------------

    fn open_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |label: &'static str| {
            cx.new(|cx| InputState::new(window, cx).placeholder(label).masked(true))
        };
        let (current, new, again) = (
            field("Current password"),
            field("New password"),
            field("Confirm password"),
        );
        current.update(cx, |input, cx| input.focus(window, cx));
        let _typed = [&current, &new, &again].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.change_password(window, cx),
                InputEvent::Change => {
                    if let Some(password) = &mut this.password {
                        password.says = None;
                    }
                    cx.notify();
                }
                _ => {}
            })
        });
        self.password = Some(Password {
            current,
            new,
            again,
            shown: false,
            busy: false,
            says: None,
            _typed,
        });
        cx.notify();
    }

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(password) = &mut self.password else {
            return;
        };
        let value = |input: &Entity<InputState>| Zeroizing::new(input.read(cx).value().to_string());
        let (current, new, again) = (
            value(&password.current),
            value(&password.new),
            value(&password.again),
        );
        let problem = match () {
            () if password.busy => return,
            () if current.is_empty() => Some("Enter your current password."),
            () => problem_of(&new, &again, &current),
        };
        if let Some(problem) = problem {
            password.says = Some((problem.into(), false));
            return cx.notify();
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        password.busy = true;
        password.says = None;
        let answer = self
            .background
            .run(async move { session.change_password(current, new).await });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(password) = &mut this.password else {
                    return;
                };
                password.busy = false;
                password.says = Some(match answer {
                    Ok(Ok(())) => {
                        for input in [&password.current, &password.new, &password.again] {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        let done = "Your password was changed. Use it the next time you sign in.";
                        (done.into(), true)
                    }
                    Ok(Err(err)) => (err.0, false),
                    Err(_) => ("Couldn't change your password.".into(), false),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------------

    fn profile(&self, cx: &Context<Self>) -> AnyElement {
        let store = &self.chat.read(cx).store;
        let email = store.me().email.clone();
        let written = self.written(cx);
        let shown = if written.is_empty() { &email } else { &written };
        section("Profile")
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_3()
                    .child(avatar(shown, true, 44.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(small("Display name"))
                            .child(boxed().child(Input::new(&self.name))),
                    ),
            )
            .child(small(format!(
                "This is what your team sees in messages and the sidebar. Your email ({email}) \
                 doesn't change."
            )))
            .children(self.error.clone().map(|error| told(error, false)))
            .into_any_element()
    }

    fn notifications(&self, cx: &Context<Self>) -> AnyElement {
        let settings = cx.global::<Settings>();
        let volume = settings.volume;
        let test = div()
            .id("play-test")
            .flex_none()
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(theme::ACCENT))
            .child("Play test")
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                sound::message(cx.global::<Settings>().volume);
            }));
        let bounds = self.bar.clone();
        let bar = div()
            .id("volume")
            .relative()
            .h(px(20.))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .bg(color(theme::BORDER))
                    .child(
                        div()
                            .h_full()
                            .w(relative(volume))
                            .rounded_full()
                            .bg(color(theme::PRIMARY)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .left(relative(volume))
                            .ml(px(-7.))
                            .size(px(14.))
                            .rounded_full()
                            .bg(color(theme::PRIMARY)),
                    ),
            )
            .child(
                canvas(move |at, _, _| bounds.set(at), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.turn_volume(event.position, cx)
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.turn_volume(event.position, cx);
                }
            }));
        section("Notifications")
            .child(
                switch(
                    "notifications",
                    "Notifications",
                    "Your computer tells you about direct messages, private channels and @mentions \
                     while you're away.",
                    settings.notifications,
                    None,
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    Settings::change(cx, |s| s.notifications = !s.notifications);
                    cx.notify();
                })),
            )
            .child(
                switch(
                    "sounds",
                    "Play notification sounds",
                    "Ringing for calls and a knock for new messages in other conversations.",
                    settings.sounds,
                    Some(test.into_any_element()),
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    Settings::change(cx, |s| s.sounds = !s.sounds);
                    cx.notify();
                })),
            )
            .child(
                row_box()
                    .flex_col()
                    .items_stretch()
                    .gap_1()
                    .opacity(if settings.sounds { 1. } else { 0.5 })
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(strong("Notification volume"))
                            .child(small(format!("{:.0} %", volume * 100.))),
                    )
                    .child(bar),
            )
            .into_any_element()
    }

    fn device(
        &self,
        which: Choosing,
        label: &'static str,
        list: &[Device],
        chosen: &str,
        cx: &Context<Self>,
    ) -> Div {
        let (id, key) = match which {
            Choosing::Microphone => ("microphone", "audioInputId"),
            Choosing::Camera => ("camera", "videoInputId"),
        };
        let name = |ix: usize, device: &Device| match device.label.is_empty() {
            true => format!("{label} {}", ix + 1),
            false => device.label.clone(),
        };
        let found = list.iter().enumerate().find(|(_, d)| d.id == chosen);
        let shown = match (chosen.is_empty(), found) {
            (true, _) => "System default".to_owned(),
            (_, Some((ix, device))) => name(ix, device),
            _ => "Saved device (not connected)".to_owned(),
        };
        let open = self.choosing == Some(which);
        let option = |ix: usize, text: String, value: String| {
            let current = value == chosen;
            div()
                .id((id, ix))
                .px_3()
                .h(px(34.))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .children(current.then(|| icon(Icon::Check, 14.).text_color(color(theme::ACCENT))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choosing = None;
                    if let Some(web) = &this.web {
                        web.read(cx).choose_device(key, &value);
                    }
                    cx.notify();
                }))
        };
        let all = std::iter::once(("System default".to_owned(), String::new())).chain(
            list.iter()
                .enumerate()
                .map(|(ix, device)| (name(ix, device), device.id.clone())),
        );
        let options = open.then(|| {
            let options = all
                .enumerate()
                .map(|(ix, (text, value))| option(ix, text, value));
            div()
                .border_t_1()
                .border_color(color(theme::BORDER))
                .children(options.collect::<Vec<_>>())
        });
        div().child(small(label)).child(
            div()
                .mt_1()
                .rounded_md()
                .border_1()
                .border_color(color(if open { theme::ACCENT } else { theme::BORDER }))
                .bg(color(theme::BACKGROUND))
                .overflow_hidden()
                .child(
                    div()
                        .id(id)
                        .px_3()
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .child(div().flex_1().min_w_0().truncate().child(shown))
                        .child(icon(
                            if open {
                                Icon::ChevronUp
                            } else {
                                Icon::ChevronDown
                            },
                            15.,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choosing = match open {
                                true => None,
                                false => Some(which),
                            };
                            cx.notify();
                        })),
                )
                .children(options),
        )
    }

    /// Where the camera would be, if it can't be inside: it opens when it is asked for, with
    /// the lists of what there is.
    fn outside(&self, open: bool, cx: &Context<Self>) -> AnyElement {
        let says = div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .items_center()
            .justify_center()
            .text_center()
            .text_size(px(12.))
            .text_color(gpui::rgba(0xffffffb0));
        if open {
            return says
                .child("The camera is in its own window. Close it when you're done.")
                .into_any_element();
        }
        let look = button("look-at-the-camera", "Choose camera and microphone").on_click(
            cx.listener(|this, _, _, cx| {
                if let Some(web) = &this.web {
                    web.update(cx, |web, cx| web.open_devices(None, cx));
                }
            }),
        );
        says.child(look)
            .child("They open in a window, with what your camera sees.")
            .into_any_element()
    }

    fn devices(&self, cx: &Context<Self>) -> AnyElement {
        let known = self.devices.clone().unwrap_or_default();
        let hardware = known.hardware;
        let ready = self.devices.is_some();
        let camera =
            div()
                .w(px(360.))
                .h(px(202.))
                .bg(gpui::rgb(0x0e0d12))
                .child(match self.inside {
                    true => self.camera.hole().into_any_element(),
                    false => self.outside(ready, cx),
                });
        section("Audio & Video")
            .child(self.device(
                Choosing::Microphone,
                "Microphone",
                &known.microphones,
                &known.audio_input_id,
                cx,
            ))
            .child(self.device(
                Choosing::Camera,
                "Camera",
                &known.cameras,
                &known.video_input_id,
                cx,
            ))
            .child(camera)
            .child(small(
                "Used for calls. A change applies to your next call or when you turn your \
                 camera back on.",
            ))
            .child(
                switch(
                    "hardware",
                    "Use the graphics card for call video",
                    "Less work for the processor. Turn it off if others see your video badly. \
                     Applies to your next call.",
                    hardware,
                    None,
                )
                .opacity(if ready { 1. } else { 0.5 })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let (true, Some(web)) = (ready, &this.web) {
                        web.read(cx).set_hardware(!hardware);
                    }
                })),
            )
            .into_any_element()
    }

    fn password(&self, cx: &Context<Self>) -> AnyElement {
        let Some(password) = &self.password else {
            return section("Password")
                .child(div().flex().child(
                    quiet_button("change-password", "Change password").on_click(
                        cx.listener(|this, _, window, cx| this.open_password(window, cx)),
                    ),
                ))
                .into_any_element();
        };
        let (new, again) = (
            Zeroizing::new(password.new.read(cx).value().to_string()),
            Zeroizing::new(password.again.read(cx).value().to_string()),
        );
        let shown = password.shown;
        let show = div()
            .id("show-passwords")
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(color(theme::ACCENT))
            .child(if shown { "Hide them" } else { "Show them" })
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(password) = &mut this.password {
                    password.shown = !password.shown;
                    let masked = !password.shown;
                    for input in [&password.current, &password.new, &password.again] {
                        input.update(cx, |input, cx| input.set_masked(masked, window, cx));
                    }
                }
                cx.notify();
            }));
        section("Password")
            .child(boxed().child(Input::new(&password.current)))
            .child(boxed().child(Input::new(&password.new)))
            .child(boxed().child(Input::new(&password.again)))
            .child(show)
            .child(rules(&new, &again))
            .children(password.says.clone().map(|(text, good)| told(text, good)))
            .child(
                div().flex().child(
                    button(
                        "change-it",
                        if password.busy {
                            "Changing…"
                        } else {
                            "Change password"
                        },
                    )
                    .opacity(if password.busy { 0.6 } else { 1. })
                    .on_click(cx.listener(|this, _, window, cx| this.change_password(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn rest(&self, cx: &Context<Self>) -> AnyElement {
        let admin = self.chat.read(cx).store.me().role == Role::Admin;
        let team = admin.then(|| {
            section("Admin").child(
                row_box()
                    .id("team")
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .child(div().flex_1().min_w_0().child(strong("Team")).child(small(
                        "Invite people as Staff or Admin, and change their roles.",
                    )))
                    .child(icon(Icon::ChevronRight, 16.))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PreferencesEvent::Team))),
            )
        });
        div()
            .children(team)
            .child(
                div()
                    .pt_4()
                    .flex()
                    .justify_between()
                    .child(small(concat!("Version ", env!("CARGO_PKG_VERSION"))))
                    .child(
                        div()
                            .id("in-browser")
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(color(theme::ACCENT))
                            .child("Open in browser")
                            .on_click(|_, _, cx| open_link(&format!("{}/app", super::SITE), cx)),
                    ),
            )
            .into_any_element()
    }
}

/// What a new password needs, ticked off as it is met.
pub(super) fn rules(new: &str, again: &str) -> Div {
    let rules = [
        (new.chars().count() >= MIN_PASSWORD, "At least 8 characters"),
        (
            !new.is_empty() && new.trim() == new,
            "No space at the start or end",
        ),
        (!again.is_empty() && again == new, "Both passwords match"),
    ];
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(rules.map(|(met, text)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(match met {
                    true => icon(Icon::Check, 13.)
                        .text_color(color(theme::ONLINE))
                        .into_any_element(),
                    false => div()
                        .w(px(13.))
                        .flex()
                        .justify_center()
                        .child(small("·"))
                        .into_any_element(),
                })
                .child(small(text))
        }))
}

/// Why a new password can't be used, by Cognito's rules and the web's.
pub(super) fn problem_of(new: &str, again: &str, current: &str) -> Option<&'static str> {
    if new.chars().count() < MIN_PASSWORD {
        Some("Use at least 8 characters.")
    } else if new.chars().count() > MAX_PASSWORD {
        Some("Use at most 256 characters.")
    } else if new.trim() != new {
        Some("Passwords can't start or end with a space.")
    } else if new != again {
        Some("The passwords don't match.")
    } else if new == current {
        Some("Choose a password different from your current one.")
    } else {
        None
    }
}

fn section(title: &'static str) -> Div {
    div().pb_5().flex().flex_col().gap_2().child(
        div()
            .text_size(px(15.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    )
}

fn strong(text: &'static str) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(text)
}

fn small(text: impl Into<gpui::SharedString>) -> Div {
    muted(text).text_size(px(12.)).line_height(px(17.))
}

fn boxed() -> Div {
    div()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(color(theme::BORDER))
        .bg(color(theme::BACKGROUND))
}

fn row_box() -> Div {
    div()
        .px_3()
        .py(px(10.))
        .flex()
        .items_center()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
}

fn told(text: String, good: bool) -> Div {
    let tone = if good { theme::ONLINE } else { theme::DANGER };
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(tint(tone, 0.4))
        .bg(tint(tone, 0.1))
        .child(text)
}

/// A setting that is on or off: all of it is the button.
fn switch(
    id: &'static str,
    title: &'static str,
    about: &'static str,
    on: bool,
    more: Option<AnyElement>,
) -> Stateful<Div> {
    let knob = div()
        .size(px(18.))
        .rounded_full()
        .bg(color(theme::BACKGROUND));
    let track = div()
        .flex_none()
        .w(px(42.))
        .h(px(24.))
        .p(px(3.))
        .flex()
        .rounded_full()
        .bg(color(if on { theme::PRIMARY } else { theme::BORDER }));
    row_box()
        .id(id)
        .cursor_pointer()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(strong(title))
                .child(small(about))
                .children(more),
        )
        .child(match on {
            true => track.justify_end().child(knob),
            false => track.child(knob),
        })
}

impl Render for Preferences {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div()
            .child(self.profile(cx))
            .child(self.notifications(cx))
            .child(self.devices(cx))
            .child(self.password(cx))
            .child(self.rest(cx));
        let save = button(
            "save-settings",
            if self.saving.is_some() {
                "Saving…"
            } else {
                "Save"
            },
        )
        .opacity(if self.saving.is_some() { 0.6 } else { 1. })
        .on_click(cx.listener(|this, _, _, cx| this.save(cx)));
        let cancel = quiet_button("cancel-settings", "Cancel")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PreferencesEvent::Close)));
        let (view, web) = (cx.weak_entity(), self.web.as_ref().map(Entity::downgrade));
        let settle = self.camera.settle(false, move |place, cx| {
            if let Some(web) = &web {
                let _ = web.update(cx, |web, _| web.place(Which::Devices, place));
            }
        });
        let modal = modal::render(
            Modal {
                title: "Settings".into(),
                width: 560.,
                scroll: self.scroll.clone(),
                tabs: None,
                body: body.into_any_element(),
                height: None,
                buttons: vec![cancel.into_any_element(), save.into_any_element()],
            },
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(PreferencesEvent::Close));
            },
        );
        div().size_full().child(modal).child(settle)
    }
}

#[cfg(test)]
mod tests {
    use super::problem_of;

    #[test]
    fn a_new_password_follows_the_rules() {
        assert!(problem_of("corta", "corta", "x").is_some());
        assert!(problem_of(" con espacio ", " con espacio ", "x").is_some());
        assert!(problem_of("inventada-1", "inventada-2", "x").is_some());
        assert!(problem_of("inventada-1", "inventada-1", "inventada-1").is_some());
        assert!(problem_of("contraseñá", "contraseñá", "x").is_none());
    }
}
