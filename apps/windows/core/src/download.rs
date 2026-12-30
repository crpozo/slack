//! The app's own updates, over the same connection as the rest: the system's TLS
//! and its certificates.

use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use reqwest::Client;

/// A stalled download gives up after this long without a byte.
const STALLED: Duration = Duration::from_secs(30);

fn client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(STALLED)
        // GitHub answers with a redirect to where the file is.
        .https_only(true)
        .build()?)
}

pub async fn to_bytes(url: &str, max: u64) -> Result<Vec<u8>> {
    let response = client()?.get(url).send().await?.error_for_status()?;
    let known = response.content_length().unwrap_or(0);
    ensure!(known <= max, "the answer is too large");
    let bytes = response.bytes().await?;
    ensure!(bytes.len() as u64 <= max, "the answer is too large");
    Ok(bytes.into())
}

pub async fn to_file(url: &str, file: &Path) -> Result<()> {
    let mut response = client()?.get(url).send().await?.error_for_status()?;
    let mut out = std::fs::File::create(file).context("couldn't create the file")?;
    while let Some(chunk) = response.chunk().await? {
        out.write_all(&chunk)?;
    }
    Ok(())
}
