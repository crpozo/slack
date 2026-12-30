//! Files, straight to and from storage with signed URLs. Those URLs are secrets: no
//! error or log here carries one, nor reqwest's text, which does.

#[cfg(windows)]
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageReader, ImageResult, Limits, Rgb, RgbImage};
use reqwest::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Body, Client, Response};
use tokio::time::timeout;

use crate::model::Attachment;
use crate::presign::Presigner;

// The same as the web's: packages/shared/src/protocol.ts.
const MAX_SIZE: u64 = 500 * 1024 * 1024;
const MAX_NAME: usize = 255;
const THUMBNAIL_SIDE: u32 = 1280;
const MAX_IMAGE_SIDE: u32 = 20_000;
/// Signed into the upload's URL: storage refuses any other.
const CACHED_FOR_EVER: &str = "private, max-age=31536000, immutable";
/// How long an upload's URL lasts.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// A download gives up after this long without a byte.
const STALLED: Duration = Duration::from_secs(30);
const CHUNK: usize = 64 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// Pixels of a picture being scaled down: a larger one goes without a preview.
const MAX_DECODED: u64 = 256 * 1024 * 1024;

const UPLOAD_FAILED: &str = "Upload failed. Check your connection.";
const DOWNLOAD_FAILED: &str = "Couldn't download the file. Check your connection.";
const SAVE_FAILED: &str = "Couldn't save the file.";
const UNREADABLE: &str = "The file can't be read.";

/// Keeps no connection open between files, nor the timer that would close it.
static CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| {
    Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(0)
        .build()
        .inspect_err(|_| log::error!("the client for files couldn't start"))
        .ok()
});

