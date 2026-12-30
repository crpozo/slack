//! The window as the desktop sees it, and what is asked of the file manager.

use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use gpui::{Bounds, Window, WindowBounds, point, px, size};
use raw_window_handle::{
    HasDisplayHandle as _, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use serde::{Deserialize, Serialize};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::{self, XdgActivationV1};

use super::bus;
use crate::platform::Activation;

/// How large the window is when it isn't maximized. Wayland doesn't say where it is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    width: f32,
    height: f32,
    maximized: bool,
}

pub fn save(window: &Window, path: &Path) {
    let (bounds, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, true),
    };
    let placement = Placement {
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
        maximized,
    };
    let written = serde_json::to_vec(&placement)
        .map_err(std::io::Error::from)
        .and_then(|json| std::fs::write(path, json));
    if let Err(err) = written {
        log::warn!("couldn't keep the window's size: {}", err.kind());
    }
}

/// For the window that is about to be opened.
pub fn restore(path: &Path) -> Option<Placement> {
    let kept: Placement = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let sane = |side: f32| (200. ..20_000.).contains(&side);
    (sane(kept.width) && sane(kept.height)).then_some(kept)
}

impl Placement {
    pub fn bounds(&self) -> Option<WindowBounds> {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(self.width), px(self.height)));
        Some(match self.maximized {
            true => WindowBounds::Maximized(bounds),
            false => WindowBounds::Windowed(bounds),
        })
    }

    /// It was opened with them.
    pub fn apply(self, _: &Window) {}
}

/// There is none: nothing goes inside a window that isn't of the same program.
pub fn handle_of(_: &Window) -> Option<isize> {
    None
}

/// Of a window inside this one: there are none.
pub fn focus(_: &Window) {}

/// Brings it to the front. Without the right to (from the click that asked for it), Wayland
/// only says that the window wants to be seen.
pub fn show(window: &Window, activation: Activation) {
    let shown = activation.map(|token| activate(window, token));
    match shown {
        Some(Ok(())) => {}
        Some(Err(err)) => {
            log::info!("the window can't come to the front by itself: {err:#}");
            window.activate_window();
        }
        None => window.activate_window(),
    }
}

/// GPUI only knows how to ask for a right of its own, not how to use one it was given.
fn activate(window: &Window, token: String) -> anyhow::Result<()> {
    let surface = HasWindowHandle::window_handle(window)?.as_raw();
    let display = window.display_handle()?.as_raw();
    let (RawWindowHandle::Wayland(surface), RawDisplayHandle::Wayland(display)) =
        (surface, display)
    else {
        anyhow::bail!("this isn't Wayland");
    };
    with_token(display.display, surface.surface, token)
}

struct Activating;

fn with_token(
    display: NonNull<std::ffi::c_void>,
    surface: NonNull<std::ffi::c_void>,
    token: String,
) -> anyhow::Result<()> {
    // SAFETY: both are the window's, which is alive for as long as this lasts, and this is the
    // thread that reads from them.
    let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.as_ptr().cast()) }?;
    let surface = WlSurface::from_id(&connection, id)?;
    let (globals, queue) = registry_queue_init::<Activating>(&connection)?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ())?;
    activation.activate(token, &surface);
    activation.destroy();
    connection.flush()?;
    Ok(())
}

impl Dispatch<WlRegistry, GlobalListContents> for Activating {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for Activating {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: xdg_activation_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[zbus::proxy(
    interface = "org.freedesktop.FileManager1",
    default_service = "org.freedesktop.FileManager1",
    default_path = "/org/freedesktop/FileManager1"
)]
trait FileManager {
    fn show_items(&self, uris: &[&str], startup_id: &str) -> zbus::Result<()>;
}

/// Opens the file manager with the file selected.
pub fn reveal(path: &Path) {
    let path = path.to_owned();
    let spawned = std::thread::Builder::new()
        .name("reveal".into())
        .spawn(move || {
            if let Err(err) = futures::executor::block_on(select_in_file_manager(&path)) {
                log::info!("the file manager can't select a file: {err}");
                open_folder(&path);
            }
        });
    if let Err(err) = spawned {
        log::warn!("couldn't start a thread: {err}");
    }
}

async fn select_in_file_manager(path: &Path) -> zbus::Result<()> {
    let files = FileManagerProxy::new(&bus::session().await?).await?;
    files.show_items(&[&address(path)], "").await
}

fn open_folder(path: &Path) {
    let folder = path.parent().map_or_else(PathBuf::new, Path::to_owned);
    let opened = std::process::Command::new("xdg-open").arg(folder).status();
    if !opened.is_ok_and(|status| status.success()) {
        log::warn!("couldn't show the file in its folder");
    }
}

/// `file://` and the path, with what an address can't have written as `%20`.
fn address(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;

    let mut address = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                address.push(byte.into())
            }
            _ => address.push_str(&format!("%{byte:02X}")),
        }
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_becomes_an_address() {
        let path = Path::new("/home/ana/Descargas/informe año #1.pdf");
        assert_eq!(
            address(path),
            "file:///home/ana/Descargas/informe%20a%C3%B1o%20%231.pdf"
        );
    }
}
