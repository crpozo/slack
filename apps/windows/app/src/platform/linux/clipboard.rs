//! What GPUI doesn't read of the clipboard: formatted text, and the files that were copied. It
//! is asked as an X11 app would, also under Wayland: there, a second reader in the same program
//! isn't told what there is, and takes from GPUI the files that are dragged in.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::ensure;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, GetPropertyReply, Property, Window,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;

/// The program it was copied in has to write it, and may be busy.
const PATIENCE: Duration = Duration::from_millis(700);
/// More than anyone pastes in a message.
const MOST: usize = 8 * 1024 * 1024;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        INCR,
        HTML: b"text/html",
        FILES: b"text/uri-list",
        PASTED: b"MINDFULTECH_SLACK_PASTED",
    }
}

#[derive(Debug, Default)]
pub struct Copied {
    /// Of a page or a document, if what was copied had it.
    pub html: Option<String>,
    pub files: Vec<PathBuf>,
}

/// Not on the window's thread: X11 may have to be started for this.
pub fn copied() -> Copied {
    read().unwrap_or_else(|err| {
        log::info!("only plain text can be pasted: {err}");
        Copied::default()
    })
}

fn read() -> anyhow::Result<Copied> {
    let reader = Reader::connect()?;
    let files = reader.ask(reader.atoms.FILES)?;
    let files = files.map_or_else(Vec::new, |list| paths_in(&String::from_utf8_lossy(&list)));
    let html = match files.is_empty() {
        true => reader.ask(reader.atoms.HTML)?,
        false => None,
    };
    let html = html.map(|html| text_of(&html));
    Ok(Copied {
        html: html.filter(|html| !html.is_empty()),
        files,
    })
}

struct Reader {
    connection: RustConnection,
    atoms: Atoms,
    /// Never shown: it is where the answers are left.
    window: Window,
}

impl Reader {
    fn connect() -> anyhow::Result<Self> {
        let (connection, screen) = x11rb::connect(None)?;
        let atoms = Atoms::new(&connection)?.reply()?;
        let window = connection.generate_id()?;
        let root = connection.setup().roots[screen].root;
        let hears = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        let kind = WindowClass::INPUT_ONLY;
        connection.create_window(0, window, root, 0, 0, 1, 1, 0, kind, 0, &hears)?;
        Ok(Self {
            connection,
            atoms,
            window,
        })
    }

    /// `None`: what was copied isn't that.
    fn ask(&self, kind: u32) -> anyhow::Result<Option<Vec<u8>>> {
        let (from, to) = (self.atoms.CLIPBOARD, self.atoms.PASTED);
        let now = x11rb::CURRENT_TIME;
        self.connection
            .convert_selection(self.window, from, kind, to, now)?;
        let answered = self.wait(|event| match event {
            Event::SelectionNotify(answer) => Some(answer.property),
            _ => None,
        })?;
        if answered == x11rb::NONE {
            return Ok(None);
        }
        let first = self.take()?;
        if first.type_ != self.atoms.INCR {
            return Ok(Some(first.value));
        }
        // It is long and comes in pieces, each once the one before was taken. An empty one ends.
        let mut all = Vec::new();
        loop {
            self.wait(|event| match event {
                Event::PropertyNotify(change) => {
                    let ours = change.atom == to && change.state == Property::NEW_VALUE;
                    ours.then_some(())
                }
                _ => None,
            })?;
            let piece = self.take()?.value;
            if piece.is_empty() {
                return Ok(Some(all));
            }
            all.extend(piece);
            ensure!(all.len() <= MOST, "it is too long");
        }
    }

    fn take(&self) -> anyhow::Result<GetPropertyReply> {
        let (window, property) = (self.window, self.atoms.PASTED);
        let most = (MOST / 4) as u32;
        let asked = self
            .connection
            .get_property(true, window, property, AtomEnum::ANY, 0, most)?;
        Ok(asked.reply()?)
    }

    fn wait<T>(&self, found: impl Fn(&Event) -> Option<T>) -> anyhow::Result<T> {
        self.connection.flush()?;
        let until = Instant::now() + PATIENCE;
        loop {
            while let Some(event) = self.connection.poll_for_event()? {
                if let Some(found) = found(&event) {
                    return Ok(found);
                }
            }
            ensure!(Instant::now() < until, "nobody answered");
            std::thread::sleep(Duration::from_millis(3));
        }
    }
}

/// Firefox writes it in UTF-16, with a mark at its beginning.
fn text_of(bytes: &[u8]) -> String {
    match bytes {
        [0xff, 0xfe, rest @ ..] => {
            let units = rest.as_chunks().0.iter().copied().map(u16::from_le_bytes);
            char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// `file:///home/ana/a%20b.png`, one on each line. Only files of this computer.
fn paths_in(list: &str) -> Vec<PathBuf> {
    let addresses = list.lines().filter(|line| !line.starts_with('#'));
    let paths = addresses.filter_map(|line| line.trim().strip_prefix("file://"));
    paths
        .filter(|path| path.starts_with('/'))
        .map(decoded)
        .collect()
}

fn decoded(path: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;

    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let hex = after.get(..2).filter(|_| first == b'%');
        let hex = hex.and_then(|hex| std::str::from_utf8(hex).ok());
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(first);
                rest = after;
            }
        }
    }
    std::ffi::OsString::from_vec(bytes).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_read_as_each_browser_writes_it() {
        assert_eq!(text_of("<b>año</b>".as_bytes()), "<b>año</b>");
        let mut firefox = vec![0xff, 0xfe];
        firefox.extend("<b>año</b>".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(text_of(&firefox), "<b>año</b>");
    }

    #[test]
    fn copied_files_are_those_of_this_computer() {
        let list = "# de prueba\r\nfile:///home/ana/a%C3%B1o%20nuevo.png\r\n\
            https://example.com/x.png\r\nfile://otro/compartido.txt\r\nfile:///tmp/100%.txt\r\n";
        let paths: [PathBuf; 2] = ["/home/ana/año nuevo.png".into(), "/tmp/100%.txt".into()];
        assert_eq!(paths_in(list), paths);
    }
}
