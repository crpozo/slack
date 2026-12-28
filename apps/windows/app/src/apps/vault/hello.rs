//! The Vault with Windows Hello: this computer's own key, which the fingerprint, the face or
//! the computer's PIN lets it use, signs what the server asks.
//!
//! It is what a browser does for the web's page (`apps/web/src/lib/passkey.ts`), with the same
//! `webauthn.dll` and in the name of the same site: a key made there opens the Vault here, and
//! the other way around. The key never leaves the computer.

use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use futures::channel::oneshot;
use serde::{Deserialize, Serialize};
use slack_core::api::Api;
use slack_core::apps::vault::{
    Challenge, Device, DeviceKey, Refused, Signed, Unlocked, client_data,
};
use slack_core::config::LOCAL_SERVER_VAR;
use slack_core::session::data_dir;
use windows::Win32::Foundation::{
    E_FAIL, ERROR_CANCELLED, ERROR_TIMEOUT, HWND, NTE_DEVICE_NOT_FOUND, NTE_EXISTS, NTE_NOT_FOUND,
    NTE_USER_CANCELLED,
};
use windows::Win32::Networking::WindowsWebServices::{
    WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE, WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_4,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_3, WEBAUTHN_CLIENT_DATA,
    WEBAUTHN_CLIENT_DATA_CURRENT_VERSION, WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256,
    WEBAUTHN_COSE_ALGORITHM_RSASSA_PKCS1_V1_5_WITH_SHA256, WEBAUTHN_COSE_CREDENTIAL_PARAMETER,
    WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION, WEBAUTHN_COSE_CREDENTIAL_PARAMETERS,
    WEBAUTHN_CREDENTIAL_EX, WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION, WEBAUTHN_CREDENTIAL_LIST,
    WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY, WEBAUTHN_CTAP_TRANSPORT_INTERNAL,
    WEBAUTHN_HASH_ALGORITHM_SHA_256, WEBAUTHN_RP_ENTITY_INFORMATION,
    WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION, WEBAUTHN_USER_ENTITY_INFORMATION,
    WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
    WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED, WebAuthNAuthenticatorGetAssertion,
    WebAuthNAuthenticatorMakeCredential, WebAuthNFreeAssertion, WebAuthNFreeCredentialAttestation,
    WebAuthNIsUserVerifyingPlatformAuthenticatorAvailable,
};
use windows::core::{BOOL, HRESULT, HSTRING, PCWSTR};

use crate::ui::SITE;

/// The server gives two minutes.
const PATIENCE_MS: u32 = 60_000;
/// WebAuthn's limit for a person's id.
const MAX_USER_ID: usize = 64;

/// What this computer remembers of it: nothing secret.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    /// This computer has the key of one of these.
    enrolled: Vec<String>,
    /// The person said "Not now".
    declined: bool,
}

impl Hello {
    /// `None`: this computer can't tell its owner. Nor with a server of development, whose
    /// invented people mustn't leave a real key behind.
    pub fn look() -> Option<Self> {
        if std::env::var_os(LOCAL_SERVER_VAR).is_some() {
            return None;
        }
        // SAFETY: it only answers.
        let can = unsafe { WebAuthNIsUserVerifyingPlatformAuthenticatorAvailable() };
        can.is_ok_and(BOOL::as_bool).then(Self::kept)
    }

    fn path() -> Result<PathBuf> {
        Ok(data_dir()?.join("hello.json"))
    }

    fn kept() -> Self {
        let json = Self::path().ok().and_then(|path| fs::read(path).ok());
        json.and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default()
    }

    fn keep(&self) {
        let written = Self::path().and_then(|path| Ok(fs::write(path, serde_json::to_vec(self)?)?));
        if written.is_err() {
            log::warn!("Windows Hello will be offered again: it couldn't be written down");
        }
    }

    /// Whether this computer opens the Vault, of those the server knows.
    pub fn opens(&self, known: &[String]) -> bool {
        self.enrolled.iter().any(|id| known.contains(id))
    }

    /// Whether to propose it.
    pub fn offers(&self, known: &[String]) -> bool {
        !self.declined && !self.opens(known)
    }
}

/// It isn't offered again on this computer.
pub fn decline() {
    let hello = Hello {
        declined: true,
        ..Hello::kept()
    };
    hello.keep();
}

/// Opens the Vault with this computer's key. `None`: the person cancelled it, or let it pass.
pub async fn unlock(api: Api, owner: isize) -> Result<Option<Unlocked>, Refused> {
    let challenge = api.vault_challenge().await?;
    match aside(move || sign(owner, &challenge)).await {
        Ok(signed) => api.vault_unlock_signed(&signed).await.map(Some),
        Err(why) if cancelled(why) => Ok(None),
        Err(why) => Err(failed(why)),
    }
}

