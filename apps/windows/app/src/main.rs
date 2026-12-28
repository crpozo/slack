//! MindfulTech Slack, native for Windows.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chat;
mod demo;
mod logger;
mod theme;
mod ui;

use gpui::{
    AppContext as _, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use gpui_base::Root;
use slack_core::Background;

fn main() -> anyhow::Result<()> {
    logger::install();
    let background = Background::start()?;
    let demo = std::env::args().any(|arg| arg == "--demo");
    gpui_platform::application().run(move |cx| {
        gpui_base::init(cx);
        theme::install(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::from("MindfulTech Slack")),
                ..Default::default()
            }),
            window_min_size: Some(size(px(720.), px(480.))),
            app_id: Some("ec.mindfultech.slack.native".into()),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            let shell = cx.new(|cx| {
                if demo {
                    let mut shell = ui::Shell::offline(background, window, cx);
                    shell.show_demo(demo::store(), window, cx);
                    shell
                } else {
                    ui::Shell::new(background, window, cx)
                }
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
