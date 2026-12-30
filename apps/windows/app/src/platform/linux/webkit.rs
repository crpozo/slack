//! This side of the process with a page of the web (`web/`): it is told and it answers with a
//! JSON on each line.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};

use anyhow::Context as _;
use futures::channel::mpsc::UnboundedSender;
use serde_json::Value;
use slack_core::webview::{self, FromPage, ToPage};

use super::webcall::{CallEvent, Page};

const PROGRAM: &str = "mindfultech-slack-web";

/// Dropping it ends the process: it has nothing more to read.
pub struct Window {
    commands: Sender<ToPage>,
}

impl Window {
    pub fn open(page: Page, events: UnboundedSender<CallEvent>) -> anyhow::Result<Self> {
        let mut process = Command::new(program()?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("the window's process didn't start")?;
        let mut to = process.stdin.take().context("it can't be told")?;
        let page = webview::Page {
            url: page.url,
            title: page.title,
            width: page.size.0,
            height: page.size.1,
            script: page.script,
            frames: page.frames,
        };
        writeln!(to, "{}", serde_json::to_string(&page)?)?;

        // The window's thread never waits for the process to read.
        let (commands, told) = channel::<ToPage>();
        std::thread::Builder::new()
            .name("web-in".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                for command in told {
                    let line = serde_json::to_string(&command).unwrap_or_default();
                    if writeln!(to, "{line}").is_err() {
                        break;
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("web-out".into())
            .stack_size(256 * 1024)
            .spawn(move || listen(process, &events))?;
        Ok(Self { commands })
    }

    pub fn post(&self, message: &Value) {
        self.send(ToPage::Post(message.clone()));
    }

    pub fn focus(&self) {
        self.send(ToPage::Focus);
    }

    pub fn hide(&self) {
        self.send(ToPage::Hide);
    }

    fn send(&self, command: ToPage) {
        // It fails when the process has ended, and `Gone` is on its way.
        let _ = self.commands.send(command);
    }
}

/// Until it ends.
fn listen(mut process: Child, events: &UnboundedSender<CallEvent>) {
    let out = process.stdout.take().map(BufReader::new);
    for line in out.into_iter().flat_map(|out| out.lines()) {
        let Ok(line) = line else { break };
        let event = match serde_json::from_str(&line) {
            Ok(FromPage::Page(message)) => CallEvent::Page(message),
            Ok(FromPage::CloseAsked) => CallEvent::CloseAsked,
            Ok(FromPage::Failed(text)) => CallEvent::Failed(text),
            Err(_) => continue,
        };
        let _ = events.unbounded_send(event);
    }
    match process.wait() {
        Ok(status) if !status.success() => {
            log::warn!("the process of a web window ended badly: {status}");
            let text = "Couldn't open the window. Is libwebkit2gtk-4.1-0 installed?";
            let _ = events.unbounded_send(CallEvent::Failed(text.into()));
        }
        _ => {}
    }
    let _ = events.unbounded_send(CallEvent::Gone);
}

/// Installed beside this one.
fn program() -> anyhow::Result<PathBuf> {
    let program = std::env::current_exe()?.with_file_name(PROGRAM);
    anyhow::ensure!(program.is_file(), "{PROGRAM} isn't beside the app");
    Ok(program)
}
