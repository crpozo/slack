//! Everything of MindfulTech Slack for Windows and Linux that is not the interface:
//! the protocol, the connection, the session and what's kept on the device.
//!
//! One background thread does all the work ([`Background`]); the interface
//! only awaits its results, so nothing here ever polls.

pub mod api;
pub mod apps;
mod background;
pub mod config;
pub mod credentials;
pub mod dates;
pub mod download;
pub mod files;
pub mod links;
pub mod mentions;
pub mod model;
pub mod net;
pub mod notify;
pub mod paste;
pub mod presign;
pub mod session;
pub mod store;
pub mod webview;
pub mod writing;

pub use background::Background;
