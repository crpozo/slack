//! The only place that holds decoded pictures, and never more than [`KEPT_BYTES`] of them.
//!
//! Whoever draws them observes the entity: it notifies when one is ready.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::lock::Mutex;
use gpui::{App, Context, ImageFrame, RenderImage, Size, Task};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageReader, Limits};
use slack_core::presign::Presigner;
use slack_core::{Background, files, model};

use crate::chat::now_ms;
use crate::platform::frame;

/// Before the key of a video: what is kept is its first frame.
const FRAME: &str = "frame:";
const KEPT_BYTES: usize = 48 * 1024 * 1024;
const MAX_FILE_BYTES: usize = 25 * 1024 * 1024;
/// A link's picture, from its own site.
const MAX_LINK_BYTES: usize = 5 * 1024 * 1024;
/// What decoding one picture may take, for a moment: a 48-megapixel photo fits.
const MAX_DECODED_BYTES: u64 = 200 * 1024 * 1024;
/// What is kept of one: a 4K screenshot whole. Well under `KEPT_BYTES`, so a large picture
/// and the ones behind it don't push each other out for ever.
const MAX_PIXELS: f64 = 3840. * 2160.;
/// Within what the graphics card takes as one texture.
const MAX_SIDE: u32 = 8192;
/// One that couldn't be loaded is asked for again after this, if it is drawn.
const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

#[derive(Default)]
struct Entry {
    picture: Option<Arc<RenderImage>>,
    bytes: usize,
    /// The size it was scaled down for.
    max: Size<u32>,
    /// Every pixel of the file is here: no size needs another copy.
    whole: bool,
    loading: Option<Task<()>>,
    failed: Option<Instant>,
    used: u64,
}

pub struct Images {
    background: Background,
    presigner: Presigner,
    entries: HashMap<String, Entry>,
    clock: u64,
    /// Decoding takes far more memory than the result: one at a time.
    turn: Arc<Mutex<()>>,
}

impl Images {
    pub fn new(background: Background, presigner: Presigner) -> Self {
        Self {
            background,
            presigner,
            entries: HashMap::new(),
            clock: 0,
            turn: Arc::default(),
        }
    }

    /// The picture of the file `key`, to be drawn at `max` physical pixels at most. While a
    /// larger copy loads, the one there is.
    pub fn get(
        &mut self,
        key: &str,
        url: Option<&str>,
        max: Size<u32>,
        cx: &mut Context<Self>,
    ) -> Picture {
        self.clock += 1;
        let entry = self.entries.entry(key.to_owned()).or_default();
        entry.used = self.clock;
        let fits = entry.max.width >= max.width && entry.max.height >= max.height;
        let enough = entry.picture.is_some() && (entry.whole || fits);
        let failed = entry.failed.is_some_and(|at| at.elapsed() < RETRY_AFTER);
        if !enough && !failed && entry.loading.is_none() {
            let (background, turn) = (self.background.clone(), self.turn.clone());
            let file = download(
                self.presigner.clone(),
                key.to_owned(),
                url.map(str::to_owned),
            );
            let key = key.to_owned();
            entry.loading = Some(cx.spawn(async move |this, cx| {
                let decoded = match background.run(file).await {
                    Ok(Some(bytes)) => {
                        let _turn = turn.lock().await;
                        cx.background_executor()
                            .spawn(async move { decode(bytes, max) })
                            .await
                    }
                    _ => None,
                };
                let _ = this.update(cx, |this, cx| this.loaded(&key, max, decoded, cx));
            }));
        }
        match &entry.picture {
            Some(picture) => Picture::Ready(picture.clone()),
            None if failed => Picture::Failed,
            None => Picture::Loading,
        }
    }

