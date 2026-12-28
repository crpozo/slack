# MindfulTech Slack, native for Windows

A Rust client for the same server as the web app: no WebView, one process, and no work while
nothing happens. It will replace `apps/desktop` once it does everything that one is used for.

**Does today:** sign in, channels and direct messages, reading (with older pages), writing, live
updates, reconnection, and a copy of the last conversations to open at once. **Leaves to the
browser** (a link opens it): threads, files, cards, boards, the calendar and the rest of the apps.
**Not yet:** notifications, the tray, updates, search, and calls.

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

## Try it without the real server

A stand-in with invented people, on this computer only:

```powershell
cargo run -p slack-core --example fake_server     # then type: msg hola, burst 20, drop, down 10
$env:MINDFULTECH_SLACK_LOCAL = "http://localhost:4310"; cargo run
```

`cargo run -- --demo` opens a thousand invented messages with no server at all.

## What it keeps, and where

`%LOCALAPPDATA%\MindfulTech Slack Native`: the session and the newest 50 messages of each
conversation, both encrypted by Windows for your user (DPAPI). Never the password, a secret or an
unsent message. `MINDFULTECH_SLACK_LOG=<file>` writes a log, which has no names, texts or tokens.

## Staying at zero

Measured, not hoped for: a visible window nobody touches must use no processor at all.

- Views draw only on their own event (`ChatEvent`), and the sidebar only if its rows changed.
- The caret doesn't blink and nothing is animated: each would redraw the window for ever.
- The connection is one read and one timer, the heartbeat every 3 minutes.
- The local copy is written once, 30 seconds after something changed, or on leaving the window.
