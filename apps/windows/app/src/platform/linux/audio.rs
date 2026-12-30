//! Voice messages with GStreamer. Nothing of this exists until one is played or recorded, and
//! dropping it frees everything.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use futures::channel::mpsc::UnboundedSender;
use gstreamer as gst;
use gstreamer::prelude::*;

/// `Paused` also comes just before `Ended`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    Playing,
    Paused,
    Ended,
    Failed,
}

// --- Playing ---------------------------------------------------------------------

/// One voice message. Give each its own channel: an event of the last one may still
/// be on its way when the next starts.
pub struct Player {
    asked: Arc<Mutex<Asked>>,
    events: UnboundedSender<AudioEvent>,
}

/// What the person wants of it, also while it is still being opened.
struct Asked {
    /// Absent until there is something to hear.
    element: Option<gst::Element>,
    paused: bool,
    rate: f64,
    /// From here, once it is open.
    from_ms: Option<u64>,
    ended: bool,
    dropped: bool,
}

impl Player {
    /// Starts as soon as there is enough of it.
    pub fn play(url: &str, events: UnboundedSender<AudioEvent>) -> anyhow::Result<Self> {
        let asked = Arc::new(Mutex::new(Asked {
            element: None,
            paused: false,
            rate: 1.,
            from_ms: None,
            ended: false,
            dropped: false,
        }));
        let (url, theirs, sender) = (url.to_owned(), asked.clone(), events.clone());
        // Starting GStreamer for the first time looks at every codec there is.
        std::thread::Builder::new()
            .name("voice".into())
            .spawn(move || {
                if let Err(err) = play(&url, &theirs, &sender) {
                    log::info!("a voice message can't be played: {err}");
                    let _ = sender.unbounded_send(AudioEvent::Failed);
                }
            })?;
        Ok(Self { asked, events })
    }

    fn asked(&self) -> MutexGuard<'_, Asked> {
        lock(&self.asked)
    }

    pub fn pause(&self) {
        let mut asked = self.asked();
        asked.paused = true;
        if let Some(element) = &asked.element {
            let _ = element.set_state(gst::State::Paused);
        }
        let _ = self.events.unbounded_send(AudioEvent::Paused);
    }

    /// Also from the start again, once it ended.
    pub fn resume(&self) {
        let mut asked = self.asked();
        asked.paused = false;
        let again = std::mem::take(&mut asked.ended);
        if let Some(element) = &asked.element {
            if again {
                go(element, asked.rate, 0);
            }
            let _ = element.set_state(gst::State::Playing);
        }
        let _ = self.events.unbounded_send(AudioEvent::Playing);
    }

    pub fn seek(&self, ms: u64) {
        let mut asked = self.asked();
        match &asked.element {
            Some(element) => go(element, asked.rate, ms),
            None => asked.from_ms = Some(ms),
        }
    }

    pub fn set_rate(&self, rate: f64) {
        let mut asked = self.asked();
        asked.rate = rate;
        if let Some(element) = &asked.element {
            go(element, rate, position_ms(element));
        }
    }

    pub fn position_ms(&self) -> u64 {
        self.asked().element.as_ref().map_or(0, position_ms)
    }

    /// 0 until it is known. Browsers record WebM without it: better the message's own.
    pub fn duration_ms(&self) -> u64 {
        let asked = self.asked();
        let duration = asked.element.as_ref();
        let duration = duration.and_then(|it| it.query_duration::<gst::ClockTime>());
        duration.map_or(0, gst::ClockTime::mseconds)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let mut asked = self.asked();
        asked.dropped = true;
        // Its thread is asleep on the element's bus.
        if let Some(bus) = asked.element.take().and_then(|element| element.bus()) {
            let _ = bus.post(gst::message::Eos::new());
        }
    }
}

fn lock(asked: &Mutex<Asked>) -> MutexGuard<'_, Asked> {
    asked.lock().unwrap_or_else(PoisonError::into_inner)
}

