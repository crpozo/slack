//! The analysis read aloud: its player, which goes on wherever this person goes. The page has
//! its bar, and everywhere else there is a pill: the web's `newsPlayer.ts` and
//! `NewsAudioPill.tsx`.

use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use slack_core::apps::news::{Audio, RATES, clock, rate_label, track_of};

use super::today::Today;
use crate::apps::Host;
use crate::assets::{Icon, icon};
use crate::platform::audio::{AudioEvent, Player};
use crate::settings::Settings;
use crate::theme::{self, color, tint};
use crate::ui::{icon_button, kit, tip};

const TICK: Duration = Duration::from_millis(500);

pub enum NewsEvent {
    /// To the page.
    Open,
    /// An analysis began to be written, or ended: the sidebar says so in its row.
    Analyzing(bool),
}

/// What is loaded, by its address without the signature: each time it comes with another one.
struct Track {
    key: String,
    url: String,
    seconds: f64,
}

/// What goes on when AI News is left: the audio and, in `today`, an analysis being written.
/// It draws the pill. It lives as long as the session, once the page has been opened.
pub struct NewsAudio {
    pub(super) host: Host,
    pub(super) today: Entity<Today>,
    track: Option<Track>,
    /// It sounds, or will as soon as there is enough of it.
    playing: bool,
    /// In seconds. How long it lasts is 0 until the file says.
    position: f64,
    duration: f64,
    error: Option<&'static str>,
    player: Option<Player>,
    analyzing: bool,
    _opening: Option<Task<()>>,
    _heard: Option<Task<()>>,
    _ticks: Option<Task<()>>,
    _today: Subscription,
}

impl EventEmitter<NewsEvent> for NewsAudio {}

impl NewsAudio {
    pub fn new(host: Host, cx: &mut Context<Self>) -> Self {
        let today = cx.new(|_| Today::new(host.clone()));
        let _today = cx.observe(&today, |this, today, cx| {
            let analyzing = today.read(cx).writing.is_some();
            if analyzing != this.analyzing {
                this.analyzing = analyzing;
                cx.emit(NewsEvent::Analyzing(analyzing));
            }
        });
        Self {
            host,
            today,
            track: None,
            playing: false,
            position: 0.,
            duration: 0.,
            error: None,
            player: None,
            analyzing: false,
            _opening: None,
            _heard: None,
            _ticks: None,
            _today,
        }
    }

    fn has(&self, audio: &Audio) -> bool {
        let track = self.track.as_ref();
        track.is_some_and(|it| it.key == track_of(&audio.url))
    }

    fn length(&self) -> f64 {
        match self.duration > 0. {
            true => self.duration,
            false => self.track.as_ref().map_or(0., |it| it.seconds),
        }
    }

    /// Plays it, or pauses it if it is the one that sounds.
    fn press(&mut self, audio: &Audio, cx: &mut Context<Self>) {
        if !self.has(audio) {
            self.stop(cx);
            self.track = Some(Track {
                key: track_of(&audio.url).to_owned(),
                url: audio.url.clone(),
                seconds: audio.seconds,
            });
        }
        self.toggle(cx);
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.playing = !self.playing;
        match (&self.player, self.playing) {
            (Some(player), true) => player.resume(),
            (Some(player), false) => player.pause(),
            (None, true) => self.open(cx),
            // Before it began.
            (None, false) => self._opening = None,
        }
        cx.notify();
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let Some(track) = &self.track else { return };
        // The analysis may have come again since, with a signature that still works.
        let insights = self.today.read(cx).insights.as_ref();
        let newest = insights.and_then(|it| it.audio.as_ref());
        let newest = newest.filter(|it| track_of(&it.url) == track.key);
        let url = newest.map_or(&track.url, |it| &it.url).clone();
        self.error = None;
        let background = self.host.background.clone();
        self._opening = Some(cx.spawn(async move |this, cx| {
            let (events, mut heard) = mpsc::unbounded();
            // Not on the window's thread: Windows attends messages meanwhile.
            let opened = background.run(async move { Player::play(&url, events) });
            let opened = opened.await;
            let _ = this.update(cx, |this, cx| {
                let Ok(Ok(player)) = opened else {
                    return this.failed(cx);
                };
                player.set_rate(cx.global::<Settings>().news_rate);
                this.player = Some(player);
                this._heard = Some(cx.spawn(async move |this, cx| {
                    while let Some(event) = heard.next().await {
                        let _ = this.update(cx, |this, cx| this.on_audio(event, cx));
                    }
                }));
            });
        }));
    }

