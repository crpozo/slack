//! The Vault: the team's passwords and keys (packages/shared/src/vault.ts). The server keeps
//! them encrypted and hands over one at a time, to whom it is shared with and while their
//! Vault is open: a PIN opens it for fifteen minutes.
//!
//! What is secret here (passwords, PINs, the open Vault's token) is wiped from memory when it
//! is dropped, and nothing that has it can be printed.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Method, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::api::{Api, ApiError, normalize_for_search};
use crate::model::{Role, readable};

pub const MAX_NAME: usize = 100;
pub const MAX_USERNAME: usize = 200;
pub const MAX_WEBSITE: usize = 500;
pub const MAX_PASSWORD: usize = 1024;
pub const PIN_LENGTH: usize = 4;
/// How long a revealed password stays on screen, and a copied one on the clipboard.
pub const SHOWN_SECONDS: u64 = 30;

const SESSION_HEADER: &str = "x-vault-session";

/// A secret as it is listed: never its password.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Secret {
    pub secret_id: String,
    /// The channel, or project, it is filed under.
    pub channel_id: String,
    pub name: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    pub created_by: String,
    #[serde(default)]
    pub created_by_name: Option<String>,
    /// Who else may open it, change it and delete it; the admins always may.
    #[serde(default)]
    pub allowed_user_ids: Vec<String>,
    #[serde(default)]
    pub created_at: i64,
}

impl Secret {
    /// Whether someone may open it, and so change it, share it and delete it.
    pub fn is_for(&self, user_id: &str, role: Role) -> bool {
        match role {
            Role::Guest => false,
            Role::Admin => true,
            Role::Member => {
                self.created_by == user_id || self.allowed_user_ids.iter().any(|id| id == user_id)
            }
        }
    }
}

/// What the form of a secret has in it.
pub struct Draft {
    pub channel_id: String,
    pub name: String,
    pub username: String,
    pub website: String,
    /// Empty when changing one: it keeps its own.
    pub password: Zeroizing<String>,
    pub allowed: Vec<String>,
    /// Also a card in the channel. Only of a new one.
    pub card: bool,
}

impl Draft {
    fn body(&self) -> Value {
        let mut body = json!({
            "channelId": self.channel_id,
            "name": self.name.trim(),
            "username": self.username.trim(),
            "website": self.website.trim(),
            "allowedUserIds": self.allowed,
        });
        if !self.password.is_empty() {
            body["password"] = self.password.as_str().into();
        }
        if self.card {
            body["share"] = true.into();
        }
        body
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Saved {
    pub secret: Secret,
    /// The card is in the channel.
    #[serde(default)]
    pub shared: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PinStatus {
    pub has_pin: bool,
    /// The devices that open it with a fingerprint.
    pub passkeys: Vec<String>,
    /// After too many wrong PINs.
    pub locked_until: Option<i64>,
}

/// The Vault, open until `expires_at`.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unlocked {
    #[serde(deserialize_with = "hidden")]
    token: Zeroizing<String>,
    pub expires_at: i64,
}

fn hidden<'de, D: Deserializer<'de>>(from: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(from).map(Zeroizing::new)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    WrongPin,
    /// Too many wrong ones.
    PinLocked,
    NoPin,
    /// The fifteen minutes are over, or it was opened somewhere else.
    VaultLocked,
}

/// Why the Vault said no.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// HTTP's; 0 when the server couldn't be reached.
    pub status: u16,
    pub message: String,
    pub why: Option<Why>,
    pub locked_until: Option<i64>,
}

impl Refused {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            status: 0,
            message: message.into(),
            why: None,
            locked_until: None,
        }
    }

    /// For whoever asked for a password or wrote a PIN. `clock`: how an hour is written.
    pub fn says(&self, clock: impl Fn(i64) -> String) -> String {
        match (self.why, self.locked_until) {
            (Some(Why::PinLocked), Some(until)) => format!(
                "Too many wrong PINs. The Vault is locked until {}.",
                clock(until)
            ),
            _ if self.status == 404 => {
                "This secret was deleted, or it's not shared with you.".to_owned()
            }
            _ => self.message.clone(),
        }
    }
}

