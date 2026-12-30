//! Music in company: the rooms, and the player of the one this person is in, which goes on over
//! whatever they do next. The web's `MusicView.tsx` and `MusicPlayer.tsx`. The sound is
//! YouTube's own player, in a small browser that exists only while one is in a room.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, DispatchPhase, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, canvas, div, point,
    px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use serde_json::{Value, json};
use slack_core::api::ApiError;
use slack_core::apps::music::{
    Control, HEARTBEAT_SECONDS, MAX_ROOM_NAME, OneRoom, REACTIONS, Room, Rooms, Track, Updated,
    who_moved,
};
use slack_core::dates::now_ms;
use slack_core::model::Role;

use super::tasks::keep_to;
use super::{AppEvent, Host, Page};
use crate::assets::{Icon, icon};
use crate::chat::ChatEvent;
use crate::settings::Settings;
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, muted, small, strong};
use crate::ui::spot::Spot;
use crate::ui::{Cover, frame, handle_of};
use crate::webapps::{WebApps, WebEvent, Which};

/// How wide the player is, and how tall the picture.
const WIDTH: f32 = 320.;
const PICTURE: f32 = 180.;
const MARGIN: f32 = 16.;
/// Moved less than this, it was a click.
const SLACK: f32 = 5.;

pub enum MusicEvent {
    Toast(String),
    /// To the rooms.
    Open,
}

/// Where the song is, by YouTube's player.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Now {
    seconds: f64,
    duration: f64,
    /// It should sound and it doesn't.
    held: bool,
}

/// The player, held by its bar.
#[derive(Clone, Copy)]
struct Drag {
    /// Where it was taken, in the window and inside of it.
    from: Point<Pixels>,
    held: Point<Pixels>,
    /// It has moved: letting it go isn't a click.
    moves: bool,
}

/// The rooms as the server last said, and the one this person is in. It lives as long as the
/// session, once the music has been opened.
pub struct Music {
    host: Host,
    web: Option<Entity<WebApps>>,
    /// The player goes over a hole left here, and not in a window of its own.
    inside: bool,
    rooms: Vec<Room>,
    loaded: bool,
    error: Option<String>,
    joined: Option<String>,
    /// The server's clock minus this one.
    offset: i64,
    busy: bool,
    now: Now,
    /// The track the player was told to play.
    playing: String,
    /// Folded, the music goes on without its picture.
    folded: bool,
    at: Option<Point<Pixels>>,
    drag: Option<Drag>,
    /// Where the pointer went down last.
    pressed: Point<Pixels>,
    spot: Spot,
    _alive: Option<Task<()>>,
    _events: Vec<Subscription>,
}

impl EventEmitter<MusicEvent> for Music {}

impl Music {
    pub fn new(host: Host, web: Option<Entity<WebApps>>, cx: &mut Context<Self>) -> Self {
        let mut _events = vec![cx.subscribe(&host.chat, |this, _, event, cx| match event {
            ChatEvent::App(kind, event) if kind == "music.updated" => {
                if let Ok(updated) = serde_json::from_value(Value::clone(event)) {
                    this.updated(updated, cx);
                }
            }
            // What happened meanwhile wasn't heard.
            ChatEvent::Back => this.load(cx),
            _ => {}
        })];
        if let Some(web) = &web {
            _events.push(cx.subscribe(web, |this, _, event, cx| match event {
                WebEvent::Music(message) => this.said(message, cx),
                WebEvent::MusicGone => this.leave(cx),
                _ => {}
            }));
        }
        // A menu or a pop-up opened over it, or closed: the picture makes room.
        _events.push(cx.observe_global::<Cover>(|this, cx| {
            if this.joined.is_some() {
                cx.notify();
            }
        }));
        let at = cx.global::<Settings>().music_place;
        Self {
            host,
            web,
            inside: true,
            rooms: Vec::new(),
            loaded: false,
            error: None,
            joined: None,
            offset: 0,
            busy: false,
            now: Now::default(),
            playing: String::new(),
            folded: false,
            at: at.map(|(x, y)| point(px(x), px(y))),
            drag: None,
            pressed: Point::default(),
            spot: Spot::default(),
            _alive: None,
            _events,
        }
    }