fn position_ms(element: &gst::Element) -> u64 {
    let position = element.query_position::<gst::ClockTime>();
    position.map_or(0, gst::ClockTime::mseconds)
}

fn go(element: &gst::Element, rate: f64, ms: u64) {
    let sought = element.seek(
        rate,
        gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
        gst::SeekType::Set,
        gst::ClockTime::from_mseconds(ms),
        gst::SeekType::None,
        gst::ClockTime::NONE,
    );
    if let Err(err) = sought {
        log::info!("a voice message didn't move: {err}");
    }
}

/// Until it is dropped, or it can't go on. No error here carries the URL, which is signed.
fn play(
    url: &str,
    asked: &Mutex<Asked>,
    events: &UnboundedSender<AudioEvent>,
) -> anyhow::Result<()> {
    gst::init()?;
    let element = gst::ElementFactory::make("playbin")
        .property("uri", url)
        // Faster, and with the same voice.
        .property("audio-filter", make("scaletempo")?)
        // A picture in the file, if there is one, isn't shown.
        .property("video-sink", make("fakesink")?)
        .build()?;
    let bus = element.bus().context("it has no bus")?;
    let played = follow(&element, &bus, asked, events);
    let _ = element.set_state(gst::State::Null);
    played
}

fn follow(
    element: &gst::Element,
    bus: &gst::Bus,
    asked: &Mutex<Asked>,
    events: &UnboundedSender<AudioEvent>,
) -> anyhow::Result<()> {
    // It can only move once it is open, and `Paused` is where it is.
    element.set_state(gst::State::Paused)?;
    let mut open = false;
    for message in bus.iter_timed(gst::ClockTime::NONE) {
        let mut asked = lock(asked);
        if asked.dropped {
            break;
        }
        match message.view() {
            gst::MessageView::AsyncDone(_) if !open => {
                open = true;
                let from = asked.from_ms.take();
                if from.is_some() || asked.rate != 1. {
                    go(element, asked.rate, from.unwrap_or(0));
                }
                asked.element = Some(element.clone());
                if !asked.paused {
                    element.set_state(gst::State::Playing)?;
                    let _ = events.unbounded_send(AudioEvent::Playing);
                }
            }
            gst::MessageView::Eos(_) => {
                asked.ended = true;
                let _ = events.unbounded_send(AudioEvent::Ended);
            }
            gst::MessageView::Error(error) => {
                anyhow::bail!("{:?}", error.error().kind::<gst::ResourceError>());
            }
            _ => {}
        }
    }
    Ok(())
}

fn make(name: &str) -> anyhow::Result<gst::Element> {
    let element = gst::ElementFactory::make(name).build();
    element.with_context(|| format!("GStreamer has no {name}"))
}

// --- Recording -------------------------------------------------------------------

/// As in the web app. The microphone is released then, even if nobody stops it.
pub const MAX_RECORDING: Duration = Duration::from_secs(5 * 60);

type Recording = anyhow::Result<(PathBuf, u64)>;

/// How long the microphone may take to open, or the file to close.
const PATIENCE: Duration = Duration::from_secs(10);

/// The microphone, open. Dropping it is the same as [`Recorder::cancel`].
pub struct Recorder {
    stop: Sender<Sender<Recording>>,
}

impl Recorder {
    /// Waits for the microphone, usually well under a second.
    pub fn start() -> anyhow::Result<Self> {
        let (ready, started) = channel();
        let (stop, stopped) = channel();
        std::thread::Builder::new()
            .name("microphone".into())
            .spawn(move || record(&ready, &stopped))?;
        started
            .recv_timeout(PATIENCE)
            .context("The microphone doesn't answer.")??;
        Ok(Self { stop })
    }

    /// The file, for the caller to delete once sent, and how long it lasts in ms.
    pub fn stop(self) -> Recording {
        const GONE: &str = "The recording ended by itself.";
        let (reply, recording) = channel();
        self.stop.send(reply).ok().context(GONE)?;
        recording.recv_timeout(PATIENCE).context(GONE)?
    }

