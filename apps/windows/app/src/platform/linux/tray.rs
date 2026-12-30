//! The icon in the top bar (StatusNotifierItem: Ubuntu's AppIndicators, KDE…), which D-Bus
//! wakes when the person has done something on it.

use futures::channel::mpsc::UnboundedSender;
use image::imageops::FilterType;
use ksni::blocking::{Handle, TrayMethods as _};
use ksni::menu::{MenuItem, StandardItem};

use crate::platform::{TrayEvent, paint_dot};

const NAME: &str = "MindfulTech Slack";
const ICON: &[u8] = include_bytes!("../../../../../desktop/src-tauri/icons/128x128.png");
/// Twice what the bar shows, for screens at 200 %.
const SIDE: u32 = 48;

pub struct Tray(Handle<Item>);

struct Item {
    events: UnboundedSender<TrayEvent>,
    plain: Vec<ksni::Icon>,
    dotted: Vec<ksni::Icon>,
    unread: u32,
}

impl Tray {
    /// It fails if nothing in the desktop shows these icons.
    pub fn new(events: UnboundedSender<TrayEvent>) -> anyhow::Result<Self> {
        let icon = image::load_from_memory(ICON)?
            .resize_exact(SIDE, SIDE, FilterType::Lanczos3)
            .into_rgba8();
        let plain: Vec<[u8; 4]> = icon.pixels().map(|pixel| pixel.0).collect();
        let mut dotted = plain.clone();
        paint_dot(&mut dotted, SIDE as usize, [235., 60., 60.]);
        let item = Item {
            events,
            plain: vec![argb(&plain)],
            dotted: vec![argb(&dotted)],
            unread: 0,
        };
        Ok(Self(item.spawn()?))
    }

    pub fn set_unread(&self, count: u32) {
        self.0.update(|item| item.unread = count);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.0.shutdown().wait();
    }
}

impl Item {
    fn send(&self, event: TrayEvent) {
        let _ = self.events.unbounded_send(event);
    }
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "mindfultech-slack".into()
    }

    fn title(&self) -> String {
        match self.unread {
            0 => NAME.into(),
            unread => format!("{NAME}: {unread} unread"),
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        match self.unread {
            0 => self.plain.clone(),
            _ => self.dotted.clone(),
        }
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.title(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32, token: Option<String>) {
        self.send(TrayEvent::Open(token));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Open".into(),
                activate: Box::new(|item: &mut Self, token| item.send(TrayEvent::Open(token))),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|item: &mut Self, _| item.send(TrayEvent::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// As the protocol sends them: alpha first.
fn argb(pixels: &[[u8; 4]]) -> ksni::Icon {
    let flipped = pixels.iter().flat_map(|&[r, g, b, a]| [a, r, g, b]);
    ksni::Icon {
        width: SIDE as i32,
        height: SIDE as i32,
        data: flipped.collect(),
    }
}
