//! MindfulTech Slack, native for Windows and Linux.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod assets;
mod calls;
mod chat;
mod demo;
mod logger;
mod platform;
mod settings;
mod theme;
mod ui;
#[cfg_attr(target_os = "linux", path = "updates_linux.rs")]
mod updates;
mod webapps;

use futures::channel::mpsc;
use gpui::AppContext as _;
use platform::tray::Tray;
use platform::{instance, notify};
use slack_core::Background;

fn main() -> anyhow::Result<()> {
    logger::install();
    updates::startup();
    let demo = std::env::args().any(|arg| arg.starts_with("--demo"));
    let demo_login = std::env::args().any(|arg| arg == "--demo-login");
    // Opened twice: the first one comes to the front and this one ends.
    let only = match demo {
        true => None,
        false => match instance::acquire() {
            Some(instance) => Some(instance),
            None => return Ok(()),
        },
    };
    let background = Background::start()?;
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            cx.set_app_identity(updates::APP_ID, "MindfulTech Slack");
            gpui_base::init(cx);
            settings::Settings::install(cx);
            theme::install(cx.global::<settings::Settings>().light, cx);
            ui::init(cx);
            #[cfg(windows)]
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            // Here the window goes when the app stays in the tray: `Shell` says when it ends.
            #[cfg(target_os = "linux")]
            cx.set_quit_mode(gpui::QuitMode::Explicit);

            let (events, from_tray) = mpsc::unbounded();
            let tray = only.and_then(|only| {
                only.on_show(events.clone());
                match Tray::new(events) {
                    Ok(tray) => Some((tray, from_tray)),
                    Err(err) => {
                        // Without it, closing the window closes the app.
                        log::warn!("no tray icon: {err:#}");
                        None
                    }
                }
            });
            let shell = cx.new(|cx| match demo {
                true => ui::Shell::offline(background, cx),
                false => ui::Shell::new(background, tray, cx),
            });
            let opened = ui::open_window(&shell, demo, None, cx);
            let clicked = shell.clone();
            // This also keeps the shell while it has no window.
            notify::install(cx, move |response, activation, cx| {
                clicked.update(cx, |shell, cx| {
                    shell.on_notification(&response, activation, cx)
                });
            });
            cx.spawn(async move |cx| {
                let opened = opened.await;
                cx.update(|cx| match opened {
                    Ok(()) => {
                        if demo {
                            shell.update(cx, |shell, cx| match demo_login {
                                true => shell.show_demo_login(cx),
                                false => shell.show_demo(demo::store(), cx),
                            });
                        }
                        cx.activate(true);
                    }
                    Err(err) => {
                        log::error!("couldn't open the window: {err}");
                        cx.quit();
                    }
                });
            })
            .detach();
        });
    Ok(())
}