#[derive(Clone)]
pub enum Source {
    Path(PathBuf),
    /// From the clipboard, for example.
    Bytes {
        name: String,
        content_type: String,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub name: String,
    pub content_type: String,
    pub size: u64,
}

/// What it is, or why it can't be sent.
pub fn check(source: &Source) -> Result<Meta, String> {
    let (name, content_type, size) = match source {
        Source::Path(path) => {
            let found = std::fs::metadata(path).map_err(|_| UNREADABLE)?;
            if !found.is_file() {
                return Err("Folders can't be sent.".into());
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let content_type = content_type_of(&name);
            (name.into_owned(), content_type.to_owned(), found.len())
        }
        Source::Bytes {
            name,
            content_type,
            bytes,
        } => {
            let known = !content_type.is_empty();
            let content_type = if known {
                content_type.as_str()
            } else {
                content_type_of(name)
            };
            (name.clone(), content_type.to_owned(), bytes.len() as u64)
        }
    };
    if size == 0 {
        return Err("The file is empty.".into());
    }
    if size > MAX_SIZE {
        return Err("File must be under 500 MB.".into());
    }
    let name = match last_units(&name, MAX_NAME) {
        "" => "file".to_owned(),
        name => name.to_owned(),
    };
    Ok(Meta {
        name,
        content_type,
        size,
    })
}

// --- Sending ---------------------------------------------------------------------

/// Uploads a file, and a smaller copy of it if it is a large picture: the list shows
/// that one. `progress` goes from 0 to 1, on the background thread.
pub async fn upload(
    presigner: &Presigner,
    channel_id: &str,
    source: Source,
    progress: impl Fn(f32) + Send + Sync + 'static,
) -> Result<Attachment, String> {
    let prepared = tokio::task::spawn_blocking(move || prepare(source)).await;
    let (content, meta, picture) = prepared.map_err(|_| UNREADABLE)??;
    let Meta {
        name,
        content_type,
        size,
    } = meta;
    let (width, height, thumbnail) = match picture {
        Some(it) => (Some(it.width), Some(it.height), it.thumbnail),
        None => (None, None, None),
    };

    let signed = presigner
        .put(channel_id, &name, &content_type, size)
        .await?;
    // The preview is a small extra at the end.
    let share = if thumbnail.is_some() { 0.95 } else { 1. };
    let progress = Arc::new(progress);
    let told = progress.clone();
    let tell = move |fraction: f32| told(fraction * share);
    put(&signed.url, content, size, &content_type, tell).await?;

    let mut thumb_key = None;
    if let Some(jpeg) = thumbnail {
        match upload_thumbnail(presigner, channel_id, &name, jpeg).await {
            Ok(key) => thumb_key = Some(key),
            // The original is up, and the list falls back to it.
            Err(_) => log::info!("a picture goes without its preview"),
        }
    }
    progress(1.);
    Ok(Attachment {
        key: signed.key,
        name,
        size,
        content_type,
        duration_ms: None,
        thumb_key,
        width,
        height,
        url: None,
        thumb_url: None,
    })
}

async fn upload_thumbnail(
    presigner: &Presigner,
    channel_id: &str,
    name: &str,
    jpeg: Vec<u8>,
) -> Result<String, String> {
    const JPEG: &str = "image/jpeg";
    let size = jpeg.len() as u64;
    let name = thumbnail_name(name);
    let signed = presigner.put(channel_id, &name, JPEG, size).await?;
    put(&signed.url, Box::new(Cursor::new(jpeg)), size, JPEG, |_| {}).await?;
    Ok(signed.key)
}

type Content = Box<dyn Read + Send>;

fn prepare(source: Source) -> Result<(Content, Meta, Option<Picture>), String> {
    let meta = check(&source)?;
    let picture = if can_measure(&meta.content_type) {
        // Any failure means no preview: the original goes anyway.
        describe(&source).ok()
    } else {
        None
    };
    let content: Content = match source {
        Source::Path(path) => Box::new(File::open(path).map_err(|_| UNREADABLE)?),
        Source::Bytes { bytes, .. } => Box::new(Cursor::new(bytes)),
    };
    Ok((content, meta, picture))
}

struct Sending {
    /// Never more than was signed for, even if the file has grown since.
    content: io::Take<Content>,
    sent: u64,
    told: Option<Instant>,
}

/// Read as the network takes it: the file is never whole in memory.
async fn put(
    url: &str,
    content: Content,
    size: u64,
    content_type: &str,
    progress: impl Fn(f32) + Send + 'static,
) -> Result<(), String> {
    let start = Sending {
        content: content.take(size),
        sent: 0,
        told: None,
    };
    let next = move |mut it: Sending| -> io::Result<Option<(Vec<u8>, Sending)>> {
        let mut chunk = vec![0; CHUNK];
        let read = it.content.read(&mut chunk)?;
        if read == 0 {
            return Ok(None);
        }
        chunk.truncate(read);
        it.sent += read as u64;
        if it.told.is_none_or(|told| told.elapsed() >= PROGRESS_EVERY) {
            it.told = Some(Instant::now());
            progress(it.sent as f32 / size as f32);
        }
        Ok(Some((chunk, it)))
    };
    let body = futures::stream::try_unfold(start, move |it| std::future::ready(next(it)));

    let client = CLIENT.as_ref().ok_or(UPLOAD_FAILED)?;
    let response = client
        .put(url)
        .timeout(UPLOAD_TIMEOUT)
        .header(CONTENT_TYPE, content_type)
        .header(CACHE_CONTROL, CACHED_FOR_EVER)
        // Storage doesn't take a body of unknown length.
        .header(CONTENT_LENGTH, size)
        .body(Body::wrap_stream(body))
        .send()
        .await
        .map_err(|_| UPLOAD_FAILED)?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        return Err(format!("Upload failed (HTTP {status})."));
    }
    Ok(())
}

// --- Pictures --------------------------------------------------------------------

struct Picture {
    /// Of what the list shows: the thumbnail, when there is one.
    width: u32,
    height: u32,
    /// JPEG.
    thumbnail: Option<Vec<u8>>,
}

fn can_measure(content_type: &str) -> bool {
    matches!(
        content_type,
        "image/jpeg" | "image/png" | "image/webp" | "image/gif" | "image/bmp"
    )
}

fn describe(source: &Source) -> ImageResult<Picture> {
    match source {
        Source::Path(path) => measure(BufReader::new(File::open(path)?)),
        Source::Bytes { bytes, .. } => measure(Cursor::new(bytes.as_slice())),
    }
}

/// Measures a picture as it is seen (phones store it turned), and scales it down if it
/// is large. A small one isn't even decoded.
fn measure(content: impl BufRead + Seek) -> ImageResult<Picture> {
    let mut reader = ImageReader::new(content).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (width, height) = decoder.dimensions();

    let longest = width.max(height);
    if longest <= THUMBNAIL_SIDE || decoder.total_bytes() > MAX_DECODED {
        let turned = matches!(
            orientation,
            Orientation::Rotate90
                | Orientation::Rotate270
                | Orientation::Rotate90FlipH
                | Orientation::Rotate270FlipH
        );
        let (width, height) = if turned {
            (height, width)
        } else {
            (width, height)
        };
        return Ok(Picture {
            width,
            height,
            thumbnail: None,
        });
    }

    let scale = f64::from(THUMBNAIL_SIDE) / f64::from(longest);
    let fit = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    let mut small = DynamicImage::from_decoder(decoder)?.thumbnail_exact(fit(width), fit(height));
    small.apply_orientation(orientation);
    let small = on_white(small);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&small)?;
    Ok(Picture {
        width: small.width(),
        height: small.height(),
        thumbnail: Some(jpeg),
    })
}