    fn room(&self) -> Option<&Room> {
        let joined = self.joined.as_ref()?;
        self.rooms.iter().find(|room| room.room_id == *joined)
    }

    fn leads(&self, room: &Room, cx: &App) -> bool {
        let me = self.host.chat.read(cx).store.me();
        room.is_led_by(&me.user_id, me.role)
    }

    // --- The server ------------------------------------------------------------------------

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = self.host.api.clone();
        self.host.clone().ask(
            async move { api.music().await },
            cx,
            |this, answer: Result<Rooms, _>, cx| {
                this.loaded = true;
                match answer {
                    Ok(answer) => {
                        this.error = None;
                        this.offset = answer.server_now - now_ms();
                        this.rooms = answer.rooms;
                        if this.joined.is_some() && this.room().is_none() {
                            this.end(cx);
                        }
                        this.follow(cx);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            },
        );
    }

    fn took(&mut self, answer: OneRoom, cx: &mut Context<Self>) {
        self.offset = answer.server_now - now_ms();
        self.put(answer.room);
        self.follow(cx);
        cx.notify();
    }

    fn put(&mut self, room: Room) {
        match self.rooms.iter_mut().find(|it| it.room_id == room.room_id) {
            Some(it) => *it = room,
            None => self.rooms.push(room),
        }
    }

    fn updated(&mut self, updated: Updated, cx: &mut Context<Self>) {
        if let Some(reaction) = updated.reaction {
            // Only of the room one is in; the page draws it over the picture.
            if self.joined.as_ref() == Some(&reaction.room_id) {
                self.tell(
                    &json!({ "kind": "react", "emoji": reaction.emoji, "name": reaction.name }),
                    cx,
                );
            }
            return;
        }
        if updated.server_now > 0 {
            self.offset = updated.server_now - now_ms();
        }
        if let Some(removed) = updated.removed {
            self.rooms.retain(|room| room.room_id != removed);
            if self.joined.as_ref() == Some(&removed) {
                self.end(cx);
            }
        }
        if let Some(room) = updated.room {
            let before = self.room().filter(|it| it.room_id == room.room_id);
            let moved = before.and_then(|it| who_moved(&it.listeners, &room.listeners));
            if let Some(moved) = moved {
                cx.emit(MusicEvent::Toast(format!("🎵 {moved}")));
            }
            self.put(room);
            self.follow(cx);
        }
        cx.notify();
    }

    fn control(&self, room_id: &str, control: Control<'static>, cx: &mut Context<Self>) {
        let (api, id) = (self.host.api.clone(), room_id.to_owned());
        self.host.clone().ask(
            async move { api.control_room(&id, control).await },
            cx,
            Self::done,
        );
    }

    /// The same, about something with a name of its own.
    /// `then`: once it is done, and only if it is.
    fn control_with(
        &self,
        room_id: &str,
        what: String,
        control: for<'a> fn(&'a str) -> Control<'a>,
        then: impl FnOnce(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (api, id) = (self.host.api.clone(), room_id.to_owned());
        self.host.clone().ask(
            async move { api.control_room(&id, control(&what)).await },
            cx,
            |this, answer, cx| {
                if answer.is_ok() {
                    then(cx);
                }
                this.done(answer, cx);
            },
        );
    }

    fn done(&mut self, answer: Result<OneRoom, ApiError>, cx: &mut Context<Self>) {
        match answer {
            Ok(answer) => self.took(answer, cx),
            Err(err) => cx.emit(MusicEvent::Toast(err.message)),
        }
    }

    fn enter(
        &mut self,
        asked: impl Future<Output = Result<OneRoom, ApiError>> + Send + 'static,
        then: impl FnOnce(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        cx.notify();
        let left = self.joined.clone();
        let api = self.host.api.clone();
        let asked = async move {
            if let Some(left) = left {
                let _ = api.leave_room(&left).await;
            }
            asked.await
        };
        self.host.clone().ask(asked, cx, |this, answer, cx| {
            this.busy = false;
            if let Ok(answer) = &answer {
                this.end(cx);
                this.joined = Some(answer.room.room_id.clone());
                this.stay(cx);
                then(cx);
            }
            this.done(answer, cx);
            cx.notify();
        });
    }

    fn join(&mut self, room_id: &str, cx: &mut Context<Self>) {
        let (api, id) = (self.host.api.clone(), room_id.to_owned());
        self.enter(async move { api.join_room(&id).await }, |_| {}, cx);
    }

    fn create(
        &mut self,
        name: String,
        then: impl FnOnce(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let api = self.host.api.clone();
        self.enter(async move { api.create_room(&name).await }, then, cx);
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.joined.clone() else {
            return;
        };
        self.end(cx);
        let api = self.host.api.clone();
        self.host.clone().ask(
            async move { api.leave_room(&id).await },
            cx,
            |this, answer, cx| {
                if let Ok(answer) = answer {
                    this.took(answer, cx);
                }
            },
        );
    }

    fn remove(&mut self, room_id: &str, cx: &mut Context<Self>) {
        let (api, id) = (self.host.api.clone(), room_id.to_owned());
        let gone = id.clone();
        self.host.clone().ask(
            async move { api.remove_room(&id).await },
            cx,
            move |this, answer, cx| match answer {
                Ok(()) => {
                    this.rooms.retain(|room| room.room_id != gone);
                    if this.joined.as_ref() == Some(&gone) {
                        this.end(cx);
                    }
                    cx.notify();
                }
                Err(err) => cx.emit(MusicEvent::Toast(err.message)),
            },
        );
    }

    /// "Still here", every minute while one is in a room.
    fn stay(&mut self, cx: &mut Context<Self>) {
        self._alive = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(HEARTBEAT_SECONDS))
                    .await;
                let told = this.update(cx, |this, cx| {
                    let Some(id) = this.joined.clone() else {
                        return;
                    };
                    let api = this.host.api.clone();
                    this.host.clone().ask(
                        async move { api.join_room(&id).await },
                        cx,
                        |this, answer, cx| match answer {
                            Ok(answer) => this.took(answer, cx),
                            // The room is gone, or the network: the list says which.
                            Err(_) => this.load(cx),
                        },
                    );
                });
                if told.is_err() {
                    break;
                }
            }
        }));
    }

    // --- YouTube's player --------------------------------------------------------------------

    /// Nothing plays any more here.
    fn end(&mut self, cx: &mut Context<Self>) {
        self.joined = None;
        self.playing.clear();
        self.now = Now::default();
        self._alive = None;
        if let Some(web) = &self.web {
            web.update(cx, |web, _| web.stop_music());
        }
        cx.notify();
    }

    fn tell(&self, message: &Value, cx: &App) {
        if let Some(web) = &self.web {
            web.read(cx).tell_music(message);
        }
    }

    /// Tells the player what the room says: it keeps itself on the room's clock.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(room) = self.room() else { return };
        let track = room.track().cloned();
        let id = track.as_ref().map(|it| it.id.clone()).unwrap_or_default();
        if id != self.playing {
            self.playing = id;
            self.now = Now::default();
        }
        self.sync(cx);
    }

    fn sync(&self, cx: &App) {
        let Some(room) = self.room() else { return };
        let track = room.track();
        self.tell(
            &json!({
                "kind": "room",
                "videoId": track.map(|it| it.video_id.as_str()),
                "trackId": track.map(|it| it.id.as_str()),
                "playing": room.playing,
                "positionMs": room.position_ms,
                // On this computer's clock.
                "at": room.at - self.offset,
                "volume": cx.global::<Settings>().music_volume,
            }),
            cx,
        );
    }

    fn said(&mut self, message: &Value, cx: &mut Context<Self>) {
        match message["kind"].as_str() {
            Some("ready") => self.sync(cx),
            Some("now") => {
                let number = |key: &str| message[key].as_f64().unwrap_or_default();
                let now = Now {
                    seconds: number("time"),
                    duration: number("duration"),
                    held: message["held"] == true,
                };
                let seen = self.host.chat.read(cx).is_active() && !self.folded;
                let draws = now != self.now && (seen || now.held != self.now.held);
                self.now = now;
                if draws {
                    cx.notify();
                }
            }
            Some("ended") => {
                let track = message["trackId"].as_str().unwrap_or_default().to_owned();
                if let Some(id) = self.joined.clone() {
                    let api = self.host.api.clone();
                    // Whoever says it first moves everyone on: the others are refused, in silence.
                    self.host.clone().ask(
                        async move { api.control_room(&id, Control::Ended(&track)).await },
                        cx,
                        |this, answer, cx| {
                            if let Ok(answer) = answer {
                                this.took(answer, cx);
                            }
                        },
                    );
                }
            }
            _ => {}
        }
    }

    fn set_volume(&mut self, volume: u8, cx: &mut Context<Self>) {
        Settings::change(cx, |s| s.music_volume = volume);
        self.tell(&json!({ "kind": "volume", "volume": volume }), cx);
        cx.notify();
    }

    // --- The player, over everything -----------------------------------------------------------

    fn bar(&self, room: &Room, cx: &Context<Self>) -> AnyElement {
        let song = room
            .track()
            .map_or("Sin canciones todavía", |track| track.title.as_str());
        let (glyph, says) = match self.folded {
            true => (Icon::ChevronUp, "Mostrar el reproductor"),
            false => (Icon::ChevronDown, "Minimizar el reproductor"),
        };
        div()
            .id("music-bar")
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_2()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.drag = Some(Drag {
                        from: event.position,
                        held: event.position - this.corner(window),
                        moves: false,
                    });
                    cx.notify();
                }),
            )
            .child(icon(Icon::Music, 16.).text_color(color(theme::ACCENT)))
            .child(
                div()
                    .id("music-rooms")
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .child(strong(room.name.clone()).truncate())
                    .child(small(song.to_owned()).truncate())
                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                        if !this.moved(event) {
                            cx.emit(MusicEvent::Open);
                        }
                    })),
            )
            .child(
                kit::tool("fold-music", glyph, says).on_click(cx.listener(|this, _, _, cx| {
                    this.folded = !this.folded;
                    cx.notify();
                })),
            )
            .child(
                kit::tool("leave-music", Icon::LogOut, "Salir de la sala")
                    .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
            )
            .into_any_element()
    }

    fn picture(&self, room: &Room, leads: bool) -> AnyElement {
        let frame = div()
            .w_full()
            .h(px(PICTURE))
            .bg(gpui::rgb(0x000000))
            .text_color(gpui::rgba(0xffffffb0));
        let track = room.track();
        if track.is_some() && self.inside {
            return frame.child(self.spot.hole()).into_any_element();
        }
        frame
            .p_4()
            .flex()
            .items_center()
            .justify_center()
            .text_center()
            .text_size(px(12.))
            .child(match leads {
                _ if track.is_some() => "El video está en su propia ventana.",
                true => "Agrega un enlace de YouTube en la sala para empezar.",
                false => "El DJ aún no ha puesto música.",
            })
            .into_any_element()
    }

    fn controls(&self, room: &Room, leads: bool, cx: &Context<Self>) -> AnyElement {
        let id = room.room_id.clone();
        let (seconds, duration) = (self.now.seconds, self.now.duration);
        let part = match duration > 0. {
            true => (seconds / duration) as f32,
            false => 0.,
        };
        let view = cx.weak_entity();
        let seek_id = id.clone();
        let line = kit::slider(
            "music-at",
            part,
            leads && duration > 0.,
            move |part, _, cx| {
                let ms = (f64::from(part) * duration * 1000.) as i64;
                let _ = view.update(cx, |this, cx| {
                    this.now.seconds = f64::from(part) * duration;
                    this.control(&seek_id, Control::Seek(ms), cx);
                    cx.notify();
                });
            },
        );
        let volume = f32::from(cx.global::<Settings>().music_volume) / 100.;
        let view = cx.weak_entity();
        let loudness = kit::live_slider("music-volume", volume, move |part, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.set_volume((part * 100.).round() as u8, cx)
            });
        });
        let act = |button: &'static str,
                   glyph: Icon,
                   says: &'static str,
                   on: bool,
                   what: fn() -> Control<'static>| {
            let id = id.clone();
            kit::off_if(
                !on,
                kit::tool(button, glyph, says).on_click(cx.listener(move |this, _, _, cx| {
                    if on {
                        this.control(&id, what(), cx);
                    }
                })),
            )
        };
        let buttons = leads.then(|| {
            let some = room.track().is_some();
            let play = match room.playing {
                true => act(
                    "music-pause",
                    Icon::Pause,
                    "Pausar para todos",
                    some,
                    || Control::Pause,
                ),
                false => act(
                    "music-play",
                    Icon::Play,
                    "Reproducir para todos",
                    some,
                    || Control::Play,
                ),
            };
            let next = act(
                "music-next",
                Icon::SkipForward,
                "Siguiente canción",
                room.queue.len() > 1,
                || Control::Next,
            );
            div().flex().child(play).child(next)
        });
        let reactions = REACTIONS.iter().enumerate().map(|(ix, emoji)| {
            let id = id.clone();
            div()
                .id(("react", ix))
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_size(px(17.))
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(*emoji)
                .on_click(
                    cx.listener(move |this, _, _, cx| this.control(&id, Control::React(emoji), cx)),
                )
        });
        let names: Vec<&str> = room.listeners.iter().map(|it| it.name.as_str()).collect();
        let unit = match names.len() {
            1 => "persona escuchando",
            _ => "personas escuchando",
        };
        let mut who = format!("DJ: {} · {} {unit}", room.dj_name, names.len());
        if !names.is_empty() {
            who = format!("{who}: {}", names.join(", "));
        }
        div()
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(small(clock(seconds)))
                    .child(line)
                    .child(small(match duration > 0. {
                        true => clock(duration),
                        false => "--:--".into(),
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(buttons)
                    .child(div().flex_1())
                    .child(icon(Icon::Speaker, 16.))
                    .child(div().w(px(110.)).child(loudness)),
            )
            .child(div().flex().justify_between().children(reactions))
            .child(small(who))
            .into_any_element()
    }

    /// Whether a click is the end of moving it.
    fn moved(&self, event: &ClickEvent) -> bool {
        let gone = event.position() - self.pressed;
        f32::from(gone.x).abs() + f32::from(gone.y).abs() > SLACK
    }

    fn on_move(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        let gone = to - drag.from;
        // A few pixels are a click with a shaky hand.
        drag.moves |= f32::from(gone.x).abs() + f32::from(gone.y).abs() > SLACK;
        if drag.moves {
            self.at = Some(to - drag.held);
            cx.notify();
        }
    }

    fn on_drop(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        self.pressed = drag.from;
        if drag.moves {
            let at = self.corner(window);
            self.at = Some(at);
            let kept = Some((f32::from(at.x), f32::from(at.y)));
            Settings::change(cx, |s| s.music_place = kept);
        }
        cx.notify();
    }

    /// While it is held, the pointer counts wherever it is.
    fn follow_pointer(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        self.drag?;
        let view = cx.weak_entity();
        Some(
            canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    let moved = view.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = moved.update(cx, |this, cx| this.on_move(event.position, cx));
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = view.update(cx, |this, cx| this.on_drop(window, cx));
                        }
                    });
                },
            )
            .absolute()
            .size(px(0.)),
        )
    }

    /// Where its corner is: where it was left, inside the window; or at its bottom right.
    fn corner(&self, window: &Window) -> Point<Pixels> {
        let all = frame::page(window).size;
        let tall = if self.folded { 60. } else { 420. };
        let far = (
            (f32::from(all.width) - WIDTH - 8.).max(8.),
            (f32::from(all.height) - tall - 8.).max(8.),
        );
        match self.at {
            Some(at) => point(
                px(f32::from(at.x).clamp(8., far.0)),
                px(f32::from(at.y).clamp(8., far.1)),
            ),
            None => point(px(far.0 - MARGIN + 8.), px(far.1 - 90.)),
        }
    }
}

fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Render for Music {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = div().absolute().inset_0();
        let Some(room) = self.room().cloned() else {
            return all;
        };
        // The player's window is a child of this one: made once this one is known.
        let parent = handle_of(window);
        self.inside = parent.is_some();
        if let Some(web) = &self.web {
            web.update(cx, |web, cx| web.start_music(parent, cx));
        }
        let leads = self.leads(&room, cx);
        let at = self.corner(window);
        let web = self.web.as_ref().map(Entity::downgrade);
        let covered = Cover::any(cx);
        let settle = self.spot.settle(covered, move |place, cx| {
            if let Some(web) = &web {
                let _ = web.update(cx, |web, _| web.place(Which::Music, place));
            }
        });
        let open = (!self.folded).then(|| {
            let held = self.now.held.then(|| {
                kit::link("music-held", "▶ Toca para escuchar")
                    .px_3()
                    .pt_2()
                    .on_click(
                        cx.listener(|this, _, _, cx| this.tell(&json!({ "kind": "press" }), cx)),
                    )
            });
            div()
                .child(self.picture(&room, leads))
                .children(held)
                .child(self.controls(&room, leads, cx))
        });
        let player = div()
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(px(WIDTH))
            .occlude()
            .overflow_hidden()
            .rounded(px(14.))
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .shadow_lg()
            .child(self.bar(&room, cx))
            .children(open);
        all.child(player)
            .children(self.follow_pointer(cx))
            .child(settle)
    }
}