impl From<ApiError> for Refused {
    fn from(err: ApiError) -> Self {
        Self {
            status: err.status,
            ..Self::new(err.message)
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

fn answer<T: DeserializeOwned>(status: u16, said: &[u8]) -> Result<T, Refused> {
    if (200..300).contains(&status) {
        return serde_json::from_slice(said).map_err(|_| Refused {
            status,
            ..Refused::new("The server's answer couldn't be read.")
        });
    }
    #[derive(Default, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct Said {
        message: Option<String>,
        code: Option<String>,
        locked_until: Option<i64>,
    }
    let said: Said = serde_json::from_slice(said).unwrap_or_default();
    let why = match said.code.as_deref() {
        Some("PIN_WRONG") => Some(Why::WrongPin),
        Some("PIN_LOCKED") => Some(Why::PinLocked),
        Some("PIN_NOT_SET") => Some(Why::NoPin),
        Some("VAULT_LOCKED") => Some(Why::VaultLocked),
        _ => None,
    };
    // The API's own 401, before the Vault is even asked, is about the sign-in.
    let own = said.message.filter(|text| text != "Unauthorized");
    let message = own.unwrap_or_else(|| match status {
        401 => "Your session expired. Please sign in again.".to_owned(),
        _ => format!("Request failed ({status})"),
    });
    Err(Refused {
        status,
        message,
        why,
        locked_until: said.locked_until,
    })
}

impl Api {
    async fn vault<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &[&str],
        open: Option<&Unlocked>,
        body: Option<Value>,
    ) -> Result<T, Refused> {
        let header = open.map(|open| (SESSION_HEADER, open.token.as_str()));
        let (status, said) = self.reply(method, path, header, body).await?;
        answer(status, &said)
    }

    pub async fn vault_pin_status(&self) -> Result<PinStatus, Refused> {
        self.vault(Method::GET, &["vault", "pin"], None, None).await
    }

    /// The first PIN of this person; it opens the Vault too.
    pub async fn vault_set_pin(&self, pin: Zeroizing<String>) -> Result<Unlocked, Refused> {
        let body = json!({ "pin": pin.as_str() });
        self.vault(Method::POST, &["vault", "pin"], None, Some(body))
            .await
    }

    pub async fn vault_unlock(&self, pin: Zeroizing<String>) -> Result<Unlocked, Refused> {
        let body = json!({ "pin": pin.as_str() });
        self.vault(Method::POST, &["vault", "pin", "verify"], None, Some(body))
            .await
    }

    /// Of the admins: that person chooses another PIN the next time.
    pub async fn vault_reset_pin(&self, user_id: &str) -> Result<(), Refused> {
        let path = ["vault", "pin", user_id];
        self.vault::<Value>(Method::DELETE, &path, None, None)
            .await
            .map(drop)
    }

    /// What this person may see, the newest first.
    pub async fn vault_secrets(&self, open: &Unlocked) -> Result<Vec<Secret>, Refused> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            secrets: Vec<Secret>,
        }
        let answer: Answer = self
            .vault(Method::GET, &["vault"], Some(open), None)
            .await?;
        let mut secrets = answer.secrets;
        newest_first(&mut secrets);
        Ok(secrets)
    }

    pub async fn vault_create(&self, draft: &Draft) -> Result<Saved, Refused> {
        self.vault(Method::POST, &["vault"], None, Some(draft.body()))
            .await
    }

    pub async fn vault_change(
        &self,
        secret_id: &str,
        draft: &Draft,
        open: &Unlocked,
    ) -> Result<Secret, Refused> {
        let path = ["vault", "secrets", secret_id];
        let saved: Saved = self
            .vault(Method::PUT, &path, Some(open), Some(draft.body()))
            .await?;
        Ok(saved.secret)
    }

    pub async fn vault_delete(&self, secret_id: &str, open: &Unlocked) -> Result<(), Refused> {
        let path = ["vault", "secrets", secret_id];
        self.vault::<Value>(Method::DELETE, &path, Some(open), None)
            .await
            .map(drop)
    }

    /// The password. The server writes down who asked for it.
    pub async fn vault_reveal(
        &self,
        secret_id: &str,
        open: &Unlocked,
    ) -> Result<Zeroizing<String>, Refused> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "hidden")]
            password: Zeroizing<String>,
        }
        let path = ["vault", "reveal", secret_id];
        let answer: Answer = self.vault(Method::POST, &path, Some(open), None).await?;
        Ok(answer.password)
    }

    /// Gives it to everyone in a conversation, with a card there that opens it.
    pub async fn vault_share(
        &self,
        secret_id: &str,
        channel_id: &str,
        open: &Unlocked,
    ) -> Result<Secret, Refused> {
        let path = ["vault", "secrets", secret_id, "share"];
        let body = json!({ "channelId": channel_id });
        let saved: Saved = self
            .vault(Method::POST, &path, Some(open), Some(body))
            .await?;
        Ok(saved.secret)
    }

    // --- With the fingerprint ---

    pub async fn vault_challenge(&self) -> Result<Challenge, Refused> {
        let path = ["vault", "passkey", "challenge"];
        self.vault(Method::POST, &path, None, None).await
    }

    /// This device opens the Vault from now on. Answers with the name it goes by.
    pub async fn vault_enroll(&self, device: &Device, open: &Unlocked) -> Result<String, Refused> {
        let id = URL_SAFE_NO_PAD.encode(&device.id);
        let body = json!({
            "id": id,
            "publicKey": URL_SAFE_NO_PAD.encode(&device.key.spki),
            "alg": device.key.alg,
            "clientDataJSON": URL_SAFE_NO_PAD.encode(&device.client_data),
            "name": "Windows",
        });
        let path = ["vault", "passkey"];
        self.vault::<Value>(Method::POST, &path, Some(open), Some(body))
            .await?;
        Ok(id)
    }

    pub async fn vault_unlock_signed(&self, signed: &Signed) -> Result<Unlocked, Refused> {
        let body = json!({
            "id": URL_SAFE_NO_PAD.encode(&signed.id),
            "clientDataJSON": URL_SAFE_NO_PAD.encode(&signed.client_data),
            "authenticatorData": URL_SAFE_NO_PAD.encode(&signed.authenticator_data),
            "signature": URL_SAFE_NO_PAD.encode(&signed.signature),
        });
        let path = ["vault", "passkey", "verify"];
        self.vault(Method::POST, &path, None, Some(body)).await
    }
}