/// JPEG has no transparency.
fn on_white(image: DynamicImage) -> RgbImage {
    if !image.has_alpha() {
        return image.into_rgb8();
    }
    let image = image.into_rgba8();
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [red, green, blue, alpha] = image.get_pixel(x, y).0;
        let alpha = u16::from(alpha);
        let blend = |it: u8| ((u16::from(it) * alpha + 255 * (255 - alpha)) / 255) as u8;
        Rgb([blend(red), blend(green), blend(blue)])
    })
}

/// `thumb-<name>.jpg`
fn thumbnail_name(name: &str) -> String {
    let base = match name.rsplit_once('.') {
        Some((base, extension)) if !extension.is_empty() => base,
        _ => name,
    };
    match last_units(base, 200) {
        "" => "thumb-image.jpg".to_owned(),
        base => format!("thumb-{base}.jpg"),
    }
}

/// The end of `text`, at most `max` long as JavaScript counts: the server does too.
fn last_units(text: &str, max: usize) -> &str {
    let mut units = 0;
    let mut start = text.len();
    for (at, character) in text.char_indices().rev() {
        units += character.len_utf16();
        if units > max {
            break;
        }
        start = at;
    }
    &text[start..]
}

/// What browsers say of the files people send.
fn content_type_of(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map_or("", |(_, it)| it);
    match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "rtf" => "application/rtf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        _ => "application/octet-stream",
    }
}

// --- Receiving -------------------------------------------------------------------

/// A whole file in memory: for pictures.
pub async fn fetch(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    const TOO_LARGE: &str = "The file is too large.";
    let mut response = get(url).await?;
    let known = response.content_length().unwrap_or(0);
    if known > max_bytes as u64 {
        return Err(TOO_LARGE.into());
    }
    let mut bytes = Vec::with_capacity(known as usize);
    while let Some(chunk) = next_chunk(&mut response).await? {
        if bytes.len() + chunk.as_ref().len() > max_bytes {
            return Err(TOO_LARGE.into());
        }
        bytes.extend_from_slice(chunk.as_ref());
    }
    Ok(bytes)
}

/// To the Downloads folder, as `name (2).ext` if there is a `name.ext` already.
pub async fn save(url: &str, name: &str) -> Result<PathBuf, String> {
    let mut response = get(url).await?;
    let folder = downloads().ok_or("The Downloads folder isn't anywhere.")?;
    let (path, mut file) = create(&folder, &safe_name(name)).map_err(|_| SAVE_FAILED)?;
    mark_as_downloaded(&path);
    let written = async {
        while let Some(chunk) = next_chunk(&mut response).await? {
            file.write_all(chunk.as_ref()).map_err(|_| SAVE_FAILED)?;
        }
        Ok::<(), String>(())
    }
    .await;
    drop(file);
    if written.is_err() {
        // Half a file would look like a good one.
        let _ = std::fs::remove_file(&path);
    }
    written.map(|()| path)
}

