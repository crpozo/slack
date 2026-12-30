//! MindfulTech Slack, native for Windows.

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
mod updates;
mod webapps;

use futures::channel::mpsc;
use gpui::{
    AppContext as _, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use gpui_base::Root;
use platform::tray::Tray;
use platform::{instance, placement};
use slack_core::Background;
use slack_core::session::data_dir;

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
            cx.on_window_closed(|cx, _| cx.quit()).detach();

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
            let place = match (demo, data_dir()) {
                (false, Ok(dir)) => placement::restore(&dir.join("window.json")),
                _ => None,
            };
            let usual = Bounds::centered(None, size(px(1180.), px(780.)), cx);
            // As it was left; the first time, maximized.
            let bounds = match place {
                Some(place) if place.maximized => WindowBounds::Maximized(place.logical()),
                None if !demo => WindowBounds::Maximized(usual),
                _ => WindowBounds::Windowed(usual),
            };
            let options = WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("MindfulTech Slack")),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(720.), px(480.))),
                app_id: Some(updates::APP_ID.into()),
                ..Default::default()
            };
            let opened = cx.open_window(options, move |window, cx| {
                if let (Some(place), Some(handle)) = (place, ui::handle_of(window))
                    && !place.maximized
                {
                    placement::apply(handle, place);
                }
                let shell = cx.new(|cx| {
                    if demo {
                        let mut shell = ui::Shell::offline(background, window, cx);
                        match demo_login {
                            true => shell.show_demo_login(window, cx),
                            false => shell.show_demo(demo::store(), window, cx),
                        }
                        shell
                    } else {
                        ui::Shell::new(background, tray, window, cx)
                    }
                });
                let (clicked, handle) = (shell.downgrade(), window.window_handle());
                cx.on_system_notification_response(move |response, cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        clicked.update(cx, |shell, cx| shell.on_notification(&response, window, cx))
                    });
                });
                cx.new(|cx| Root::new(shell, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = opened.await;
                cx.update(|cx| match opened {
                    Ok(_) => cx.activate(true),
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
