//! A picture of a video: its first frame, read with Windows' own codecs. It only downloads the
//! part it needs, and nothing of it stays loaded afterwards.

use image::{DynamicImage, RgbaImage};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, MF_API_VERSION, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_VIDEO_ROTATION, MF_SDK_VERSION,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR,
    MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Video,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{HSTRING, Result};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// The first samples may have no picture in them.
const TRIES: usize = 30;
const MAX_SIDE: u32 = 8192;

/// It waits for the network: not on the window's thread. `None`: Windows can't read it.
pub fn first(url: &str) -> Option<DynamicImage> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let started = MFStartup(MF_SDK_VERSION << 16 | MF_API_VERSION, MFSTARTUP_LITE);
        let frame = started.and_then(|()| {
            let frame = read(url);
            let _ = MFShutdown();
            frame
        });
        if com.is_ok() {
            CoUninitialize();
        }
        match frame {
            Ok(frame) => frame,
            Err(err) => {
                // Without the address, which is signed.
                log::info!("no picture of a video: {}", err.code());
                None
            }
        }
    }
}

unsafe fn read(url: &str) -> Result<Option<DynamicImage>> {
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1)?;
        if let Some(attributes) = &attributes {
            // Whatever it comes in, it is handed over as plain pixels.
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        }
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(url), attributes.as_ref())?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(STREAM, true)?;
        let turned = reader
            .GetNativeMediaType(STREAM, 0)
            .and_then(|native| native.GetUINT32(&MF_MT_VIDEO_ROTATION))
            .unwrap_or(0);
        let wanted: IMFMediaType = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(STREAM, None, &wanted)?;

        for _ in 0..TRIES {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                let shape = reader.GetCurrentMediaType(STREAM)?;
                let packed = shape.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let (width, height) = ((packed >> 32) as u32, packed as u32);
                // Negative: the rows go from the bottom up.
                let stride = shape
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .map_or(width as i32 * 4, |stride| stride as i32);
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut length))?;
                let bytes = std::slice::from_raw_parts(data, length as usize);
                let picture = pixels(bytes, width, height, stride);
                buffer.Unlock()?;
                return Ok(picture.map(|picture| match turned {
                    90 => picture.rotate90(),
                    180 => picture.rotate180(),
                    270 => picture.rotate270(),
                    _ => picture,
                }));
            }
            let over = MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0;
            if flags & over as u32 != 0 {
                break;
            }
        }
        Ok(None)
    }
}

/// Windows' BGRX rows as a picture.
fn pixels(bytes: &[u8], width: u32, height: u32, stride: i32) -> Option<DynamicImage> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let (row, step) = (width as usize * 4, stride.unsigned_abs() as usize);
    if step < row || bytes.len() < step * (height as usize - 1) + row {
        return None;
    }
    let mut picture = RgbaImage::new(width, height);
    for (y, line) in picture.chunks_exact_mut(row).enumerate() {
        let from = match stride < 0 {
            true => height as usize - 1 - y,
            false => y,
        };
        let source = &bytes[from * step..from * step + row];
        for (to, from) in line.chunks_exact_mut(4).zip(source.chunks_exact(4)) {
            to.copy_from_slice(&[from[2], from[1], from[0], 255]);
        }
    }
    Some(DynamicImage::ImageRgba8(picture))
}

#[cfg(test)]
mod tests {
    use super::pixels;

    #[test]
    fn rows_come_out_the_right_way_up_and_in_colour() {
        // Two rows of one pixel, with four bytes of padding: blue and red.
        let bytes = [255, 0, 0, 0, 9, 9, 9, 9, 0, 0, 255, 0, 9, 9, 9, 9];
        let top = |stride| pixels(&bytes, 1, 2, stride).unwrap().into_rgba8()[(0, 0)].0;
        assert_eq!(top(8), [0, 0, 255, 255]);
        assert_eq!(top(-8), [255, 0, 0, 255]);
        assert!(pixels(&bytes, 1, 3, 8).is_none());
    }
}
