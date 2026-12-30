//! Notification sounds, played by Windows from this process's own memory. It plays one at
//! a time.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ASYNC, SND_FLAGS, SND_LOOP, SND_MEMORY, SND_NODEFAULT,
};
use windows::core::PCWSTR;

use super::ring;

/// The web app's.
static MESSAGE: &[u8] = include_bytes!("../../../../web/src/assets/sounds/notify.wav");
/// Made on the first call, 130 KB. Kept: Windows reads it while it plays.
static RING: LazyLock<Vec<u8>> = LazyLock::new(ring_wav);
static RINGING: AtomicBool = AtomicBool::new(false);

/// A new message. Returns at once; one that is still playing starts over. Silent while a
/// call rings: it would cut it.
pub fn message() {
    if !RINGING.load(Ordering::Relaxed) {
        play(MESSAGE, SND_NODEFAULT);
    }
}

/// A call comes in: rings until [`stop_ringing`].
pub fn ring() {
    if !RINGING.swap(true, Ordering::Relaxed) {
        play(&RING, SND_NODEFAULT | SND_LOOP);
    }
}

pub fn stop_ringing() {
    if RINGING.swap(false, Ordering::Relaxed) {
        // No sound: stops the one that plays.
        let _ = unsafe { PlaySoundW(PCWSTR::null(), None, SND_ASYNC) };
    }
}

fn play(wav: &'static [u8], how: SND_FLAGS) {
    let sound = PCWSTR(wav.as_ptr().cast());
    let _ = unsafe { PlaySoundW(sound, None, SND_MEMORY | SND_ASYNC | how) };
}

/// The ring as Windows plays it, with the header of a WAV.
fn ring_wav() -> Vec<u8> {
    let samples = ring::samples();
    let size = samples.len() as u32;
    let mut wav: Vec<u8> = Vec::with_capacity(44 + samples.len());
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes()); // PCM
    wav.extend(1_u16.to_le_bytes()); // channels
    wav.extend(ring::RATE.to_le_bytes());
    wav.extend((ring::RATE * 2).to_le_bytes()); // bytes per second
    wav.extend(2_u16.to_le_bytes()); // bytes per sample
    wav.extend(16_u16.to_le_bytes()); // bits per sample
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(samples);
    wav
}