// --- The list ----------------------------------------------------------------------------

pub fn newest_first(secrets: &mut [Secret]) {
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.created_at));
}

/// The places of the ones with every word of `query`, of one channel if it is given.
/// `label`: how a channel is called.
pub fn find(
    secrets: &[Secret],
    query: &str,
    channel_id: &str,
    label: impl Fn(&str) -> String,
) -> Vec<usize> {
    let query = normalize_for_search(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    let matches = |secret: &Secret| {
        if !channel_id.is_empty() && secret.channel_id != channel_id {
            return false;
        }
        let optional = |text: &Option<String>| text.clone().unwrap_or_default();
        let all = [
            secret.name.clone(),
            optional(&secret.username),
            optional(&secret.website),
            label(&secret.channel_id),
            optional(&secret.created_by_name),
        ];
        let all = normalize_for_search(&all.join(" "));
        words.iter().all(|word| all.contains(word))
    };
    let found = secrets.iter().enumerate().filter(|(_, it)| matches(it));
    found.map(|(ix, _)| ix).collect()
}

// --- What is written ---------------------------------------------------------------------

/// A website that can be opened: `https://` if it says none, and nothing but the web's.
pub fn normalize_website(typed: &str) -> Option<String> {
    let text = typed.trim();
    if text.is_empty() || text.contains(char::is_whitespace) {
        return None;
    }
    let has_scheme = text.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    let url = match has_scheme {
        true => Url::parse(text),
        false => Url::parse(&format!("https://{text}")),
    };
    let url = url.ok()?;
    let host = url.host_str()?;
    let opens = matches!(url.scheme(), "https" | "http");
    (opens && (host.contains('.') || host == "localhost")).then(|| url.to_string())
}

/// Why a PIN can't be chosen: anyone would try it first.
pub fn pin_problem(pin: &str) -> Option<&'static str> {
    let digits: Vec<i32> = pin
        .chars()
        .filter_map(|c| c.to_digit(10))
        .map(|digit| digit as i32)
        .collect();
    if pin.chars().count() != PIN_LENGTH || digits.len() != PIN_LENGTH {
        return Some("Use exactly 4 digits");
    }
    let step = digits[1] - digits[0];
    let steady = digits.windows(2).all(|two| two[1] - two[0] == step);
    (steady && step.abs() <= 1).then_some("Too easy to guess: avoid repeated or consecutive digits")
}