/// What is already here, to the Downloads folder, as [`save`] does.
pub fn keep(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let folder = downloads().ok_or("Windows doesn't say where the Downloads folder is.")?;
    let (path, mut file) = create(&folder, &safe_name(name)).map_err(|_| SAVE_FAILED)?;
    mark_as_downloaded(&path);
    let written = file.write_all(bytes);
    drop(file);
    if written.is_err() {
        // Half a file would look like a good one.
        let _ = std::fs::remove_file(&path);
    }
    written.map(|()| path).map_err(|_| SAVE_FAILED.into())
}

async fn get(url: &str) -> Result<Response, String> {
    let client = CLIENT.as_ref().ok_or(DOWNLOAD_FAILED)?;
    let response = timeout(STALLED, client.get(url).send())
        .await
        .map_err(|_| DOWNLOAD_FAILED)?
        .map_err(|_| DOWNLOAD_FAILED)?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        return Err(format!("Couldn't download the file (HTTP {status})."));
    }
    Ok(response)
}

async fn next_chunk(response: &mut Response) -> Result<Option<impl AsRef<[u8]>>, String> {
    let chunk = timeout(STALLED, response.chunk())
        .await
        .map_err(|_| DOWNLOAD_FAILED)?
        .map_err(|_| DOWNLOAD_FAILED)?;
    Ok(chunk)
}

/// Never over another file, even one that appears meanwhile.
fn create(folder: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let (stem, extension) = split_extension(name);
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    for copy in 1..1000 {
        let path = match copy {
            1 => folder.join(name),
            _ => folder.join(format!("{stem} ({copy}){extension}")),
        };
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => last = err,
            Err(err) => return Err(err),
        }
    }
    Err(last)
}

/// With it, Windows warns before running what came from another person, and Office opens
/// it protected.
#[cfg(windows)]
fn mark_as_downloaded(path: &Path) {
    let mut mark = OsString::from(path);
    mark.push(":Zone.Identifier");
    if std::fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n").is_err() {
        // A disk that isn't NTFS has nowhere to keep it.
        log::warn!("a downloaded file couldn't be marked as such");
    }
}

/// Elsewhere nothing that is downloaded can run until its owner says so.
#[cfg(not(windows))]
fn mark_as_downloaded(_: &Path) {}

/// The extension keeps its dot; none if it isn't like one.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= 20 => name.split_at(at),
        _ => (name, ""),
    }
}

/// The sender chose the name: here it becomes one Windows accepts, inside the folder, and
/// that reads as what it is.
fn safe_name(name: &str) -> String {
    const MAX_STEM: usize = 150;
    let clean: String = name
        .chars()
        .filter(|it| !turns_text(*it))
        .map(|it| match it {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            it if it.is_control() => '_',
            it => it,
        })
        .collect();
    let clean = clean.trim_start().trim_end_matches([' ', '.']);
    let (stem, extension) = split_extension(clean);
    let stem: String = stem.chars().take(MAX_STEM).collect();
    if stem.is_empty() {
        return "file".into();
    }
    let reserved = if is_reserved(&stem) { "_" } else { "" };
    format!("{reserved}{stem}{extension}")
}

/// Right-to-left marks: with one, a program can read as `exe.pdf`.
fn turns_text(it: char) -> bool {
    matches!(it, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Names of devices since DOS, whatever comes after the first dot.
fn is_reserved(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem).trim_end();
    let base = base.to_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let number = base.strip_prefix("COM").or(base.strip_prefix("LPT"));
    number.is_some_and(|it| {
        let mut rest = it.chars();
        matches!(rest.next(), Some('0'..='9' | '¹' | '²' | '³')) && rest.next().is_none()
    })
}

#[cfg(windows)]
pub fn downloads() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt as _;
    use std::ptr::null_mut;

    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};

    let mut found: *mut u16 = null_mut();
    unsafe {
        let result = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, null_mut(), &mut found);
        let path = (result >= 0 && !found.is_null()).then(|| {
            let length = (0..).take_while(|&at| *found.add(at) != 0).count();
            let units = std::slice::from_raw_parts(found, length);
            PathBuf::from(OsString::from_wide(units))
        });
        CoTaskMemFree(found.cast::<c_void>());
        path
    }
}