    fn on_audio(&mut self, event: AudioEvent, cx: &mut Context<Self>) {
        // It moves only while it sounds.
        self._ticks = (event == AudioEvent::Playing).then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if this.update(cx, Self::tick).is_err() {
                        break;
                    }
                }
            })
        });
        match event {
            AudioEvent::Playing => self.playing = true,
            AudioEvent::Paused => {
                self.playing = false;
                self.look();
            }
            // Its pill stays, to hear it again.
            AudioEvent::Ended => self.release(),
            AudioEvent::Failed => return self.failed(cx),
        }
        cx.notify();
    }

    fn failed(&mut self, cx: &mut Context<Self>) {
        self.release();
        self.error = Some("No se pudo reproducir el audio. Recarga AI News.");
        // Its address runs out in a few hours: the next try has a new one.
        self.today
            .update(cx, |today, cx| today.load_insights(true, cx));
        cx.notify();
    }

    /// Frees Windows' player. What was loaded is still known.
    fn release(&mut self) {
        self.playing = false;
        self.position = 0.;
        self.player = None;
        self._ticks = None;
        self._heard = None;
    }

    /// Where it is now.
    fn look(&mut self) {
        if let Some(player) = &self.player {
            self.position = player.position_ms() as f64 / 1000.;
            self.duration = player.duration_ms() as f64 / 1000.;
        }
    }

    /// Drawn again once a second, and only for someone who is looking.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.host.chat.read(cx).is_active() {
            return;
        }
        let shown = (self.position as u64, self.duration);
        self.look();
        if (self.position as u64, self.duration) != shown {
            cx.notify();
        }
    }

    /// `part`: of all of it, from 0 to 1.
    fn seek(&mut self, part: f32, cx: &mut Context<Self>) {
        let to = f64::from(part) * self.length();
        if let Some(player) = &self.player {
            player.seek((to * 1000.) as u64);
            self.position = to;
            cx.notify();
        }
    }

    fn cycle_rate(&mut self, cx: &mut Context<Self>) {
        let rate = cx.global::<Settings>().news_rate;
        let at = RATES.iter().position(|it| *it == rate).unwrap_or(0);
        let next = RATES[(at + 1) % RATES.len()];
        Settings::change(cx, |s| s.news_rate = next);
        if let Some(player) = &self.player {
            player.set_rate(next);
        }
        cx.notify();
    }

    /// Stops it and forgets it: the pill's ✕.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.release();
        self._opening = None;
        self.track = None;
        self.duration = 0.;
        self.error = None;
        cx.notify();
    }
}

/// The round button of the bar and of the pill.
fn button(playing: bool, says: &'static str) -> Stateful<Div> {
    let glyph = if playing { Icon::Pause } else { Icon::Play };
    div()
        .id("news-play")
        .flex_none()
        .size(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .bg(color(theme::PRIMARY))
        .tooltip(tip(says.into()))
        .child(icon(glyph, 16.).text_color(color(theme::ON_ACCENT)))
}

/// The speed, which changes to the next one.
fn speed(player: WeakEntity<NewsAudio>, cx: &App) -> Stateful<Div> {
    let rate = cx.global::<Settings>().news_rate;
    let tone = if rate == 1. {
        theme::MUTED
    } else {
        theme::ACCENT
    };
    mono(rate_label(rate))
        .id("news-rate")
        .px_2()
        .py_1()
        .rounded_full()
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(tone))
        .hover(|s| s.bg(color(theme::HOVER)))
        .tooltip(tip("Cambiar velocidad".into()))
        .on_click(move |_, _, cx| {
            let _ = player.update(cx, |this, cx| this.cycle_rate(cx));
        })
}