/// From now on this computer opens the Vault, which is open with the PIN.
pub async fn enroll(
    api: Api,
    open: Unlocked,
    owner: isize,
    user_id: String,
    email: String,
) -> Result<(), Refused> {
    let challenge = api.vault_challenge().await?;
    let known = challenge.credential_ids.clone();
    let enrolled = match aside(move || make(owner, &challenge, &user_id, &email)).await {
        Ok(device) => vec![api.vault_enroll(&device, &open).await?],
        // One of them is already this computer's: made in the browser, or in the app before.
        Err(why) if why == NTE_EXISTS => known,
        Err(why) => return Err(failed(why)),
    };
    let hello = Hello {
        enrolled,
        declined: false,
    };
    hello.keep();
    Ok(())
}

/// Windows waits for the person: on a thread of its own, that ends with the answer.
async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, HRESULT> + Send + 'static,
) -> Result<T, HRESULT> {
    let (done, answer) = oneshot::channel();
    let thread = std::thread::Builder::new().name("hello".into());
    let started = thread.spawn(move || {
        let _ = done.send(work());
    });
    match started {
        Ok(_) => answer.await.unwrap_or(Err(E_FAIL)),
        Err(_) => Err(E_FAIL),
    }
}

/// What a browser calls `NotAllowedError`: cancelled, too late, or no key of these here.
fn cancelled(why: HRESULT) -> bool {
    let quiet = [
        NTE_USER_CANCELLED,
        NTE_NOT_FOUND,
        NTE_DEVICE_NOT_FOUND,
        ERROR_CANCELLED.to_hresult(),
        ERROR_TIMEOUT.to_hresult(),
    ];
    quiet.contains(&why)
}

fn failed(why: HRESULT) -> Refused {
    log::warn!("Windows Hello: {why}");
    Refused::new("Windows Hello couldn't be used. Use your PIN.")
}

// --- Windows -----------------------------------------------------------------------------

/// The site's name, the "relying party" of the keys.
fn host() -> &'static str {
    SITE.trim_start_matches("https://")
}

/// It points into `said`, which has to outlive it.
fn asked(said: &mut [u8]) -> WEBAUTHN_CLIENT_DATA {
    WEBAUTHN_CLIENT_DATA {
        dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
        cbClientDataJSON: said.len() as u32,
        pbClientDataJSON: said.as_mut_ptr(),
        pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
    }
}

/// The keys the server knows, as Windows takes them.
struct Keys {
    list: WEBAUTHN_CREDENTIAL_LIST,
    // What `list` points to. Moving these three doesn't move what is in them.
    _places: Vec<*mut WEBAUTHN_CREDENTIAL_EX>,
    _keys: Vec<WEBAUTHN_CREDENTIAL_EX>,
    _ids: Vec<Vec<u8>>,
}

impl Keys {
    fn of(challenge: &Challenge) -> Self {
        let mut ids = challenge.devices();
        let mut keys: Vec<WEBAUTHN_CREDENTIAL_EX> = ids
            .iter_mut()
            .map(|id| WEBAUTHN_CREDENTIAL_EX {
                dwVersion: WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION,
                cbId: id.len() as u32,
                pbId: id.as_mut_ptr(),
                pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
                dwTransports: WEBAUTHN_CTAP_TRANSPORT_INTERNAL,
            })
            .collect();
        let mut places: Vec<_> = keys.iter_mut().map(std::ptr::from_mut).collect();
        Self {
            list: WEBAUTHN_CREDENTIAL_LIST {
                cCredentials: places.len() as u32,
                ppCredentials: places.as_mut_ptr(),
            },
            _places: places,
            _keys: keys,
            _ids: ids,
        }
    }
}

/// SAFETY: `at` has `length` bytes, or none.
unsafe fn bytes(at: *const u8, length: u32) -> Vec<u8> {
    match at.is_null() {
        true => Vec::new(),
        false => unsafe { std::slice::from_raw_parts(at, length as usize) }.to_vec(),
    }
}

