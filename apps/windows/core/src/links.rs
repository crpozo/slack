//! The links of a message, found and read as the web app does (`apps/web/src/lib/youtube.ts`
//! and `linkPreview.ts`): not the ones inside code, which is someone showing an address.

use std::sync::LazyLock;

use regex::Regex;
use reqwest::Url;

/// At most this many videos under one message.
const MAX_VIDEOS: usize = 2;

static CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)```.*?```|`[^`\n]*`").expect("a valid pattern"));
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    // URL_PATTERN of packages/shared/src/media.ts.
    Regex::new(r#"\bhttps?://[^\s<]*[^\s<.,;:!?)\]'"]"#).expect("a valid pattern")
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Video {
    pub id: String,
    /// Where to start, in seconds.
    pub start: u32,
}

impl Video {
    /// Every video has one.
    pub fn thumbnail(&self) -> String {
        format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", self.id)
    }

    /// The player, which leaves no cookies until it plays.
    pub fn embed(&self) -> String {
        let start = match self.start {
            0 => String::new(),
            seconds => format!("&start={seconds}"),
        };
        format!(
            "https://www.youtube-nocookie.com/embed/{}?autoplay=1&rel=0&playsinline=1{start}",
            self.id
        )
    }
}

fn links(text: &str) -> Vec<String> {
    if !text.contains("http") {
        return Vec::new();
    }
    let prose = CODE.replace_all(text, " ");
    LINK.find_iter(&prose)
        .map(|m| m.as_str().to_owned())
        .collect()
}

/// `90`, `90s`, `1m30s` or `1h2m3s`; anything else is 0.
fn seconds(value: &str) -> u32 {
    let (mut total, mut digits) = (0u32, String::new());
    for c in value.chars() {
        let unit = match c {
            '0'..='9' => {
                digits.push(c);
                continue;
            }
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return 0,
        };
        let Ok(count) = std::mem::take(&mut digits).parse::<u32>() else {
            return 0;
        };
        total = total.saturating_add(count.saturating_mul(unit));
    }
    match digits.is_empty() {
        true => total,
        false => total.saturating_add(digits.parse().unwrap_or(0)),
    }
}

/// The YouTube video a link points at.
pub fn video_of(link: &str) -> Option<Video> {
    let url = Url::parse(link).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let query = |name: &str| {
        let mut pairs = url.query_pairs();
        pairs
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let mut path = url.path_segments()?;
    let id = match url.host_str()? {
        "youtu.be" | "www.youtu.be" => path.next()?.to_owned(),
        "youtube.com"
        | "www.youtube.com"
        | "m.youtube.com"
        | "music.youtube.com"
        | "youtube-nocookie.com"
        | "www.youtube-nocookie.com" => match path.next()? {
            "watch" => query("v")?,
            "shorts" | "embed" | "live" | "v" => path.next()?.to_owned(),
            _ => return None,
        },
        _ => return None,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if id.len() != 11 || !id.chars().all(plain) {
        return None;
    }
    let start = query("t").or_else(|| query("start")).unwrap_or_default();
    Some(Video {
        id,
        start: seconds(&start),
    })
}

/// The videos a message links to, in order, each once.
pub fn videos_in(text: &str) -> Vec<Video> {
    let mut videos: Vec<Video> = Vec::new();
    for video in links(text).iter().filter_map(|link| video_of(link)) {
        if !videos.iter().any(|v| v.id == video.id) {
            videos.push(video);
        }
        if videos.len() == MAX_VIDEOS {
            break;
        }
    }
    videos
}

pub fn first_link(text: &str) -> Option<String> {
    links(text).into_iter().next()
}

/// The link a message shows its page of: its first one, unless it is a video.
pub fn preview_link(text: &str) -> Option<String> {
    let mut links = links(text).into_iter();
    links.find(|link| link.starts_with("https://") && video_of(link).is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_are_found_however_they_are_linked() {
        let of = |link: &str| video_of(link).map(|v| (v.id, v.start));
        let id = || "dQw4w9WgXcQ".to_owned();
        for (link, start) in [
            ("https://www.youtube.com/watch?v=dQw4w9WgXcQ", 0),
            ("https://youtu.be/dQw4w9WgXcQ?t=1m30s", 90),
            ("https://m.youtube.com/watch?list=x&v=dQw4w9WgXcQ&t=42", 42),
            ("https://youtube.com/shorts/dQw4w9WgXcQ", 0),
        ] {
            assert_eq!(of(link), Some((id(), start)), "{link}");
        }
        assert_eq!(of("https://www.youtube.com/@canal"), None);
        assert_eq!(of("https://youtu.be/corto"), None);
        assert_eq!(of("https://example.test/watch?v=dQw4w9WgXcQ"), None);
    }

    #[test]
    fn a_link_in_code_or_a_video_has_no_preview() {
        let text = "`https://a.test/x` y https://youtu.be/dQw4w9WgXcQ, mira (https://b.test/y).";
        assert_eq!(preview_link(text).as_deref(), Some("https://b.test/y"));
        assert_eq!(videos_in(text).len(), 1);
        assert_eq!(preview_link("```\nhttps://a.test\n```"), None);
    }
}