// --- The rooms -------------------------------------------------------------------------------

pub struct MusicPage {
    music: Entity<Music>,
    name: Entity<InputState>,
    /// The link being pasted in each room one leads.
    links: HashMap<String, (Entity<InputState>, Subscription)>,
    /// The room that will be deleted if they press again.
    sure: Option<String>,
    scroll: ScrollHandle,
    _events: [Subscription; 2],
}

impl EventEmitter<AppEvent> for MusicPage {}

impl Page for MusicPage {}

/// Empties a field, once what was in it is done: if it can't be, it stays to be put right.
fn empties(field: &Entity<InputState>, window: &Window) -> impl FnOnce(&mut App) + 'static {
    let (field, window) = (field.clone(), window.window_handle());
    move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            field.update(cx, |input, cx| input.set_value("", window, cx));
        });
    }
}

impl MusicPage {
    pub fn new(music: Entity<Music>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = kit::input(
            "Nombre de la sala: Viernes de rock, Foco, Lo-fi…",
            "",
            window,
            cx,
        );
        let _events = [
            cx.observe(&music, |_, _, cx| cx.notify()),
            cx.subscribe_in(&name, window, |this, name, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.create(window, cx),
                InputEvent::Change => {
                    keep_to(name, MAX_ROOM_NAME, window, cx);
                    cx.notify();
                }
                _ => {}
            }),
        ];
        music.update(cx, |music, cx| music.load(cx));
        Self {
            music,
            name,
            links: HashMap::new(),
            sure: None,
            scroll: ScrollHandle::new(),
            _events,
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() || self.music.read(cx).busy {
            return;
        }
        let done = empties(&self.name, window);
        self.music
            .update(cx, |music, cx| music.create(name, done, cx));
    }

