# MindfulTech Slack, native for Windows and Ubuntu

A Rust client for the same server as the web app: one process, no browser inside, and no work
while nothing happens. It will replace `apps/desktop` after a while of being used every day. The
folder is called `windows` because it began there; everything but `platform/` is the same code.

**Does:** channels (creating, editing, archiving and deleting them, and inviting people) and direct
messages, threads, reactions, mentions, editing and deleting, pictures, files and voice messages with
their transcript, link previews, the cards of meetings, AI notes and the Vault, pins, a conversation's
files and links, search, messages that hide a password, notifications, the tray, calls, and its own
updates. **Is the web's, in a window of its own:** boards, the calendar, the Vault, AI Notes, AI News,
Music, Sales and AI Skills.

```
core/   protocol, connection, session, storage and state: no interface, all of the rules
app/    the window (GPUI). What each system gives is in app/src/platform (Windows) and
        app/src/platform/linux, with the same names
web/    only for Linux: the process of a window with a page of the web (WebKitGTK)
linux/  the package for Ubuntu
```

## Build

Rust (stable) and the Visual Studio Build Tools with the Windows SDK. From this folder:

```powershell
cargo run                  # against production
cargo test                 # core's rules, the sign-in maths, the connection
cargo build --release      # target\release\mindfultech-slack-windows.exe
```

On Ubuntu, Rust and these packages:

```bash
sudo apt install libwebkit2gtk-4.1-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libpulse-dev libssl-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig1-dev
```

```bash
cargo build --release --workspace && linux/package.sh releases   # releases/mindfultech-slack_<version>_amd64.deb
```

`.cargo/config.toml` limits it to 4 jobs. GPUI is pinned to a commit: `Cargo.toml` says why.

## Calls

They are the web's own calls (`apps/web/src/lib/call.ts`), in a WebView2 window that exists only
while a call does: `/call/native`, a page with nothing but the call. It opens no connection of its
own. The app lends it its WebSocket and its token (`core/src/net`, `app/src/calls.rs`, and
`apps/web/src/lib/nativeCall.ts` on the other side), so the server sees one device.

On Linux the window is a Chrome or Chromium that is already on the computer, with a profile of its
own and told what to do through a pipe (`app/src/platform/linux/chromium.rs`), because the WebKit of
the distributions has no WebRTC. Without one there are no calls, and the app says so. It runs as an
X11 app, also under Wayland: there, no window can put itself over the others.
`MINDFULTECH_SLACK_BROWSER=<path>` tries another one.

## The web's apps and videos

Boards, the calendar and the rest open in a WebView2 window that exists only while it is used
(`app/src/webapps.rs`). The page is the web app itself, without its list of conversations, signed in
with this app's session. The session is handed over in a message, only to the web app's own address,
and WebView2 runs in private mode: nothing of it is written to the disk. A video or a PDF of a message
opens in another window like that one. Pictures, Markdown and text files open in the app itself, and a
video shows its first frame in the conversation (`app/src/platform/frame.rs`, with Windows' codecs).

On Linux it is `web/`, a process that exists only while the window does, so that the app never loads
WebKit. It talks with the app through its standard input and output (`core/src/webview.rs`).

## Publish a version

**Windows:** push a tag `windows-v1.2.3`: `.github/workflows/windows-app.yml` tests, builds, and leaves the
installer and the updates in the release `windows-app`, where every installed copy looks for them.
It isn't signed, so Windows warns the first time it is installed.

**Ubuntu:** push a tag `linux-v1.2.3`: `.github/workflows/linux-app.yml` tests, builds, tries to
install the package on clean copies of Ubuntu 24.04 and 26.04, and leaves it in the release
`linux-app` with `latest.json`, where every installed copy looks. An update is a package of the
system: the app downloads and checks it, and "Restart now" asks for the password to install it.

## Try it without the real server

A stand-in with invented people, on this computer only:

```powershell
cargo run -p slack-core --example fake_server     # then type: msg hola, burst 20, drop, down 10
$env:MINDFULTECH_SLACK_LOCAL = "http://localhost:4310"; cargo run
```

With `$env:FAKE_FILES = "<a folder>"`, the stand-in shares its files in #general.

`cargo run -- --demo` opens a thousand invented messages with no server at all.

## How it looks

Like the web app: the sidebar's sections, order, icons and labels follow `Sidebar.tsx` and
`channels.ts` (`core/src/store/sidebar.rs`), the two themes follow `styles.css`
(`app/src/theme.rs`), and the icons are the web's (`app/assets/icons`, embedded by
`app/src/assets.rs`). A new icon is a file there and a line in that list.

## What it keeps, and where

`%LOCALAPPDATA%\MindfulTech Slack Native`: the session, the newest 50 messages of each
conversation and what was being written in it, all encrypted by Windows for your user (DPAPI).
On Linux it is `~/.local/share/mindfultech-slack`, encrypted with a key that your keyring keeps
(GNOME's, in Passwords and Keys); with no keyring nothing is kept, and you sign in each time.
Never the password, nor a message with one. Also your settings, the window's place, and the folder
of the calls' WebView2. `MINDFULTECH_SLACK_LOG=<file>` writes a log, which has no names, texts or tokens.

## Staying at zero

Measured, not hoped for: a visible window nobody touches must use no processor at all.

- Views draw only on their own event (`ChatEvent`), and the sidebar only if its rows changed.
- On Linux, closing the window really closes it, with what it had on the graphics card; the tray's
  "Open" or a notification makes another (`Shell::hide`, `Shell::show`).
- The caret doesn't blink and nothing is animated: each would redraw the window for ever.
- The connection is one read and one timer, the heartbeat every 3 minutes.
- The local copy is written once, 30 seconds after something changed, or on leaving the window.