fn sign(owner: isize, challenge: &Challenge) -> Result<Signed, HRESULT> {
    let mut keys = Keys::of(challenge);
    if keys.list.cCredentials == 0 {
        // With none, Windows would offer whatever it has.
        return Err(NTE_NOT_FOUND);
    }
    let mut said = client_data("webauthn.get", &challenge.challenge, SITE);
    let client = asked(&mut said);
    let options = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
        dwVersion: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_4,
        dwTimeoutMilliseconds: PATIENCE_MS,
        dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM,
        dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
        pAllowCredentialList: &mut keys.list,
        ..Default::default()
    };
    let site = HSTRING::from(host());
    // SAFETY: all that the structures point to lives until the end of this function, and
    // the answer is copied before it is given back.
    let (id, authenticator_data, signature) = unsafe {
        let window = HWND(owner as _);
        let answer =
            WebAuthNAuthenticatorGetAssertion(window, &site, &client, Some(&raw const options))
                .map_err(|err| err.code())?;
        let told = &*answer;
        let copied = (
            bytes(told.Credential.pbId, told.Credential.cbId),
            bytes(told.pbAuthenticatorData, told.cbAuthenticatorData),
            bytes(told.pbSignature, told.cbSignature),
        );
        WebAuthNFreeAssertion(answer);
        copied
    };
    Ok(Signed {
        id,
        client_data: said,
        authenticator_data,
        signature,
    })
}

fn make(
    owner: isize,
    challenge: &Challenge,
    user_id: &str,
    email: &str,
) -> Result<Device, HRESULT> {
    let mut keys = Keys::of(challenge);
    let mut said = client_data("webauthn.create", &challenge.challenge, SITE);
    let client = asked(&mut said);

    let (id, name) = (HSTRING::from(host()), HSTRING::from("MindfulTech Vault"));
    let site = WEBAUTHN_RP_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
        pwszId: PCWSTR(id.as_ptr()),
        pwszName: PCWSTR(name.as_ptr()),
        pwszIcon: PCWSTR::null(),
    };
    let mut user_id = user_id.as_bytes().to_vec();
    user_id.truncate(MAX_USER_ID);
    let email = HSTRING::from(email);
    let person = WEBAUTHN_USER_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
        cbId: user_id.len() as u32,
        pbId: user_id.as_mut_ptr(),
        pwszName: PCWSTR(email.as_ptr()),
        pwszIcon: PCWSTR::null(),
        pwszDisplayName: PCWSTR(email.as_ptr()),
    };
    let mut kinds = [
        WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256,
        WEBAUTHN_COSE_ALGORITHM_RSASSA_PKCS1_V1_5_WITH_SHA256,
    ]
    .map(|kind| WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
        dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
        pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
        lAlg: kind,
    });
    let algorithms = WEBAUTHN_COSE_CREDENTIAL_PARAMETERS {
        cCredentialParameters: kinds.len() as u32,
        pCredentialParameters: kinds.as_mut_ptr(),
    };
    let options = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS {
        dwVersion: WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_3,
        dwTimeoutMilliseconds: PATIENCE_MS,
        dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM,
        dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
        dwAttestationConveyancePreference: WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE,
        pExcludeCredentialList: match keys.list.cCredentials {
            0 => std::ptr::null_mut(),
            _ => &mut keys.list,
        },
        ..Default::default()
    };
    // SAFETY: as in `sign`.
    let (id, authenticator_data) = unsafe {
        let answer = WebAuthNAuthenticatorMakeCredential(
            HWND(owner as _),
            &site,
            &person,
            &algorithms,
            &client,
            Some(&raw const options),
        )
        .map_err(|err| err.code())?;
        let told = &*answer;
        let copied = (
            bytes(told.pbCredentialId, told.cbCredentialId),
            bytes(told.pbAuthenticatorData, told.cbAuthenticatorData),
        );
        WebAuthNFreeCredentialAttestation(Some(answer.cast_const()));
        copied
    };
    Ok(Device {
        id,
        key: DeviceKey::read(&authenticator_data).ok_or(E_FAIL)?,
        client_data: said,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_offered_until_this_computer_has_a_key_or_the_person_says_no() {
        let known = ["a".to_owned(), "b".to_owned()];
        let fresh = Hello::default();
        assert!(fresh.offers(&known) && !fresh.opens(&known));
        let mine = Hello {
            enrolled: vec!["b".into()],
            declined: false,
        };
        assert!(mine.opens(&known) && !mine.offers(&known));
        // Forgotten by the server: a PIN that was reset.
        assert!(mine.offers(&[]) && !mine.opens(&[]));
        let declined = Hello {
            declined: true,
            ..Hello::default()
        };
        assert!(!declined.offers(&known));
    }

    #[test]
    fn the_keys_are_the_sites() {
        assert_eq!(host(), "slack.mindfultech.ec");
        assert!(cancelled(NTE_USER_CANCELLED) && !cancelled(E_FAIL));
    }
}
