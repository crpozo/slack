//! A picture of a video: its first frame, read with GStreamer. It only downloads the part it
//! needs, and nothing of it stays loaded afterwards.

use anyhow::Context as _;
use gstreamer as gst;
use gstreamer::prelude::*;
use image::{DynamicImage, RgbaImage};

const PATIENCE: gst::ClockTime = gst::ClockTime::from_seconds(20);
const MAX_SIDE: u32 = 8192;

/// It waits for the network: not on the window's thread. `None`: there is no codec for it.
pub fn first(url: &str) -> Option<DynamicImage> {
    match read(url) {
        Ok(picture) => Some(picture),
        Err(err) => {
            // Without the address, which is signed.
            log::info!("no picture of a video: {err}");
            None
        }
    }
}

fn read(url: &str) -> anyhow::Result<DynamicImage> {
    gst::init()?;
    // Whatever it comes in, it is handed over the right way up and as plain pixels.
    let picture = "videoflip method=automatic ! videoconvert \
                   ! video/x-raw,format=RGBA ! fakesink name=picture enable-last-sample=true";
    let picture = gst::parse::bin_from_description(picture, true)?;
    let sink = picture.by_name("picture").context("there is no sink")?;
    let player = gst::ElementFactory::make("playbin")
        .property("uri", url)
        .property("video-sink", &picture)
        .build()?;
    // The picture alone: not its sound, nor its subtitles.
    player.set_property_from_str("flags", "video");

    // `Paused` is reached with the first frame in the sink.
    let shown = player
        .set_state(gst::State::Paused)
        .map_err(anyhow::Error::from)
        .and_then(|_| {
            let (changed, state, _) = player.state(PATIENCE);
            changed?;
            anyhow::ensure!(state == gst::State::Paused, "it took too long");
            let sample = sink.property::<Option<gst::Sample>>("last-sample");
            pixels(&sample.context("it has no pictures")?)
        });
    let _ = player.set_state(gst::State::Null);
    shown
}

fn pixels(sample: &gst::Sample) -> anyhow::Result<DynamicImage> {
    let caps = sample.caps().and_then(|caps| caps.structure(0));
    let shape = caps.context("it has no shape")?;
    let side = |name| anyhow::Ok(u32::try_from(shape.get::<i32>(name)?)?);
    let (width, height) = (side("width")?, side("height")?);
    anyhow::ensure!(width <= MAX_SIDE && height <= MAX_SIDE, "it is too large");
    let buffer = sample.buffer().context("it is empty")?.map_readable()?;
    // Rows of RGBA have nothing between them.
    let bytes = buffer.get(..width as usize * height as usize * 4);
    let bytes = bytes.context("it isn't whole")?.to_vec();
    let picture = RgbaImage::from_raw(width, height, bytes).context("it isn't whole")?;
    Ok(DynamicImage::ImageRgba8(picture))
}
