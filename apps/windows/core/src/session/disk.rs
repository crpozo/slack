//! Files only this person can read. On Windows, DPAPI encrypts them with a key of theirs; on
//! Linux, a key of ours does, which is kept in their keyring (GNOME's, KDE's…).

use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use zeroize::Zeroizing;

/// One change at a time: two writers would share the temporary file.
static CHANGING: Mutex<()> = Mutex::new(());

/// `None`: there is no file, or it can't be decrypted (another user's, half written
/// when the power went…).
pub(super) fn read(path: &Path) -> Option<Zeroizing<Vec<u8>>> {
    sealed::unprotect(&std::fs::read(path).ok()?).ok()
}

/// Written whole next to `path` and renamed over it: a crash leaves the old one.
pub(super) fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    let sealed = sealed::protect(content)?;
    let temporary = path.with_extension("tmp");
    let _changing = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
    std::fs::write(&temporary, &*sealed)?;
    std::fs::rename(&temporary, path)
}

/// Also what a failed write may have left.
pub(super) fn remove(path: &Path) {
    let _changing = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
    for file in [path, &path.with_extension("tmp")] {
        match std::fs::remove_file(file) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                log::warn!("A file of the session could not be deleted: {err}");
            }
            _ => {}
        }
    }
}

/// Asks the person's keyring for the key, the first time. Until it answers nothing can be read
/// nor written: call it before anything else. It may wait for them to unlock it.
#[cfg(target_os = "linux")]
pub(super) async fn unlock() {
    sealed::unlock().await;
}

#[cfg(windows)]
mod sealed {
    use std::ptr::{null, null_mut};
    use std::{io, slice};

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use zeroize::{Zeroize, Zeroizing};

    pub fn protect(data: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        run(data, |input, output| {
            // SAFETY: `run` passes two valid blobs; every other pointer is optional.
            unsafe {
                CryptProtectData(
                    input,
                    null(),
                    null(),
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    output,
                )
            }
        })
    }

    pub fn unprotect(data: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        run(data, |input, output| {
            // SAFETY: as above.
            unsafe {
                CryptUnprotectData(
                    input,
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    output,
                )
            }
        })
    }

    /// Copies out, wipes and frees what Windows allocates for the result.
    fn run(
        data: &[u8],
        call: impl FnOnce(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> i32,
    ) -> io::Result<Zeroizing<Vec<u8>>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(io::Error::other)?,
            // Windows only reads it.
            pbData: data.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        if call(&input, &mut output) == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Ok(Zeroizing::default());
        }
        // SAFETY: on success the output is `cbData` bytes at `pbData`, ours until freed.
        let result = unsafe { slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
        let copy = Zeroizing::new(result.to_vec());
        result.zeroize();
        // SAFETY: allocated by the call above with `LocalAlloc`, and not used again.
        unsafe { LocalFree(output.pbData.cast()) };
        Ok(copy)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_windows_can_open_what_it_sealed() {
            let secret = "invented ñ 🎈".as_bytes();
            let mut sealed = protect(secret).unwrap();
            assert!(!sealed.windows(secret.len()).any(|part| part == secret));
            assert_eq!(unprotect(&sealed).unwrap().as_slice(), secret);

            let last = sealed.len() - 1;
            sealed[last] ^= 1;
            assert!(unprotect(&sealed).is_err());
        }
    }
}

#[cfg(target_os = "linux")]
mod sealed {
    use std::io;
    use std::sync::OnceLock;
    use std::time::Duration;

    use anyhow::Context as _;
    use chacha20poly1305::aead::{Aead as _, KeyInit as _};
    use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
    use zeroize::Zeroizing;

    const NONCE: usize = 24;
    const KEY: usize = 32;
    const LABEL: &str = "MindfulTech Slack";
    const ATTRIBUTES: [(&str, &str); 2] = [
        ("application", "ec.mindfultech.slack.native"),
        ("use", "local-files"),
    ];
    /// A locked keyring asks for its password: time to look for it and type it.
    const PATIENCE: Duration = Duration::from_secs(120);

    /// Absent: there is no keyring, or the person said no. Then nothing is kept on the disk,
    /// and they sign in each time.
    static CIPHER: OnceLock<XChaCha20Poly1305> = OnceLock::new();

    pub async fn unlock() {
        if CIPHER.get().is_some() {
            return;
        }
        let key = tokio::time::timeout(PATIENCE, key()).await;
        match key.context("it doesn't answer").and_then(|key| key) {
            Ok(key) => {
                let _ = CIPHER.set(cipher(&key));
            }
            Err(err) => log::warn!("nothing will be kept, there is no keyring: {err:#}"),
        }
    }

    /// The one in the keyring, or a new one the first time.
    async fn key() -> anyhow::Result<Zeroizing<[u8; KEY]>> {
        let keyring = oo7::Keyring::host().await?;
        keyring.unlock().await?;
        for item in keyring.search_items(&ATTRIBUTES).await? {
            item.unlock().await?;
            if let Ok(key) = item.secret().await?.as_bytes().try_into() {
                return Ok(Zeroizing::new(key));
            }
        }
        let key = Zeroizing::new(rand::random::<[u8; KEY]>());
        keyring
            .create_item(LABEL, &ATTRIBUTES, oo7::Secret::blob(*key), true)
            .await?;
        Ok(key)
    }

    fn cipher(key: &[u8; KEY]) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&Key::from(*key))
    }

    pub fn protect(data: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        seal(CIPHER.get().ok_or(io::ErrorKind::Unsupported)?, data)
    }

    pub fn unprotect(data: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        open(CIPHER.get().ok_or(io::ErrorKind::Unsupported)?, data)
    }

    /// A nonce of its own, in front of what it sealed.
    fn seal(cipher: &XChaCha20Poly1305, data: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let nonce = rand::random::<[u8; NONCE]>();
        let sealed = cipher
            .encrypt(&XNonce::from(nonce), data)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(Zeroizing::new([&nonce[..], &sealed].concat()))
    }

    fn open(cipher: &XChaCha20Poly1305, data: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let (nonce, sealed) = data
            .split_first_chunk::<NONCE>()
            .ok_or(io::ErrorKind::InvalidData)?;
        let open = cipher.decrypt(&XNonce::from(*nonce), sealed);
        Ok(Zeroizing::new(
            open.map_err(|_| io::ErrorKind::InvalidData)?,
        ))
    }

    /// A key that lasts as long as the tests.
    #[cfg(test)]
    pub fn unlock_for_tests() {
        let _ = CIPHER.set(cipher(&rand::random()));
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_its_key_opens_what_it_sealed() {
            let secret = "invented ñ 🎈".as_bytes();
            let ours = cipher(&[7; KEY]);
            let mut sealed = seal(&ours, secret).unwrap();
            assert!(!sealed.windows(secret.len()).any(|part| part == secret));
            assert_ne!(*sealed, *seal(&ours, secret).unwrap());
            assert_eq!(open(&ours, &sealed).unwrap().as_slice(), secret);
            assert!(open(&cipher(&[8; KEY]), &sealed).is_err());
            assert!(open(&ours, &sealed[..NONCE - 1]).is_err());

            let last = sealed.len() - 1;
            sealed[last] ^= 1;
            assert!(open(&ours, &sealed).is_err());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) use sealed::unlock_for_tests;

/// Only so the crate builds elsewhere: with nowhere safe for a key, nothing is kept.
#[cfg(not(any(windows, target_os = "linux")))]
mod sealed {
    use std::io;

    use zeroize::Zeroizing;

    pub fn protect(_: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn unprotect(_: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