/// 24 random characters with one of each kind at least, and none that looks like another
/// (`l`, `I`, `O`, `0`, `1`): it can be read aloud.
pub fn generate_password() -> Zeroizing<String> {
    const SETS: [&str; 4] = [
        "abcdefghijkmnopqrstuvwxyz",
        "ABCDEFGHJKLMNPQRSTUVWXYZ",
        "23456789",
        "!@#$%^&*-_=+?",
    ];
    const LENGTH: usize = 24;
    // `rand`'s own generator is a cryptographic one, seeded by the system.
    let one_of = |set: &[u8]| set[rand::random_range(0..set.len())];
    let all = Zeroizing::new(SETS.concat().into_bytes());
    let mut password = Zeroizing::new(Vec::<u8>::with_capacity(LENGTH));
    password.extend(SETS.iter().map(|set| one_of(set.as_bytes())));
    while password.len() < LENGTH {
        password.push(one_of(&all));
    }
    // So that the first four aren't always one of each.
    for last in (1..LENGTH).rev() {
        password.swap(last, rand::random_range(0..=last));
    }
    Zeroizing::new(password.iter().copied().map(char::from).collect())
}

// --- The fingerprint ---------------------------------------------------------------------

/// What a device has to sign, and which ones may.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    pub challenge: String,
    #[serde(default)]
    pub credential_ids: Vec<String>,
}

impl Challenge {
    /// The devices' names as they know them.
    pub fn devices(&self) -> Vec<Vec<u8>> {
        let ids = self.credential_ids.iter();
        ids.filter_map(|id| URL_SAFE_NO_PAD.decode(id).ok())
            .collect()
    }
}

/// A device that has just made its key.
pub struct Device {
    pub id: Vec<u8>,
    pub key: DeviceKey,
    pub client_data: Vec<u8>,
}

/// A device's answer to a challenge.
pub struct Signed {
    pub id: Vec<u8>,
    pub client_data: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub signature: Vec<u8>,
}

/// What a browser would say of the page that asks: `kind` is `webauthn.create` or
/// `webauthn.get`.
pub fn client_data(kind: &str, challenge: &str, origin: &str) -> Vec<u8> {
    json!({ "type": kind, "challenge": challenge, "origin": origin, "crossOrigin": false })
        .to_string()
        .into_bytes()
}

/// A device's public key as the server reads it: SubjectPublicKeyInfo, and its algorithm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceKey {
    pub alg: i64,
    pub spki: Vec<u8>,
}