    fn add(&mut self, room_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((link, _)) = self.links.get(room_id) else {
            return;
        };
        let url = link.read(cx).value().trim().to_owned();
        if url.is_empty() {
            return;
        }
        let done = empties(link, window);
        self.music.update(cx, |music, cx| {
            music.control_with(room_id, url, |it| Control::Add(it), done, cx)
        });
    }

    fn link_of(
        &mut self,
        room_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some((link, _)) = self.links.get(room_id) {
            return link.clone();
        }
        let link = kit::input("Pega un enlace de YouTube…", "", window, cx);
        let id = room_id.to_owned();
        let typed = cx.subscribe_in(&link, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.add(&id, window, cx);
            }
        });
        self.links.insert(room_id.to_owned(), (link.clone(), typed));
        link
    }

    fn song(
        &self,
        ix: usize,
        room: &Room,
        track: &Track,
        leads: bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let on = room.track_id.as_ref() == Some(&track.id);
        let act = |glyph: Icon, says: &'static str, what: for<'a> fn(&'a str) -> Control<'a>| {
            let (room_id, id) = (room.room_id.clone(), track.id.clone());
            kit::tool(says, glyph, says).on_click(cx.listener(move |this, _, _, cx| {
                let id = id.clone();
                this.music.update(cx, |music, cx| {
                    music.control_with(&room_id, id, what, |_| {}, cx)
                });
            }))
        };
        let row = div()
            .px_2()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md();
        let row = if on {
            row.bg(tint(theme::PRIMARY, 0.1))
        } else {
            row
        };
        let name = div().truncate().child(track.title.clone());
        row.child(
            small(if on {
                "♪".into()
            } else {
                (ix + 1).to_string()
            })
            .w(px(20.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(if on {
                    name.font_weight(gpui::FontWeight::SEMIBOLD)
                } else {
                    name
                })
                .child(small(format!("Agregada por {}", track.added_by_name)).truncate()),
        )
        .children((leads && !on).then(|| {
            act(Icon::Play, "Reproducir ahora para todos", |it| {
                Control::Select(it)
            })
        }))
        .children(leads.then(|| act(Icon::Trash, "Quitar de la lista", |it| Control::Remove(it))))
    }

    fn room(
        &mut self,
        ix: usize,
        room: &Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let link = {
            let music = self.music.read(cx);
            music.leads(room, cx).then(|| room.room_id.clone())
        };
        let link = link.map(|id| self.link_of(&id, window, cx));
        let music = self.music.read(cx);
        let (mine, busy, leads) = (
            music.joined.as_ref() == Some(&room.room_id),
            music.busy,
            link.is_some(),
        );
        let dj_here = room.has(&room.dj_id);
        let id = Rc::<str>::from(room.room_id.as_str());
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon(Icon::Music, 17.).text_color(color(theme::ACCENT)))
            .child(kit::title(room.name.clone()).min_w_0().truncate())
            .children(room.playing.then(|| kit::chip("En vivo", theme::ACCENT)));
        let names: Vec<&str> = room.listeners.iter().map(|it| it.name.as_str()).collect();
        let about = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(title)
            .child(muted(format!(
                "DJ: {}{}",
                room.dj_name,
                if dj_here {
                    ""
                } else {
                    " (no está en la sala)"
                }
            )))
            .child(div().truncate().child(match room.track() {
                Some(track) => format!("♪ {}", track.title),
                None => "Sin música todavía".into(),
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(Icon::Headphones, 13.))
                    .child(small(match names.is_empty() {
                        true => "Nadie escuchando".into(),
                        false => names.join(", "),
                    })),
            );
        let click = |act: fn(&mut Self, &str, &mut Context<Self>)| {
            let id = id.clone();
            cx.listener(move |this, _, _, cx| act(this, &id, cx))
        };
        let door = match mine {
            true => kit::quiet("leave", "Salir").on_click(click(|this, _, cx| {
                this.music.update(cx, |music, cx| music.leave(cx))
            })),
            false => kit::off_if(
                busy,
                kit::primary("join", "Unirme").on_click(click(|this, id, cx| {
                    this.music.update(cx, |music, cx| {
                        if !music.busy {
                            music.join(id, cx)
                        }
                    })
                })),
            ),
        };
        let claim = (mine && !leads && !dj_here).then(|| {
            kit::quiet("claim", "Ser el DJ")
                .tooltip(crate::ui::tip(
                    "El DJ no está: toma el control de la sala".into(),
                ))
                .on_click(click(|this, id, cx| {
                    this.music
                        .update(cx, |music, cx| music.control(id, Control::Claim, cx))
                }))
        });
        let sure = self.sure.as_deref() == Some(&*id);
        let delete = leads.then(|| match sure {
            true => kit::danger("delete-room", "Sí, eliminar la sala")
                .on_click(click(|this, id, cx| {
                    this.sure = None;
                    this.music.update(cx, |music, cx| music.remove(id, cx))
                }))
                .into_any_element(),
            false => kit::tool("ask-delete", Icon::Trash, "Eliminar la sala")
                .on_click(click(|this, id, cx| {
                    this.sure = Some(id.to_owned());
                    cx.notify();
                }))
                .into_any_element(),
        });
        let list = (mine || leads).then(|| {
            let empty = room.queue.is_empty().then(|| {
                muted(match leads {
                    true => "La lista está vacía: agrega la primera canción.",
                    false => "La lista está vacía.",
                })
            });
            let songs = room.queue.iter().enumerate();
            let songs =
                songs.map(|(ix, track)| self.song(ix, room, track, leads, cx).id(("song", ix)));
            div()
                .mt_3()
                .pt_3()
                .border_t_1()
                .border_color(color(theme::BORDER))
                .flex()
                .flex_col()
                .gap_1()
                .children(link.map(|link| {
                    let id = id.clone();
                    div()
                        .pb_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(kit::boxed().flex_1().min_w_0().child(Input::new(&link)))
                        .child(kit::primary("add-song", "Agregar").on_click(
                            cx.listener(move |this, _, window, cx| this.add(&id, window, cx)),
                        ))
                }))
                .children(empty)
                .children(songs)
        });
        let card = kit::card()
            .id(("room", ix))
            .p_4()
            .child(
                div().flex().gap_3().child(about).child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(door)
                        .children(claim)
                        .children(delete),
                ),
            )
            .children(list);
        match mine {
            true => card.border_color(tint(theme::PRIMARY, 0.6)),
            false => card,
        }
        .into_any_element()
    }
}

impl Render for MusicPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = kit::header(Icon::Music, "Música")
            .child(small("Todos escuchan lo mismo, al mismo tiempo"));
        let guest = {
            let music = self.music.read(cx);
            music.host.chat.read(cx).store.me().role == Role::Guest
        };
        if guest {
            let text = muted("La música es para el equipo de MindfulTech.").p_6();
            return kit::page(header, text);
        }
        let music = self.music.read(cx);
        let (loaded, error, rooms) = (music.loaded, music.error.clone(), music.rooms.clone());
        let ready = !music.busy && !self.name.read(cx).value().trim().is_empty();
        let new = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                kit::boxed()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.name)),
            )
            .child(kit::off_if(
                !ready,
                kit::primary("create-room", "Crear sala y ser el DJ")
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
            ));
        let content: Vec<AnyElement> = match (loaded, rooms.is_empty()) {
            (false, _) => vec![muted("Cargando…").into_any_element()],
            (true, true) => vec![
                div()
                    .h(px(260.))
                    .child(kit::empty(
                        Icon::Music,
                        "Aún no hay salas",
                        "Crea una, pega enlaces de YouTube y el resto del equipo se une para \
                         escuchar lo mismo que tú, en el mismo segundo.",
                    ))
                    .into_any_element(),
            ],
            (true, false) => rooms
                .iter()
                .enumerate()
                .map(|(ix, room)| self.room(ix, room, window, cx))
                .collect(),
        };
        let body = div()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(new)
            .children(error.map(|text| kit::told(text, false)))
            .children(content);
        kit::page(header, kit::scrolls("music", &self.scroll, body))
    }
}
