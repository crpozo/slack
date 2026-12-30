//! Voice messages with Windows' own codecs. Nothing of this exists until one is
//! played or recorded, and dropping it frees everything.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use futures::channel::mpsc::UnboundedSender;
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::Capture::{
    MediaCapture, MediaCaptureInitializationSettings, StreamingCaptureMode,
};
use windows::Media::Core::MediaSource;
use windows::Media::MediaProperties::{
    AudioEncodingProperties, AudioEncodingQuality, MediaEncodingProfile,
};
use windows::Media::Playback::{
    MediaPlaybackSession, MediaPlaybackState, MediaPlayer, MediaPlayerFailedEventArgs,
};
use windows::Storage::StorageFile;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::core::{HRESULT, HSTRING, IInspectable};

/// `TimeSpan` counts in units of 100 ns.
const TICKS_PER_MS: i64 = 10_000;

// --- Playing ---------------------------------------------------------------------

type OnSession = TypedEventHandler<MediaPlaybackSession, IInspectable>;
type OnPlayer = TypedEventHandler<MediaPlayer, IInspectable>;
type OnFailure = TypedEventHandler<MediaPlayer, MediaPlayerFailedEventArgs>;

/// `Paused` also comes just before `Ended`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    Playing,
    Paused,
    Ended,
    Failed,
}

/// One voice message. Give each its own channel: an event of the last one may still
/// be on its way when the next starts.
pub struct Player {
    player: MediaPlayer,
    session: MediaPlaybackSession,
    source: MediaSource,
    rate: Arc<Mutex<f64>>,
}

impl Player {
    /// Starts as soon as there is enough of it.
    pub fn play(url: &str, events: UnboundedSender<AudioEvent>) -> anyhow::Result<Self> {
        // No error here carries the URL, which is signed.
        let uri = Uri::CreateUri(&HSTRING::from(url)).map_err(|err| failed(&err))?;
        Self::start(&uri, events).map_err(|err| failed(&err))
    }

    fn start(uri: &Uri, events: UnboundedSender<AudioEvent>) -> windows::core::Result<Self> {
        let source = MediaSource::CreateFromUri(uri)?;
        let player = MediaPlayer::new()?;
        let session = player.PlaybackSession()?;
        let this = Self {
            player,
            session,
            source,
            rate: Arc::new(Mutex::new(1.)),
        };
        // The keyboard's media keys and the volume panel stay with the person's music.
        this.player.CommandManager()?.SetIsEnabled(false)?;

        // Windows calls these from its own threads.
        let sender = events.clone();
        this.session
            .PlaybackStateChanged(&OnSession::new(move |session, _| {
                let event = match session.ok()?.PlaybackState()? {
                    MediaPlaybackState::Playing => AudioEvent::Playing,
                    MediaPlaybackState::Paused => AudioEvent::Paused,
                    _ => return Ok(()),
                };
                let _ = sender.unbounded_send(event);
                Ok(())
            }))?;
        let rate = this.rate.clone();
        this.player.MediaOpened(&OnPlayer::new(move |player, _| {
            // Opening it may set the speed back to 1.
            let rate = *rate.lock().unwrap_or_else(PoisonError::into_inner);
            player.ok()?.PlaybackSession()?.SetPlaybackRate(rate)
        }))?;
        let sender = events.clone();
        this.player.MediaEnded(&OnPlayer::new(move |_, _| {
            let _ = sender.unbounded_send(AudioEvent::Ended);
            Ok(())
        }))?;
        this.player.MediaFailed(&OnFailure::new(move |_, _| {
            let _ = events.unbounded_send(AudioEvent::Failed);
            Ok(())
        }))?;

        this.player.SetSource(&this.source)?;
        this.player.Play()?;
        Ok(this)
    }

    pub fn pause(&self) {
        let _ = self.player.Pause();
    }

    /// Also from the start again, once it ended.
    pub fn resume(&self) {
        let _ = self.player.Play();
    }

    pub fn seek(&self, ms: u64) {
        let ticks = i64::try_from(ms).unwrap_or(i64::MAX);
        let _ = self.session.SetPosition(TimeSpan {
            Duration: ticks.saturating_mul(TICKS_PER_MS),
        });
    }

    pub fn set_rate(&self, rate: f64) {
        *self.rate.lock().unwrap_or_else(PoisonError::into_inner) = rate;
        let _ = self.session.SetPlaybackRate(rate);
    }

    pub fn position_ms(&self) -> u64 {
        self.session.Position().map_or(0, ms)
    }

