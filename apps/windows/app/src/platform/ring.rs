//! The sound of a call coming in: the web's two notes, once, and silence up to 3 seconds.

use std::f32::consts::TAU;

pub const RATE: u32 = 22_050;

/// 16 bits, one channel: 130 KB.
pub fn samples() -> Vec<u8> {
    /// When it starts, in seconds, and its pitch.
    const NOTES: [(f32, f32); 2] = [(0., 880.), (0.45, 660.)];
    let sample = |i: u32| {
        let at = i as f32 / RATE as f32;
        let level: f32 = NOTES
            .iter()
            .map(|&(from, pitch)| note(at - from, pitch))
            .sum();
        ((level * f32::from(i16::MAX)) as i16).to_le_bytes()
    };
    (0..RATE * 3).flat_map(sample).collect()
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