    /// Throws away what was recorded.
    pub fn cancel(self) {}
}

fn record(ready: &Sender<anyhow::Result<()>>, stopped: &Receiver<Sender<Recording>>) {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |it| it.as_millis());
    // The web app knows a voice message by the start of its name.
    let path = std::env::temp_dir().join(format!("voice-{millis}.m4a"));
    let microphone = match open_microphone(&path) {
        Ok(microphone) => microphone,
        Err(err) => {
            let _ = std::fs::remove_file(&path);
            let _ = ready.send(Err(err));
            return;
        }
    };
    let began = Instant::now();
    let _ = ready.send(Ok(()));

    let asked = stopped.recv_timeout(MAX_RECORDING);
    let lasted = began.elapsed();
    let finished = match &asked {
        // Cancelled: what is in the file doesn't matter.
        Err(RecvTimeoutError::Disconnected) => Ok(()),
        _ => finish(&microphone),
    };
    let _ = microphone.set_state(gst::State::Null);
    drop(microphone);

    let reply = match asked {
        Err(RecvTimeoutError::Timeout) => stopped.recv().ok(),
        asked => asked.ok(),
    };
    let recording = finished.map(|()| (path.clone(), lasted.as_millis() as u64));
    let failed = recording.is_err();
    let taken = reply.is_some_and(|reply| reply.send(recording).is_ok());
    if (failed || !taken)
        && let Err(err) = std::fs::remove_file(&path)
    {
        log::warn!("a recording couldn't be deleted: {}", err.kind());
    }
}

/// The same file as on Windows: AAC in an MP4, which every phone and browser plays.
fn open_microphone(path: &Path) -> anyhow::Result<gst::Pipeline> {
    // Where the test's voice comes from, on a computer without a microphone.
    let source = std::env::var("MINDFULTECH_SLACK_MICROPHONE");
    let source = source.as_deref().unwrap_or("autoaudiosrc");
    use std::os::unix::fs::OpenOptionsExt as _;
    // Someone else on this computer has no business in it.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .context("Couldn't create the recording.")?;
    gst::init()?;
    let described = format!(
        "{source} ! queue ! audioconvert ! audioresample \
         ! audio/x-raw,rate=48000,channels=1 ! avenc_aac bitrate=96000 ! aacparse \
         ! mp4mux ! filesink name=file"
    );
    let pipeline = gst::parse::launch(&described)
        .context("Couldn't record: GStreamer's libav plugin is missing.")?
        .downcast::<gst::Pipeline>()
        .ok()
        .context("Couldn't record.")?;
    let file = pipeline.by_name("file").context("Couldn't record.")?;
    file.set_property("location", path);

    let started = pipeline
        .set_state(gst::State::Playing)
        .map_err(anyhow::Error::from)
        .and_then(|_| {
            let (changed, state, _) = pipeline.state(gst::ClockTime::from_seconds(5));
            changed?;
            anyhow::ensure!(state == gst::State::Playing, "it didn't start");
            Ok(())
        });
    if let Err(err) = started {
        let _ = pipeline.set_state(gst::State::Null);
        log::warn!("no microphone: {err}");
        anyhow::bail!("Couldn't use the microphone. Is there one? Look in Settings > Sound.");
    }
    Ok(pipeline)
}

/// Writes the end of the file, without which it can't be read.
fn finish(microphone: &gst::Pipeline) -> anyhow::Result<()> {
    microphone.send_event(gst::event::Eos::new());
    let bus = microphone.bus().context("it has no bus")?;
    let ends = [gst::MessageType::Eos, gst::MessageType::Error];
    let end = bus.timed_pop_filtered(gst::ClockTime::from_seconds(5), &ends);
    match end.as_ref().map(|end| end.view()) {
        Some(gst::MessageView::Eos(_)) => Ok(()),
        _ => anyhow::bail!("Couldn't finish the recording."),
    }
}