    /// The first frame of the video `key`, as [`Self::get`] does with a picture.
    pub fn first_frame(
        &mut self,
        key: &str,
        url: Option<&str>,
        max: Size<u32>,
        cx: &mut Context<Self>,
    ) -> Picture {
        self.clock += 1;
        let kept = format!("{FRAME}{key}");
        let entry = self.entries.entry(kept.clone()).or_default();
        entry.used = self.clock;
        let failed = entry.failed.is_some();
        if entry.picture.is_none() && !failed && entry.loading.is_none() {
            let (presigner, turn) = (self.presigner.clone(), self.turn.clone());
            let (key, url) = (key.to_owned(), url.map(str::to_owned));
            let address = self.background.run(async move {
                match url.filter(|url| model::is_usable_url(url, now_ms())) {
                    Some(url) => Some(url),
                    None => presigner.get(&key, None).await.ok(),
                }
            });
            entry.loading = Some(cx.spawn(async move |this, cx| {
                let decoded = match address.await {
                    Ok(Some(url)) => {
                        let _turn = turn.lock().await;
                        cx.background_executor()
                            .spawn(async move { drawn(frame::first(&url)?, max) })
                            .await
                    }
                    _ => None,
                };
                let _ = this.update(cx, |this, cx| this.loaded(&kept, max, decoded, cx));
            }));
        }
        match &entry.picture {
            Some(picture) => Picture::Ready(picture.clone()),
            None if failed => Picture::Failed,
            None => Picture::Loading,
        }
    }

    /// The copy there is of `key`, whatever its size.
    pub fn peek(&self, key: &str) -> Option<Arc<RenderImage>> {
        self.entries.get(key)?.picture.clone()
    }

    /// The first frame there is of the video `key`.
    pub fn frame_of(&self, key: &str) -> Option<Arc<RenderImage>> {
        self.peek(&format!("{FRAME}{key}"))
    }

    /// Drops one picture, in memory and on the graphics card.
    pub fn forget(&mut self, key: &str, cx: &mut App) {
        if let Some(picture) = self.entries.remove(key).and_then(|entry| entry.picture) {
            cx.drop_image(picture, None);
        }
    }

    /// Drops them all: another conversation is open, or the window is hidden. It doesn't
    /// notify, or a hidden window would load them again.
    pub fn clear(&mut self, cx: &mut App) {
        for picture in self.entries.drain().filter_map(|(_, entry)| entry.picture) {
            cx.drop_image(picture, None);
        }
    }

    fn loaded(
        &mut self,
        key: &str,
        max: Size<u32>,
        decoded: Option<(RenderImage, bool)>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        entry.loading = None;
        match decoded {
            Some((picture, whole)) => {
                entry.failed = None;
                entry.max = max;
                entry.whole = whole;
                entry.bytes = picture.as_bytes(0).map_or(0, <[u8]>::len);
                if let Some(smaller) = entry.picture.replace(Arc::new(picture)) {
                    cx.drop_image(smaller, None);
                }
                self.trim(key, cx);
            }
            None => entry.failed = Some(Instant::now()),
        }
        cx.notify();
    }

    /// The least recently drawn go, never the one that just came.
    fn trim(&mut self, newest: &str, cx: &mut App) {
        let mut kept: usize = self.entries.values().map(|entry| entry.bytes).sum();
        while kept > KEPT_BYTES {
            let oldest = self
                .entries
                .iter()
                .filter(|(key, entry)| entry.bytes > 0 && key.as_str() != newest)
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, entry)| (key.clone(), entry.bytes));
            let Some((key, bytes)) = oldest else { return };
            self.forget(&key, cx);
            kept -= bytes;
        }
    }
}

/// The file, from the address the message came with or, when that one is missing, expired
/// or refused, from a new one.
async fn download(presigner: Presigner, key: String, url: Option<String>) -> Option<Vec<u8>> {
    // Not a file of a message: the picture of a link, by its address.
    if key.starts_with("https://") {
        return files::fetch(&key, MAX_LINK_BYTES).await.ok();
    }
    if let Some(url) = url.filter(|url| model::is_usable_url(url, now_ms()))
        && let Ok(bytes) = files::fetch(&url, MAX_FILE_BYTES).await
    {
        return Some(bytes);
    }
    let url = presigner.get(&key, None).await.ok()?;
    files::fetch(&url, MAX_FILE_BYTES).await.ok()
}

