//! Notification sounds, played by Windows from this process's own memory. It plays one at
//! a time.

use std::f32::consts::TAU;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ASYNC, SND_FLAGS, SND_LOOP, SND_MEMORY, SND_NODEFAULT,
};
use windows::core::PCWSTR;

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

/// The web's two notes, once, and silence up to 3 seconds: 16 bits, one channel.
fn ring_wav() -> Vec<u8> {
    const RATE: u32 = 22_050;
    const SAMPLES: u32 = RATE * 3;
    /// When it starts, in seconds, and its pitch.
    const NOTES: [(f32, f32); 2] = [(0., 880.), (0.45, 660.)];
    let size = SAMPLES * 2;

    let mut wav: Vec<u8> = Vec::with_capacity(44 + size as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes()); // PCM
    wav.extend(1_u16.to_le_bytes()); // channels
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes()); // bytes per second
    wav.extend(2_u16.to_le_bytes()); // bytes per sample
    wav.extend(16_u16.to_le_bytes()); // bits per sample
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    for i in 0..SAMPLES {
        let at = i as f32 / RATE as f32;
        let level: f32 = NOTES
            .iter()
            .map(|&(from, pitch)| note(at - from, pitch))
            .sum();
        wav.extend(((level * f32::from(i16::MAX)) as i16).to_le_bytes());
    }
    wav
}

/// Rises and dies away from and to nothing: a sudden edge would click.
fn note(at: f32, pitch: f32) -> f32 {
    const VOLUME: f32 = 0.15;
    const LASTS: f32 = 0.7;
    if !(0. ..LASTS).contains(&at) {
        return 0.;
    }
    let rise = (at / 0.02).min(1.);
    let fall = (1. - at / LASTS).powi(3);
    VOLUME * rise * fall * (TAU * pitch * at).sin()
}
