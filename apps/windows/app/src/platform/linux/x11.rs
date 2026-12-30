//! What the window of a call asks of the desktop, as any X11 app may (EWMH).

use anyhow::Context as _;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window,
};
use x11rb::rust_connection::RustConnection;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_CLIENT_LIST,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_STICKY,
        _NET_ACTIVE_WINDOW,
    }
}

/// Who asks: the person, through this app.
const FROM_THE_PERSON: u32 = 2;

struct Desktop {
    connection: RustConnection,
    root: Window,
    atoms: Atoms,
}

/// Also under Wayland, where Xwayland starts when something asks for it.
pub fn is_there() -> bool {
    x11rb::connect(None).is_ok()
}

/// Over the other windows, and on every workspace.
pub fn keep_above(pid: u32, on: bool) -> anyhow::Result<()> {
    let desktop = Desktop::connect()?;
    let atoms = &desktop.atoms;
    let state = [
        on.into(),
        atoms._NET_WM_STATE_ABOVE,
        atoms._NET_WM_STATE_STICKY,
        FROM_THE_PERSON,
        0,
    ];
    desktop.ask(desktop.window_of(pid)?, atoms._NET_WM_STATE, state)
}

pub fn focus(pid: u32) -> anyhow::Result<()> {
    let desktop = Desktop::connect()?;
    let asked = [FROM_THE_PERSON, 0, 0, 0, 0];
    let kind = desktop.atoms._NET_ACTIVE_WINDOW;
    desktop.ask(desktop.window_of(pid)?, kind, asked)
}

impl Desktop {
    fn connect() -> anyhow::Result<Self> {
        let (connection, screen) = x11rb::connect(None)?;
        let root = connection.setup().roots[screen].root;
        let atoms = Atoms::new(&connection)?.reply()?;
        Ok(Self {
            connection,
            root,
            atoms,
        })
    }

    /// The first one of that process, or of one it started: a launcher may be in between.
    fn window_of(&self, pid: u32) -> anyhow::Result<Window> {
        let windows = self.numbers(self.root, self.atoms._NET_CLIENT_LIST, AtomEnum::WINDOW)?;
        let ours = |window: &Window| {
            let owner = self.numbers(*window, self.atoms._NET_WM_PID, AtomEnum::CARDINAL);
            let owner = owner.ok().and_then(|owner| owner.first().copied());
            owner.is_some_and(|owner| descends_from(owner, pid))
        };
        let found = windows.into_iter().find(ours);
        found.context("the window isn't there")
    }

    fn numbers(&self, of: Window, property: u32, kind: AtomEnum) -> anyhow::Result<Vec<u32>> {
        let connection = &self.connection;
        let asked = connection.get_property(false, of, property, kind, 0, 4096)?;
        let numbers = asked.reply()?.value32().map(Iterator::collect);
        Ok(numbers.unwrap_or_default())
    }

    fn ask(&self, window: Window, kind: u32, data: [u32; 5]) -> anyhow::Result<()> {
        let message = ClientMessageEvent::new(32, window, kind, data);
        let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.connection
            .send_event(false, self.root, to, message)?
            .check()?;
        Ok(())
    }
}

fn descends_from(mut pid: u32, ancestor: u32) -> bool {
    // Up to the first process of all.
    while pid > 1 {
        if pid == ancestor {
            return true;
        }
        let Some(parent) = parent_of(pid) else { break };
        pid = parent;
    }
    false
}

fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name comes before, in brackets, and may have anything in it.
    let (_, rest) = stat.rsplit_once(") ")?;
    rest.split(' ').nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_descends_from_whoever_started_it() {
        let this = std::process::id();
        assert!(descends_from(this, this));
        assert!(descends_from(this, parent_of(this).unwrap()));
        assert!(!descends_from(parent_of(this).unwrap(), this));
    }
}