impl DeviceKey {
    /// From what the device says when it makes one (WebAuthn's authenticator data): what
    /// `getPublicKey()` does in a browser.
    pub fn read(authenticator_data: &[u8]) -> Option<Self> {
        // The site's hash, the flags, a counter, the kind of device, and the length of its id.
        const BEFORE: usize = 32 + 1 + 4 + 16;
        const HAS_KEY: u8 = 0x40;
        if authenticator_data.get(32)? & HAS_KEY == 0 {
            return None;
        }
        let rest = authenticator_data.get(BEFORE..)?;
        let (length, rest) = rest.split_at_checked(2)?;
        let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
        let mut cbor = Cbor(rest.get(length..)?);

        let (mut kind, mut alg, mut curve) = (0, 0, 0);
        // `n` and `e`, or `x` and `y`.
        let (mut first, mut second, mut third) = (&[][..], &[][..], &[][..]);
        for _ in 0..cbor.map()? {
            match cbor.integer()? {
                1 => kind = cbor.integer()?,
                3 => alg = cbor.integer()?,
                -1 if kind == 2 => curve = cbor.integer()?,
                -1 => first = cbor.bytes()?,
                -2 => second = cbor.bytes()?,
                -3 => third = cbor.bytes()?,
                _ => return None,
            }
        }
        let spki = match (kind, alg, curve) {
            // ES256, on P-256.
            (2, -7, 1) if second.len() == 32 && third.len() == 32 => {
                [&P256[..], &[4], second, third].concat()
            }
            // RS256.
            (3, -257, _) if !first.is_empty() && !second.is_empty() => {
                let key = der(0x30, &[&der_integer(first), &der_integer(second)]);
                der(0x30, &[&RSA[..], &der(0x03, &[&[0][..], &key])])
            }
            _ => return None,
        };
        Some(Self { alg, spki })
    }
}

/// All of a P-256 key but its point.
const P256: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
/// `rsaEncryption`, without parameters.
const RSA: [u8; 15] = [
    0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
];

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = vec![tag];
    if length < 0x80 {
        out.push(length as u8);
    } else {
        let bytes = length.to_be_bytes();
        let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
        out.push(0x80 | (bytes.len() - zeros) as u8);
        out.extend(&bytes[zeros..]);
    }
    for part in parts {
        out.extend(*part);
    }
    out
}

fn der_integer(number: &[u8]) -> Vec<u8> {
    let zeros = number.iter().take_while(|byte| **byte == 0).count();
    let number = &number[zeros..];
    match number.first() {
        Some(..=0x7f) => der(0x02, &[number]),
        // With its first bit set it would be negative.
        _ => der(0x02, &[&[0][..], number]),
    }
}

/// As much of CBOR as a key is written in: a map of integers to integers or bytes.
struct Cbor<'a>(&'a [u8]);

