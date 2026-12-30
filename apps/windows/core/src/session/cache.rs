//! The last known state, so the app paints before the network answers.
//!
//! The rules of apps/web/src/lib/cache.ts (`Store::snapshot`
//! applies them): the newest 50 messages of each conversation, never a secret or an
//! unsent message; signing out deletes it.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{LOCAL_USER_ID, data_dir, disk};
use crate::model::{Channel, Message, UserProfile};
use crate::notify::Bell;

/// Bump when the shape changes: an older snapshot is ignored, not migrated.
pub const SNAPSHOT_VERSION: u32 = 1;
pub const MESSAGES_PER_CHANNEL: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub channels: Vec<Channel>,
    pub users: Vec<UserProfile>,
    pub pinned: Vec<String>,
    pub channel_order: Vec<String>,
    /// Oldest first.
    pub messages: HashMap<String, Vec<Message>>,
    /// What was being written, per conversation.
    #[serde(default)]
    pub drafts: HashMap<String, String>,
    #[serde(default)]
    pub bell: Bell,
}

/// `None`: there is none, it can't be read, or it's another version's.
pub fn load(user_id: &str) -> Option<Snapshot> {
    if user_id == LOCAL_USER_ID {
        return None;
    }
    load_from(&file_of(user_id).ok()?)
}

/// Written whole and swapped in, so a crash never leaves half a file. Encrypted.
pub fn save(user_id: &str, snapshot: &Snapshot) -> io::Result<()> {
    if user_id == LOCAL_USER_ID {
        return Ok(());
    }
    save_to(&file_of(user_id)?, snapshot)
}

pub fn clear(user_id: &str) {
    if user_id == LOCAL_USER_ID {
        return;
    }
    if let Ok(file) = file_of(user_id) {
        disk::remove(&file);
    }
}

fn file_of(user_id: &str) -> io::Result<PathBuf> {
    let safe: String = user_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    Ok(data_dir()?.join(format!("cache-{safe}.bin")))
}

fn load_from(file: &Path) -> Option<Snapshot> {
    let snapshot: Snapshot = serde_json::from_slice(&disk::read(file)?).ok()?;
    (snapshot.version == SNAPSHOT_VERSION).then_some(snapshot)
}

fn save_to(file: &Path, snapshot: &Snapshot) -> io::Result<()> {
    disk::write(file, &serde_json::to_vec(snapshot)?)
}

// Elsewhere there is nothing to encrypt it with, and nothing is written.
#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_snapshot_comes_back_as_it_was() {
        #[cfg(target_os = "linux")]
        disk::unlock_for_tests();
        let dir = std::env::temp_dir().join(format!("slack-core-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cache-u1.bin");
        assert_eq!(load_from(&file), None);

        let mut snapshot: Snapshot = serde_json::from_value(json!({
            "version": SNAPSHOT_VERSION,
            "channels": [{ "channelId": "ch_general", "name": "general", "type": "public" }],
            "users": [{
                "userId": "u1", "email": "persona@example.test", "displayName": "Persona Ñ",
            }],
            "pinned": ["ch_general"],
            "channel_order": [],
            "messages": { "ch_general": [{
                "messageId": "m1", "channelId": "ch_general", "sk": "1#m1", "userId": "u1",
                "text": "mañana 🎈", "createdAt": 1, "reactions": { "👍": ["u1"] },
            }] },
        }))
        .unwrap();
        save_to(&file, &snapshot).unwrap();
        // Over the one before, and with no temporary file left.
        save_to(&file, &snapshot).unwrap();
        assert_eq!(load_from(&file).as_ref(), Some(&snapshot));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        snapshot.version += 1;
        save_to(&file, &snapshot).unwrap();
        assert_eq!(load_from(&file), None);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