/// The picture (the first frame of an animation) at `max` pixels at most, and whether that
/// is every pixel it has.
fn decode(bytes: Vec<u8>, max: Size<u32>) -> Option<(RenderImage, bool)> {
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().ok()?;
    limits.reserve(decoder.total_bytes()).ok()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;

    // Scaled before it is turned, which is cheaper: then the sides are the other way round.
    let on_its_side = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    let (max_width, max_height) = match on_its_side {
        true => (max.height, max.width),
        false => (max.width, max.height),
    };
    let (width, height) = (picture.width(), picture.height());
    let scale = scale_to_fit(width, height, max_width, max_height);
    if scale < 1. {
        let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        picture = picture.thumbnail_exact(scaled(width), scaled(height));
    }
    picture.apply_orientation(orientation);
    Some((rendered(picture)?, scale >= 1.))
}

/// A picture already in memory, at `max` pixels at most.
fn drawn(picture: DynamicImage, max: Size<u32>) -> Option<(RenderImage, bool)> {
    let (width, height) = (picture.width(), picture.height());
    let scale = scale_to_fit(width, height, max.width, max.height);
    let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    let picture = match scale < 1. {
        true => picture.thumbnail_exact(scaled(width), scaled(height)),
        false => picture,
    };
    Some((rendered(picture)?, scale >= 1.))
}

fn rendered(picture: DynamicImage) -> Option<RenderImage> {
    let mut pixels = picture.into_rgba8();
    // GPUI draws BGRA.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let (width, height) = pixels.dimensions();
    let frame = ImageFrame::from_bgra(width, height, pixels.into_raw(), Duration::ZERO).ok()?;
    Some(RenderImage::from_frames([frame]))
}

/// Never more than 1: pictures aren't stored larger than they are.
fn scale_to_fit(width: u32, height: u32, max_width: u32, max_height: u32) -> f64 {
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    (f64::from(max_width.min(MAX_SIDE)) / width)
        .min(f64::from(max_height.min(MAX_SIDE)) / height)
        .min((MAX_PIXELS / (width * height)).sqrt())
        .min(1.)
}

#[cfg(test)]
mod tests {
    use gpui::size;
    use image::{ImageFormat, Rgb, RgbImage};

    use super::*;

    #[test]
    fn pictures_only_shrink_and_stay_within_the_limits() {
        assert_eq!(scale_to_fit(100, 50, 400, 400), 1.);
        assert_eq!(scale_to_fit(800, 400, 400, 400), 0.5);
        assert_eq!(scale_to_fit(3840, 2160, u32::MAX, u32::MAX), 1.);
        let scale = scale_to_fit(12_000, 9_000, u32::MAX, u32::MAX);
        assert!(12_000. * scale * 9_000. * scale <= MAX_PIXELS + 1.);
        assert!(100_000. * scale_to_fit(100_000, 10, u32::MAX, u32::MAX) <= f64::from(MAX_SIDE));
    }

    #[test]
    fn a_picture_is_scaled_and_its_colours_put_in_order() {
        let mut png = Cursor::new(Vec::new());
        RgbImage::from_pixel(8, 4, Rgb([255, 128, 0]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let (picture, whole) = decode(png.into_inner(), size(4, 4)).unwrap();
        assert!(!whole);
        assert_eq!(picture.as_bytes(0).unwrap().len(), 4 * 2 * 4);
        assert_eq!(&picture.as_bytes(0).unwrap()[..4], [0, 128, 255, 255]);
        assert!(decode(b"not a picture".to_vec(), size(4, 4)).is_none());
    }
}