impl<'a> Cbor<'a> {
    fn head(&mut self) -> Option<(u8, u64)> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        let value = match first & 0x1f {
            small @ 0..=23 => u64::from(small),
            wide @ 24..=27 => {
                let (number, rest) = self.0.split_at_checked(1 << (wide - 24))?;
                self.0 = rest;
                number
                    .iter()
                    .fold(0, |all, byte| (all << 8) | u64::from(*byte))
            }
            _ => return None,
        };
        Some((first >> 5, value))
    }

    fn map(&mut self) -> Option<u64> {
        let (kind, entries) = self.head()?;
        (kind == 5).then_some(entries)
    }

    fn integer(&mut self) -> Option<i64> {
        let (kind, value) = self.head()?;
        let value = i64::try_from(value).ok()?;
        match kind {
            0 => Some(value),
            1 => Some(-1 - value),
            _ => None,
        }
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let (kind, length) = self.head()?;
        if kind != 2 {
            return None;
        }
        let (bytes, rest) = self.0.split_at_checked(usize::try_from(length).ok()?)?;
        self.0 = rest;
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(id: &str, name: &str, channel_id: &str, at: i64) -> Secret {
        Secret {
            secret_id: id.into(),
            channel_id: channel_id.into(),
            name: name.into(),
            username: Some("raiz@ejemplo.test".into()),
            website: None,
            created_by: "u-ana".into(),
            created_by_name: Some("Ana".into()),
            allowed_user_ids: vec!["u-bob".into()],
            created_at: at,
        }
    }

    #[test]
    fn a_secret_is_for_its_people_and_the_admins() {
        let secret = secret("vs_1", "AWS", "ch_1", 1);
        for (who, role, may) in [
            ("u-ana", Role::Member, true),
            ("u-bob", Role::Member, true),
            ("u-carl", Role::Member, false),
            ("u-carl", Role::Admin, true),
            ("u-bob", Role::Guest, false),
        ] {
            assert_eq!(secret.is_for(who, role), may, "{who} {role:?}");
        }
    }

    #[test]
    fn a_search_reads_everything_but_the_password() {
        let mut secrets = vec![
            secret("vs_1", "Diseño (Figma)", "ch_1", 1),
            secret("vs_2", "AWS", "ch_2", 2),
        ];
        newest_first(&mut secrets);
        assert_eq!(secrets[0].secret_id, "vs_2");
        let label = |id: &str| match id {
            "ch_1" => "#Diseño".to_owned(),
            _ => "#Infra".to_owned(),
        };
        assert_eq!(find(&secrets, "", "", label), [0, 1]);
        assert_eq!(find(&secrets, "infra raiz", "", label), [0]);
        assert_eq!(find(&secrets, "diseno ANA", "", label), [1]);
        assert_eq!(find(&secrets, "ana", "ch_1", label), [1]);
        assert!(find(&secrets, "figma aws", "", label).is_empty());
    }

    #[test]
    fn only_websites_are_opened() {
        let site = |text| normalize_website(text);
        assert_eq!(
            site("ejemplo.test/a").as_deref(),
            Some("https://ejemplo.test/a")
        );
        assert_eq!(
            site(" http://localhost:3000 ").as_deref(),
            Some("http://localhost:3000/")
        );
        for bad in [
            "",
            "hola",
            "dos palabras.test",
            "javascript:alert(1)",
            "file:///c:/x.y",
            "ftp://ejemplo.test",
        ] {
            assert_eq!(site(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_easy_pin_is_refused() {
        for easy in ["1111", "1234", "9876", "0000"] {
            assert!(pin_problem(easy).is_some_and(|it| it.starts_with("Too easy")));
        }
        for odd in ["12", "12345", "12a4", ""] {
            assert_eq!(pin_problem(odd), Some("Use exactly 4 digits"));
        }
        for good in ["4821", "1357", "1212"] {
            assert_eq!(pin_problem(good), None, "{good}");
        }
    }

    #[test]
    fn a_password_has_one_of_each_kind() {
        for _ in 0..50 {
            let password = generate_password();
            assert_eq!(password.len(), 24);
            let has = |is: fn(&char) -> bool| password.chars().any(|c| is(&c));
            assert!(has(char::is_ascii_lowercase));
            assert!(has(char::is_ascii_uppercase));
            assert!(has(char::is_ascii_digit));
            assert!(has(char::is_ascii_punctuation));
            assert!(!password.contains(['l', 'I', 'O', '0', '1']));
        }
        assert_ne!(*generate_password(), *generate_password());
    }

    #[test]
    fn a_refusal_says_what_the_vault_says() {
        let refused =
            |status, body: Value| answer::<Value>(status, body.to_string().as_bytes()).unwrap_err();
        let clock = |at: i64| format!("<{at}>");
        let wrong = refused(
            401,
            json!({ "code": "PIN_WRONG", "message": "Wrong PIN. 4 tries left." }),
        );
        assert_eq!(wrong.why, Some(Why::WrongPin));
        assert_eq!(wrong.says(clock), "Wrong PIN. 4 tries left.");
        let locked = refused(
            423,
            json!({ "code": "PIN_LOCKED", "lockedUntil": 7, "message": "No." }),
        );
        assert_eq!(
            locked.says(clock),
            "Too many wrong PINs. The Vault is locked until <7>."
        );
        // The one of the sign-in has no code.
        let expired = refused(401, json!({ "message": "Unauthorized" }));
        assert!(expired.why.is_none() && expired.message.starts_with("Your session expired"));
        let gone = refused(404, json!({ "message": "Secret not found" }));
        assert!(gone.says(clock).starts_with("This secret was deleted"));
        assert_eq!(
            answer::<Value>(500, b"<html>").unwrap_err().message,
            "Request failed (500)"
        );
    }

    #[test]
    fn a_new_password_is_only_sent_when_there_is_one() {
        let mut draft = Draft {
            channel_id: "ch_1".into(),
            name: " AWS ".into(),
            username: String::new(),
            website: String::new(),
            password: Zeroizing::default(),
            allowed: vec!["u-bob".into()],
            card: false,
        };
        let body = draft.body();
        assert_eq!(body["name"], "AWS");
        assert!(body.get("password").is_none() && body.get("share").is_none());
        // Its spaces are part of it.
        draft.password = Zeroizing::new(" x ".into());
        draft.card = true;
        assert_eq!(draft.body()["password"], " x ");
        assert_eq!(draft.body()["share"], true);
    }

    /// What a device says when it makes a key: `key` in CBOR.
    fn made(key: &[u8]) -> Vec<u8> {
        let mut data = vec![7; 32];
        data.push(0x45);
        data.extend([0; 4 + 16]);
        data.extend([0, 3]);
        data.extend(b"ida");
        data.extend(key);
        data
    }

    #[test]
    fn a_devices_key_is_written_as_the_server_reads_it() {
        // {1: 2, 3: -7, -1: 1, -2: x, -3: y}
        let mut key = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        key.extend([0xaa; 32]);
        key.extend([0x22, 0x58, 0x20]);
        key.extend([0xbb; 32]);
        let read = DeviceKey::read(&made(&key)).unwrap();
        assert_eq!(read.alg, -7);
        assert_eq!(read.spki.len(), 91);
        assert_eq!(read.spki[..26], P256);
        assert_eq!(read.spki[26..28], [4, 0xaa]);
        assert_eq!(read.spki[90], 0xbb);

        // {1: 3, 3: -257, -1: n, -2: e}
        let mut key = vec![
            0xa4, 0x01, 0x03, 0x03, 0x39, 0x01, 0x00, 0x20, 0x59, 0x01, 0x00,
        ];
        key.extend([0xcc; 256]);
        key.extend([0x21, 0x43, 0x01, 0x00, 0x01]);
        let read = DeviceKey::read(&made(&key)).unwrap();
        assert_eq!(read.alg, -257);
        // The size and the beginning of every RSA key of 2,048 bits.
        assert_eq!(read.spki.len(), 294);
        assert_eq!(read.spki[..4], [0x30, 0x82, 0x01, 0x22]);
        assert_eq!(read.spki[4..19], RSA);
        assert_eq!(read.spki[289..], [0x02, 0x03, 0x01, 0x00, 0x01]);

        // Without a key, cut short, or of another kind.
        let mut none = made(&key);
        none[32] = 0x05;
        assert_eq!(DeviceKey::read(&none), None);
        assert_eq!(DeviceKey::read(&made(&key[..100])), None);
        assert_eq!(DeviceKey::read(&made(&[0xa1, 0x01, 0x04])), None);
    }

    #[test]
    fn a_challenge_names_the_devices() {
        let challenge: Challenge =
            serde_json::from_value(json!({ "challenge": "AQID", "credentialIds": ["CQkJ", "="] }))
                .unwrap();
        assert_eq!(challenge.devices(), [vec![9, 9, 9]]);
        let said = client_data("webauthn.get", "AQID", "https://ejemplo.test");
        let said: Value = serde_json::from_slice(&said).unwrap();
        assert_eq!(said["type"], "webauthn.get");
        assert_eq!(said["origin"], "https://ejemplo.test");
    }
}
