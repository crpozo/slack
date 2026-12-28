//! Files only this Windows user can read: DPAPI encrypts them with a key of theirs.

use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use zeroize::Zeroizing;

/// One change at a time: two writers would share the temporary file.
static CHANGING: Mutex<()> = Mutex::new(());

/// `None`: there is no file, or it can't be decrypted (another user's, half written
/// when the power went…).
pub(super) fn read(path: &Path) -> Option<Zeroizing<Vec<u8>>> {
    dpapi::unprotect(&std::fs::read(path).ok()?).ok()
}

/// Written whole next to `path` and renamed over it: a crash leaves the old one.
pub(super) fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    let sealed = dpapi::protect(content)?;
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

#[cfg(windows)]
mod dpapi {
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

/// Only so the crate builds elsewhere: with no DPAPI, nothing is kept.
#[cfg(not(windows))]
mod dpapi {
    use std::io;

    use zeroize::Zeroizing;

    pub fn protect(_: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn unprotect(_: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
