//! Notification sounds, played from this process's own memory. PipeWire takes them as
//! PulseAudio's.

use std::borrow::Cow;
use std::sync::atomic::{AtomicU32, Ordering};

use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::Direction;
use libpulse_simple_binding::Simple;

use crate::platform::ring;

/// The web app's.
static MESSAGE: &[u8] = include_bytes!("../../../../../web/src/assets/sounds/notify.wav");
/// Odd while a call rings. A ring that isn't the last one stops by itself.
static RINGS: AtomicU32 = AtomicU32::new(0);

/// A new message. Returns at once. Silent while a call rings.
pub fn message(volume: f32) {
    if RINGS.load(Ordering::Relaxed).is_multiple_of(2) {
        on_a_thread(move || {
            let Some((spec, samples)) = pcm(MESSAGE) else {
                return Ok(());
            };
            let stream = open(&spec)?;
            stream
                .write(&quieter(samples, volume))
                .and_then(|()| stream.drain())
        });
    }
}

/// A call comes in: rings until [`stop_ringing`].
pub fn ring(volume: f32) {
    let before = RINGS.load(Ordering::Relaxed);
    if !before.is_multiple_of(2) {
        return;
    }
    let this = before + 1;
    RINGS.store(this, Ordering::Relaxed);
    on_a_thread(move || {
        let spec = Spec {
            format: Format::S16le,
            channels: 1,
            rate: ring::RATE,
        };
        let loud = ring::samples();
        let samples = quieter(&loud, volume);
        let stream = open(&spec)?;
        // In small pieces, each as long as it sounds: it stops soon after it is told to.
        for piece in samples.chunks(ring::RATE as usize / 5).cycle() {
            if RINGS.load(Ordering::Relaxed) != this {
                break;
            }
            stream.write(piece)?;
        }
        stream.flush()
    });
}

pub fn stop_ringing() {
    let before = RINGS.load(Ordering::Relaxed);
    if !before.is_multiple_of(2) {
        RINGS.store(before + 1, Ordering::Relaxed);
    }
}

type Played = Result<(), libpulse_binding::error::PAErr>;

fn on_a_thread(play: impl FnOnce() -> Played + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("sound".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            if let Err(err) = play() {
                log::info!("no sound: {err}");
            }
        });
    if let Err(err) = spawned {
        log::warn!("couldn't start a thread: {err}");
    }
}

fn open(spec: &Spec) -> Result<Simple, libpulse_binding::error::PAErr> {
    // No more than a fifth of a second waits to be played.
    let ahead = spec.rate * spec.frame_size() as u32 / 5;
    let buffer = libpulse_binding::def::BufferAttr {
        tlength: ahead,
        maxlength: u32::MAX,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: u32::MAX,
    };
    Simple::new(
        None,
        "MindfulTech Slack",
        Direction::Playback,
        None,
        "Notification",
        spec,
        None,
        Some(&buffer),
    )
}

/// The same sound, this loud: samples of 16 bits, which both are.
fn quieter(samples: &[u8], volume: f32) -> Cow<'_, [u8]> {
    if volume >= 1. {
        return samples.into();
    }
    let quiet = |sample: &[u8; 2]| {
        let level = f32::from(i16::from_le_bytes(*sample));
        ((level * volume.max(0.)) as i16).to_le_bytes()
    };
    samples.as_chunks().0.iter().flat_map(quiet).collect()
}

/// The samples of a WAV and how to play them: the only one there is, of 16 bits.
fn pcm(wav: &[u8]) -> Option<(Spec, &[u8])> {
    let mut rest = wav.get(12..)?;
    let mut spec = None;
    loop {
        let (header, body) = rest.split_at_checked(8)?;
        let length = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        let chunk = body.get(..length.min(body.len()))?;
        match &header[..4] {
            b"fmt " => {
                spec = Some(Spec {
                    format: Format::S16le,
                    channels: *chunk.get(2)?,
                    rate: u32::from_le_bytes(chunk.get(4..8)?.try_into().ok()?),
                });
            }
            b"data" => return Some((spec?, chunk)),
            _ => {}
        }
        // Each chunk takes an even number of bytes.
        rest = body.get(length + length % 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_of_a_message_can_be_played() {
        assert_eq!(&MESSAGE[34..36], [16, 0], "bits of each sample");
        let (spec, samples) = pcm(MESSAGE).unwrap();
        assert!(spec.is_valid());
        let seconds = samples.len() / spec.frame_size() / spec.rate as usize;
        assert!(!samples.is_empty() && seconds < 5);
    }

    #[test]
    fn a_sound_gets_quieter() {
        let loud: Vec<u8> = [1000_i16, -32768, 0]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let half: Vec<u8> = [500_i16, -16384, 0]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        assert_eq!(quieter(&loud, 0.5), half);
        assert_eq!(quieter(&loud, 1.), loud);
    }
}
