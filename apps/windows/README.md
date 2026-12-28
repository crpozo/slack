# MindfulTech Slack, native for Windows

A Rust client for the same server as the web app: one process, no browser inside, and no work
while nothing happens. It will replace `apps/desktop` after a while of being used every day.

**Does:** channels (creating, editing, archiving and deleting them, and inviting people) and direct
messages, threads, reactions, mentions, editing and deleting, pictures, files and voice messages with
their transcript, link previews, the cards of meetings, AI notes and the Vault, pins, a conversation's
files and links, search, messages that hide a password, notifications, the tray, calls, and its own
updates. **Is the web's, in a window of its own:** boards, the calendar, the Vault, AI Notes, AI News,
Music, Sales and AI Skills.

```
core/   protocol, connection, session, storage and state: no interface, all of the rules
app/    the window (GPUI)
```

## Build

Rust (stable) and the Visual Studio Build Tools with the Windows SDK. From this folder:

```powershell
cargo run                  # against production
cargo test                 # core's rules, the sign-in maths, the connection
cargo build --release      # target\release\mindfultech-slack-windows.exe
```

`.cargo/config.toml` limits it to 4 jobs. GPUI is pinned to a commit: `Cargo.toml` says why.

## Calls

They are the web's own calls (`apps/web/src/lib/call.ts`), in a WebView2 window that exists only
while a call does: `/call/native`, a page with nothing but the call. It opens no connection of its
own. The app lends it its WebSocket and its token (`core/src/net`, `app/src/calls.rs`, and
`apps/web/src/lib/nativeCall.ts` on the other side), so the server sees one device.

## The web's apps and videos

Boards, the calendar and the rest open in a WebView2 window that exists only while it is used
(`app/src/webapps.rs`). The page is the web app itself, without its list of conversations, signed in
with this app's session. The session is handed over in a message, only to the web app's own address,
and WebView2 runs in private mode: nothing of it is written to the disk. The video of a message
and a PDF go in windows like that one, but inside the app's: a child window over a hole left in what
the app draws (`app/src/ui/spot.rs`), which follows it, is cut where the list ends, and steps aside
for whatever opens over the conversation. Pictures, Markdown and text files open in the app itself, and a
video shows its first frame in the conversation (`app/src/platform/frame.rs`, with Windows' codecs).

## The settings

`app/src/ui/preferences.rs`. The microphone, the camera and the use of the graphics card are the calls'
page's own preferences, in its `localStorage`: the camera's window is a page of the same site, with the
same folder, that writes them and shows the camera while it is on screen.

## Publish a version

Push a tag `windows-v1.2.3`: `.github/workflows/windows-app.yml` tests, builds, and leaves the
installer and the updates in the release `windows-app`, where every installed copy looks for them.
It isn't signed, so Windows warns the first time it is installed.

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
Never the password, nor a message with one. Also your settings, the window's place, and the folder
of the calls' WebView2. `MINDFULTECH_SLACK_LOG=<file>` writes a log, which has no names, texts or tokens.

## Staying at zero

Measured, not hoped for: a visible window nobody touches must use no processor at all.

- Views draw only on their own event (`ChatEvent`), and the sidebar only if its rows changed.
- The caret doesn't blink and nothing is animated: each would redraw the window for ever.
- The connection is one read and one timer, the heartbeat every 3 minutes.
- The local copy is written once, 30 seconds after something changed, or on leaving the window.
