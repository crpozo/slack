//! Updates itself with Velopack from this repository's releases. Looks when the app opens
//! and then at most every few hours, when the person comes back to it: never on a timer.
//! What it downloads is put in place when the app closes, or at once if asked.

use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use slack_core::{Background, download};
use velopack::bundle::Manifest;
use velopack::sources::UpdateSource;
use velopack::{Error, UpdateCheck, UpdateManager, VelopackApp, VelopackAsset, VelopackAssetFeed};

/// Also what Windows groups the window and its notifications under.
pub const APP_ID: &str = "ec.mindfultech.slack.native";
/// One release, whose files each build replaces (.github/workflows/windows-app.yml).
const FEED: &str = "https://github.com/crpozo/slack/releases/download/windows-app";
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// First thing in `main`: the installer runs the app to say it was installed or removed,
/// and then this doesn't return.
pub fn startup() {
    VelopackApp::build().set_app_user_model_id(APP_ID).run();
}

/// Velopack's own downloads bring their list of certificates, which refuses a computer
/// whose antivirus looks into HTTPS. These go the way the rest of the app does.
struct Releases(Background);

impl Releases {
    fn wait<T: Send + 'static>(
        &self,
        work: impl Future<Output = anyhow::Result<T>> + Send + 'static,
    ) -> Result<T, Error> {
        futures::executor::block_on(self.0.run(work))
            .map_err(|_| Error::Other("the download was abandoned".into()))?
            .map_err(|err| Error::Other(format!("{err:#}")))
    }
}

impl UpdateSource for Releases {
    fn get_release_feed(
        &self,
        channel: &str,
        _: &Manifest,
        _: &str,
    ) -> Result<VelopackAssetFeed, Error> {
        let url = format!("{FEED}/releases.{channel}.json");
        let json = self.wait(async move { download::to_bytes(&url, 1024 * 1024).await })?;
        Ok(serde_json::from_slice(&json)?)
    }

    fn download_release_entry(
        &self,
        asset: &VelopackAsset,
        file: &Path,
        _: Option<Sender<i16>>,
    ) -> Result<(), Error> {
        let url = format!("{FEED}/{}", asset.FileName);
        let file = file.to_owned();
        self.wait(async move { download::to_file(&url, &file).await })
    }
}

/// A new version, downloaded and checked, waiting for the app to close.
pub struct Ready {
    manager: UpdateManager,
    asset: VelopackAsset,
    pub version: String,
}

impl Ready {
    /// Starts the updater, which waits for this process to end. Then close the app.
    pub fn apply(&self, restart: bool) {
        let none: [&str; 0] = [];
        let started = self
            .manager
            .wait_exit_then_apply_updates(&self.asset, true, restart, none);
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

    /// Resolves with a version ready to put in place, if there is one. An app that wasn't
    /// installed (a build run from its folder) has nothing to update.
    pub fn look(&mut self, background: Background) -> oneshot::Receiver<Option<Ready>> {
        self.looked = Some(Instant::now());
        let (found, answer) = oneshot::channel();
        // Its own thread: Velopack waits for its downloads.
        let started = std::thread::Builder::new()
            .name("updates".into())
            .spawn(move || {
                let _ = found.send(look(background).unwrap_or_else(|err| {
                    log::info!("no update: {err}");
                    None
                }));
            });
        if let Err(err) = started {
            log::warn!("couldn't look for updates: {}", err.kind());
        }
        answer
    }
}

fn look(background: Background) -> Result<Option<Ready>, Error> {
    let manager = UpdateManager::new(Releases(background), None, None)?;
    let UpdateCheck::UpdateAvailable(update) = manager.check_for_updates()? else {
        return Ok(None);
    };
    manager.download_updates(&update, None)?;
    let asset = update.TargetFullRelease.clone();
    Ok(Some(Ready {
        version: asset.Version.clone(),
        manager,
        asset,
    }))
}
