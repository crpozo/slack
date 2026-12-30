//! Notification sounds, played by Windows from this process's own memory. It plays one at
//! a time.

use std::f32::consts::TAU;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ASYNC, SND_FLAGS, SND_LOOP, SND_MEMORY, SND_NODEFAULT,
};
use windows::core::PCWSTR;

/// The web app's.
static MESSAGE: &[u8] = include_bytes!("../../../../web/src/assets/sounds/notify.wav");
/// Made on the first call, 130 KB. Kept: Windows reads it while it plays.
static RING: LazyLock<Vec<u8>> = LazyLock::new(ring_wav);
static RINGING: AtomicBool = AtomicBool::new(false);
/// What plays, when it isn't at full volume: Windows reads it until it ends.
static QUIETER: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// A new message. Returns at once; one that is still playing starts over. Silent while a
/// call rings: it would cut it.
pub fn message(volume: f32) {
    if !RINGING.load(Ordering::Relaxed) {
        play(MESSAGE, volume, SND_NODEFAULT);
    }
}

/// A call comes in: rings until [`stop_ringing`].
pub fn ring(volume: f32) {
    if !RINGING.swap(true, Ordering::Relaxed) {
        play(&RING, volume, SND_NODEFAULT | SND_LOOP);
    }
}

pub fn stop_ringing() {
    if RINGING.swap(false, Ordering::Relaxed) {
        silence();
    }
}

/// Stops the one that plays, and Windows no longer reads it.
fn silence() {
    let _ = unsafe { PlaySoundW(PCWSTR::null(), None, SND_FLAGS(0)) };
}

fn play(wav: &'static [u8], volume: f32, how: SND_FLAGS) {
    let start = |wav: &[u8]| {
        let sound = PCWSTR(wav.as_ptr().cast());
        let _ = unsafe { PlaySoundW(sound, None, SND_MEMORY | SND_ASYNC | how) };
    };
    if volume >= 1. {
        return start(wav);
    }
    silence();
    let mut kept = QUIETER.lock().unwrap_or_else(PoisonError::into_inner);
    *kept = quieter(wav, volume);
    start(&kept);
}

/// The same sound, this loud. Of a WAV of 16 bits, which both are.
fn quieter(wav: &[u8], volume: f32) -> Vec<u8> {
    let mut wav = wav.to_vec();
    if let Some(samples) = samples_of(&wav) {
        for sample in wav[samples].chunks_exact_mut(2) {
            let level = f32::from(i16::from_le_bytes([sample[0], sample[1]]));
            sample.copy_from_slice(&((level * volume.max(0.)) as i16).to_le_bytes());
        }
    }
    wav
}

/// Where the sound itself is: a WAV may bring its author's notes before and after it.
fn samples_of(wav: &[u8]) -> Option<Range<usize>> {
    // Its parts, each with a name and a length, after "RIFF", the size and "WAVE".
    let mut at = 12;
    loop {
        let head = wav.get(at..at + 8)?;
        let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        at += 8;
        if &head[..4] == b"data" {
            return Some(at..at.saturating_add(length).min(wav.len()));
        }
        // An odd one is followed by a byte of nothing.
        at = at.saturating_add(length + length % 2);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_gets_quieter_and_nothing_else_changes() {
        for wav in [MESSAGE, RING.as_slice()] {
            let samples = samples_of(wav).unwrap();
            let loudest = |wav: &[u8]| {
                let all = wav[samples.clone()].chunks_exact(2);
                all.map(|s| i32::from(i16::from_le_bytes([s[0], s[1]])).abs())
                    .max()
            };
            let half = quieter(wav, 0.5);
            assert_eq!(half[..samples.start], wav[..samples.start]);
            assert_eq!(half[samples.end..], wav[samples.end..]);
            let (before, after) = (loudest(wav).unwrap(), loudest(&half).unwrap());
            assert!(before > 1000 && (before / 2 - after).abs() <= 1);
        }
    }
}