/// Where `user-dirs.dirs` says, which has it in the person's language, or `~/Downloads`.
#[cfg(not(windows))]
pub fn downloads() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let config = match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => dir,
        _ => home.join(".config"),
    };
    let dirs = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let folder = downloads_in(&dirs, &home).unwrap_or_else(|| home.join("Downloads"));
    std::fs::create_dir_all(&folder).ok()?;
    Some(folder)
}

/// `XDG_DOWNLOAD_DIR="$HOME/Descargas"`: a path from the home folder or a whole one.
#[cfg(not(windows))]
fn downloads_in(dirs: &str, home: &Path) -> Option<PathBuf> {
    let line = dirs
        .lines()
        .find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = line.trim().strip_prefix('"')?.strip_suffix('"')?;
    let value = value.replace("\\", "");
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|path| path.is_absolute()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sender_cannot_choose_where_a_file_goes_nor_disguise_it() {
        for (given, safe) in [
            ("informe año.pdf", "informe año.pdf"),
            (r"..\..\Startup\a.bat", ".._.._Startup_a.bat"),
            ("a.txt:Zone.Identifier", "a.txt_Zone.Identifier"),
            ("factura\u{202e}fdp.exe", "facturafdp.exe"),
            ("nul.txt", "_nul.txt"),
            ("COM1", "_COM1"),
            ("company.txt", "company.txt"),
            ("a.exe. .", "a.exe"),
            ("..", "file"),
            ("", "file"),
        ] {
            assert_eq!(safe_name(given), safe, "{given:?}");
        }
        assert!(safe_name(&format!("{}.pdf", "ñ".repeat(400))).ends_with("ñ.pdf"));
        assert!(safe_name(&"a".repeat(400)).len() <= 150);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_downloads_folder_is_where_the_person_has_it() {
        let found = |dirs: &str| downloads_in(dirs, Path::new("/home/ana"));
        let spanish = "# hecho por xdg-user-dirs\nXDG_DOWNLOAD_DIR=\"$HOME/Descargas\"\n";
        assert_eq!(found(spanish), Some("/home/ana/Descargas".into()));
        assert_eq!(
            found("XDG_DOWNLOAD_DIR=\"/mnt/datos\""),
            Some("/mnt/datos".into())
        );
        for nowhere in ["", "XDG_DOWNLOAD_DIR=\"datos\"", "XDG_MUSIC_DIR=\"/a\""] {
            assert_eq!(found(nowhere), None, "{nowhere:?}");
        }
    }

    #[test]
    fn names_as_the_web_sends_them() {
        assert_eq!(thumbnail_name("playa.larga.PNG"), "thumb-playa.larga.jpg");
        assert_eq!(thumbnail_name(".png"), "thumb-image.jpg");
        // An emoji counts as two, and never goes in half.
        assert_eq!(last_units("a😀b", 2), "b");
        assert_eq!(last_units("a😀b", 3), "😀b");
    }

    #[test]
    fn only_a_large_picture_gets_a_thumbnail() {
        let picture = |width, height| {
            let mut png = Cursor::new(Vec::new());
            DynamicImage::new_rgba8(width, height)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            png.set_position(0);
            measure(png).unwrap()
        };
        let small = picture(40, 1280);
        assert_eq!((small.width, small.height), (40, 1280));
        assert!(small.thumbnail.is_none());

        let large = picture(2560, 30);
        assert_eq!((large.width, large.height), (1280, 15));
        let thumbnail = image::load_from_memory(&large.thumbnail.unwrap()).unwrap();
        // What was transparent is white.
        assert_eq!(thumbnail.to_rgb8().get_pixel(5, 5).0, [255, 255, 255]);
    }
}
