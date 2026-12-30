//! What GPUI doesn't read or write of the clipboard: formatted text.

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::core::w;

struct Open;

impl Open {
    fn new() -> Option<Self> {
        // Another program may have it for an instant: then it is pasted as plain text.
        unsafe { OpenClipboard(None) }.is_ok().then_some(Self)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// The HTML that was copied, if what was copied had it.
pub fn html() -> Option<String> {
    unsafe {
        let format = RegisterClipboardFormatW(w!("HTML Format"));
        let _open = Open::new()?;
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(memory).cast::<u8>();
        if start.is_null() {
            return None;
        }
        // The clipboard's until it is closed: copied out before.
        let bytes = std::slice::from_raw_parts(start, GlobalSize(memory)).to_vec();
        let _ = GlobalUnlock(memory);
        fragment(&String::from_utf8_lossy(&bytes))
    }
}

/// Windows writes before it where the part that was selected starts and ends, in bytes.
fn fragment(text: &str) -> Option<String> {
    let at = |name: &str| -> Option<usize> {
        let line = text
            .lines()
            .take(12)
            .find_map(|line| line.strip_prefix(name));
        line?.trim().parse().ok()
    };
    let found = at("StartFragment:").zip(at("EndFragment:"));
    let found = found.and_then(|(start, end)| text.get(start..end));
    let whole = || text.find('<').map(|start| &text[start..]);
    found.or_else(whole).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::fragment;

    #[test]
    fn only_what_was_selected_is_read() {
        let body = "<html><body><!--StartFragment--><b>año</b><!--EndFragment--></body></html>";
        let head = |start: usize, end: usize| {
            format!("Version:0.9\r\nStartFragment:{start:08}\r\nEndFragment:{end:08}\r\n")
        };
        let before = head(0, 0).len();
        let start = before + body.find("<b>").unwrap();
        let end = start + "<b>año</b>".len();
        let text = format!("{}{body}", head(start, end));
        assert_eq!(fragment(&text).as_deref(), Some("<b>año</b>"));
        // Without the numbers, all of it.
        assert_eq!(
            fragment("Version:1\r\n<i>x</i>").as_deref(),
            Some("<i>x</i>")
        );
    }
}