    /// 0 while it isn't known, or if it never will be: browsers record WebM without it.
    pub fn duration_ms(&self) -> u64 {
        self.session.NaturalDuration().map_or(0, length)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let (player, source) = (self.player.clone(), self.source.clone());
        // Closing waits, and Windows attends the window's messages meanwhile: not on its thread.
        let closing = move || {
            let _ = player.Pause();
            let _ = player.Close();
            let _ = source.Close();
        };
        let named = std::thread::Builder::new().name("audio".into());
        drop(named.spawn(closing));
    }
}

fn ms(span: TimeSpan) -> u64 {
    u64::try_from(span.Duration / TICKS_PER_MS).unwrap_or(0)
}

/// Windows answers the longest time there is for what it doesn't know.
fn length(span: TimeSpan) -> u64 {
    match span.Duration {
        i64::MAX => 0,
        _ => ms(span),
    }
}

/// Only the code: Windows may put what it was given in the text.
fn failed(err: &windows::core::Error) -> anyhow::Error {
    anyhow::anyhow!("Couldn't play it ({}).", err.code())
}

// --- Recording -------------------------------------------------------------------

/// As in the web app. The microphone is released then, even if nobody stops it.
pub const MAX_RECORDING: Duration = Duration::from_secs(5 * 60);

type Recording = anyhow::Result<(PathBuf, u64)>;

/// How long Windows may take to open the microphone or to close the file.
const PATIENCE: Duration = Duration::from_secs(10);

/// The microphone, open. Dropping it is the same as [`Recorder::cancel`].
pub struct Recorder {
    stop: Sender<Sender<Recording>>,
}

impl Recorder {
    /// Waits for the microphone, usually well under a second. A thread of its own does the
    /// work: Windows' calls would hang if they waited on the window's.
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
    let capture = match open_microphone(&path) {
        Ok(capture) => capture,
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
        _ => capture.StopRecordAsync().and_then(|it| it.join()),
    };
    let _ = capture.Close();
    drop(capture);

    let reply = match asked {
        Err(RecvTimeoutError::Timeout) => stopped.recv().ok(),
        asked => asked.ok(),
    };
    let recording = match finished {
        Ok(()) => Ok((path.clone(), lasted.as_millis() as u64)),
        Err(err) => Err(microphone_error(&err)),
    };
    let failed = recording.is_err();
    let taken = reply.is_some_and(|reply| reply.send(recording).is_ok());
    if (failed || !taken)
        && let Err(err) = std::fs::remove_file(&path)
    {
        log::warn!("a recording couldn't be deleted: {}", err.kind());
    }
}

fn open_microphone(path: &Path) -> anyhow::Result<MediaCapture> {
    std::fs::File::create(path).context("Couldn't create the recording.")?;
    let capture = MediaCapture::new().map_err(|err| microphone_error(&err))?;
    let started = (|| {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
        let settings = MediaCaptureInitializationSettings::new()?;
        settings.SetStreamingCaptureMode(StreamingCaptureMode::Audio)?;
        capture.InitializeWithSettingsAsync(&settings)?.join()?;
        // A voice needs one channel; 96 kbps is the least Windows' AAC encoder takes.
        let profile = MediaEncodingProfile::CreateM4a(AudioEncodingQuality::Low)?;
        profile.SetAudio(&AudioEncodingProperties::CreateAac(48_000, 1, 96_000)?)?;
        capture
            .StartRecordToStorageFileAsync(&profile, &file)?
            .join()
    })();
    if let Err(err) = started {
        let _ = capture.Close();
        return Err(microphone_error(&err));
    }
    Ok(capture)
}

fn microphone_error(err: &windows::core::Error) -> anyhow::Error {
    // MF_E_NO_CAPTURE_DEVICES_AVAILABLE, MF_E_NO_AUDIO_RECORDING_DEVICE and ERROR_NOT_FOUND.
    const MISSING: [HRESULT; 3] = [
        HRESULT(0xC00D_ABE0_u32 as i32),
        HRESULT(0xC00D_3E9F_u32 as i32),
        HRESULT(0x8007_0490_u32 as i32),
    ];
    match err.code() {
        E_ACCESSDENIED => anyhow::anyhow!(
            "Windows doesn't let this app use the microphone. Allow it in Settings > Privacy & \
             security > Microphone."
        ),
        code if MISSING.contains(&code) => anyhow::anyhow!("There is no microphone."),
        code => anyhow::anyhow!("Couldn't use the microphone ({code})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_length_isnt_the_longest_one() {
        let of = |ticks| length(TimeSpan { Duration: ticks });
        assert_eq!(of(i64::MAX), 0);
        assert_eq!(of(0), 0);
        assert_eq!(of(14 * 1000 * TICKS_PER_MS), 14_000);
    }
}