fn mono(text: impl Into<gpui::SharedString>) -> Div {
    kit::muted(text)
        .flex_none()
        .font_family(crate::ui::MONO)
        .text_size(px(11.))
}

/// "Resumen", in the page. Nothing of it is downloaded until it is pressed.
pub(super) fn bar(news: &Entity<NewsAudio>, audio: &Audio, cx: &App) -> Div {
    let this = news.read(cx);
    let mine = this.has(audio);
    let playing = mine && this.playing;
    let (position, length) = match mine {
        true => (this.position, this.length()),
        false => (0., audio.seconds),
    };
    let time = match mine {
        true => format!("{} / {}", clock(position), clock(length)),
        false => clock(length),
    };
    let says = match playing {
        true => "Pausar el resumen",
        false => "Reproducir el resumen",
    };
    let (pressed, moved) = (news.downgrade(), news.downgrade());
    let summary = audio.clone();
    let line = kit::slider(
        "news-at",
        (position / length.max(1.)) as f32,
        mine && this.player.is_some(),
        move |part, _, cx| {
            let _ = moved.update(cx, |this, cx| this.seek(part, cx));
        },
    );
    let row = div()
        .h(px(44.))
        .pl_1()
        .pr_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded_full()
        .border_1()
        .border_color(color(theme::BORDER))
        .bg(tint(theme::TEXT, 0.05))
        .child(button(playing, says).on_click(move |_, _, cx| {
            let _ = pressed.update(cx, |this, cx| this.press(&summary, cx));
        }))
        .child(kit::strong("Resumen").flex_none())
        .child(line)
        .child(mono(time))
        .child(speed(news.downgrade(), cx));
    let error = this.error.filter(|_| mine);
    let polly = audio.voice.as_deref() == Some("polly");
    let note = audio.note.as_ref().filter(|_| polly);
    div()
        .w_full()
        .max_w(px(460.))
        .flex()
        .flex_col()
        .gap_2()
        .child(row)
        .children(error.map(|error| kit::small(error).text_color(color(theme::DANGER))))
        .children(note.map(|note| {
            kit::small(format!(
                "Lo leyó Polly porque ElevenLabs no respondió: {note}"
            ))
        }))
}

/// The pill. Nothing until something is loaded; the window doesn't draw it over the page.
impl Render for NewsAudio {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Above where the conversation is written.
        let place = div().absolute().right(px(16.)).bottom(px(96.));
        if self.track.is_none() {
            return place;
        }
        let says = if self.playing { "Pausar" } else { "Reproducir" };
        let time = format!("{} / {}", clock(self.position), clock(self.length()));
        let label = div()
            .id("news-open")
            .px_2()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_size(px(12.))
            .tooltip(tip("Ir a AI News".into()))
            .child(icon(Icon::Headphones, 15.).text_color(color(theme::ACCENT)))
            .child(kit::strong("AI News"))
            .child(mono(time))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(NewsEvent::Open)));
        place.child(
            div()
                .occlude()
                .p_1()
                .flex()
                .items_center()
                .gap_1()
                .rounded_full()
                .border_1()
                .border_color(color(theme::BORDER))
                .bg(color(theme::RAISED))
                .shadow_lg()
                .child(
                    button(self.playing, says)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
                )
                .child(label)
                .child(speed(cx.weak_entity(), cx))
                .child(
                    icon_button("news-stop", Icon::Close, 15.)
                        .tooltip(tip("Detener".into()))
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                ),
        )
    }
}
