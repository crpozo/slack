//! Looks for a new version in this repository's releases: when the app opens and then at most
//! every few hours, when the person comes back to it, never on a timer. It is a package of the
//! system, so nothing changes until they say so and give their password.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::ensure;
use futures::channel::oneshot;
use futures::executor::block_on;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use slack_core::session::data_dir;
use slack_core::{Background, download};

/// Also the name of its `.desktop` file, which gives the window its icon and its name.
pub const APP_ID: &str = "ec.mindfultech.slack.native";
/// One release, whose files each build replaces (.github/workflows/linux-app.yml).
const FEED: &str = "https://github.com/crpozo/slack/releases/download/linux-app";
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Where the package puts it. A build run from its folder has nothing to update.
const INSTALLED: &str = "/usr/lib/mindfultech-slack/";

/// Once this process has ended: `$1` is it, `$2` the package. Whatever happens with the password
/// or the package, the app opens again.
const INSTALL: &str = r#"
while kill -0 "$1" 2>/dev/null; do sleep 0.1; done
pkexec /usr/bin/apt-get install --yes "$2"
rm -f "$2"
exec mindfultech-slack
"#;

pub fn startup() {}

/// `latest.json`, what the workflow leaves beside the package.
#[derive(Debug, Deserialize)]
struct Latest {
    version: String,
    file: String,
    sha256: String,
}

/// A new version, downloaded and checked, waiting for the person.
pub struct Ready {
    package: PathBuf,
    pub version: String,
}

impl Ready {
    /// Asks for the password when this process ends, installs it and opens the app. Then close
    /// the app. Without `restart` nothing is done: nobody wants to be asked while leaving.
    pub fn apply(&self, restart: bool) {
        use std::os::unix::process::CommandExt as _;

        if !restart {
            return;
        }
        let started = std::process::Command::new("/bin/sh")
            .args(["-c", INSTALL, "mindfultech-slack-update"])
            .arg(std::process::id().to_string())
            .arg(&self.package)
            // Not of the group of this process, which ends now.
            .process_group(0)
            .spawn();
        if let Err(err) = started {
            log::warn!("the update didn't start: {err}");
        }
    }
}

#[derive(Default)]
pub struct Updates {
    looked: Option<Instant>,
}

impl Updates {
    pub fn due(&self) -> bool {
        self.looked.is_none_or(|at| at.elapsed() > EVERY)
    }

    /// Resolves with a version ready to be installed, if there is one.
    pub fn look(&mut self, background: Background) -> oneshot::Receiver<Option<Ready>> {
        self.looked = Some(Instant::now());
        let (found, answer) = oneshot::channel();
        // Its own thread: checking the package would hold up the connection's.
        let started = std::thread::Builder::new()
            .name("updates".into())
            .spawn(move || {
                let _ = found.send(look(&background).unwrap_or_else(|err| {
                    log::info!("no update: {err:#}");
                    None
                }));
            });
        if let Err(err) = started {
            log::warn!("couldn't look for updates: {}", err.kind());
        }
        answer
    }
}

fn look(background: &Background) -> anyhow::Result<Option<Ready>> {
    if !std::env::current_exe()?.starts_with(INSTALLED) {
        return Ok(None);
    }
    let list = format!("{FEED}/latest.json");
    let json =
        block_on(background.run(async move { download::to_bytes(&list, 64 * 1024).await }))??;
    let latest: Latest = serde_json::from_slice(&json)?;
    if !is_newer(&latest.version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    ensure!(is_plain(&latest.file), "the package has an odd name");
    let package = data_dir()?.join(&latest.file);
    // It may be there from the last time the person said "later".
    if !is_whole(&package, &latest.sha256) {
        let (url, to) = (format!("{FEED}/{}", latest.file), package.clone());
        block_on(background.run(async move { download::to_file(&url, &to).await }))??;
        if !is_whole(&package, &latest.sha256) {
            let _ = std::fs::remove_file(&package);
            anyhow::bail!("the package arrived broken");
        }
    }
    Ok(Some(Ready {
        package,
        version: latest.version,
    }))
}

/// `mindfultech-slack_0.3.0_amd64.deb`: only the name of a file.
fn is_plain(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    name.ends_with(".deb") && !name.starts_with(['.', '-']) && name.chars().all(plain)
}

fn is_whole(file: &Path, sha256: &str) -> bool {
    let Ok(mut file) = std::fs::File::open(file) else {
        return false;
    };
    let (mut hash, mut chunk) = (Sha256::new(), vec![0; 64 * 1024]);
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => hash.update(&chunk[..read]),
            Err(_) => return false,
        }
    }
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    found.eq_ignore_ascii_case(sha256)
}

/// Versions of three numbers: 0.10.0 comes after 0.9.1.
fn is_newer(offered: &str, current: &str) -> bool {
    fn parts(version: &str) -> Option<[u32; 3]> {
        let parts: Result<Vec<u32>, _> = version.split('.').map(str::parse).collect();
        parts.ok()?.try_into().ok()
    }
    matches!((parts(offered), parts(current)), (Some(offered), Some(current)) if offered > current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_later_version_is_offered() {
        assert!(is_newer("0.10.0", "0.9.1"));
        assert!(is_newer("1.0.0", "0.9.9"));
        for not in ["0.3.0", "0.2.9", "0.4", "0.4.0-beta", "", "x"] {
            assert!(!is_newer(not, "0.3.0"), "{not}");
        }
    }

    #[test]
    fn a_package_is_only_the_name_of_a_file() {
        assert!(is_plain("mindfultech-slack_0.3.0_amd64.deb"));
        for not in [
            "../a.deb",
            "/tmp/a.deb",
            "-o.deb",
            "a b.deb",
            "a.sh",
            ".deb",
        ] {
            assert!(!is_plain(not), "{not}");
        }
    }

    #[test]
    fn a_broken_package_is_noticed() {
        let file = std::env::temp_dir().join(format!("package-{}.deb", std::process::id()));
        std::fs::write(&file, b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(is_whole(&file, abc));
        std::fs::write(&file, b"abd").unwrap();
        assert!(!is_whole(&file, abc));
        std::fs::remove_file(&file).unwrap();
        assert!(!is_whole(&file, abc));
    }
}
