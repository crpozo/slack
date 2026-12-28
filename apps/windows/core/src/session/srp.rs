//! SRP-6a the way Cognito speaks it, checked against Amplify's own code
//! (`tests/srp_vectors.json`): it proves the password without sending it.
//!
//! Cognito hashes numbers as Java's `BigInteger.toByteArray()` writes them: whole bytes,
//! with a zero in front when the first bit is set. [`padded`] is that rule, and it matters:
//! without it roughly one sign-in in two fails.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use num_bigint::BigUint;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::macros::format_description;
use zeroize::Zeroizing;

/// RFC 3526's 3072-bit group, with 2 as its generator.
const N_HEX: &[u8] = b"\
    FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD1\
    29024E088A67CC74020BBEA63B139B22514A08798E3404DD\
    EF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245\
    E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED\
    EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3D\
    C2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F\
    83655D23DCA3AD961C62F356208552BB9ED529077096966D\
    670C354E4ABC9804F1746C08CA18217C32905E462E36CE3B\
    E39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9\
    DE2BCBF6955817183995497CEA956AE515D2261898FA0510\
    15728E5A8AAAC42DAD33170D04507A33A85521ABDF1CBA64\
    ECFB850458DBEF0A8AEA71575D060C7DB3970F85A6E1E4C7\
    ABF5AE8CDB0933D71E8C94E04A25619DCEE3D2261AD2EE6B\
    F12FFA06D98A0864D87602733EC86A64521F2B18177B200C\
    BBE117577A615D6C770988C0BAD946E208E24FA074E5AB31\
    43DB5BFCE0FD108E4B82D120A93AD2CAFFFFFFFFFFFFFFFF";
const G: u32 = 2;

/// Our half of one sign-in.
pub(super) struct Srp {
    n: BigUint,
    /// The secret exponent, `a`.
    secret: BigUint,
    /// What Cognito gets to see of it, `A`.
    public: BigUint,
}

impl Srp {
    pub fn new() -> Self {
        let mut secret = Zeroizing::new([0u8; 128]);
        rand::fill(&mut secret[..]);
        Self::with_secret(BigUint::from_bytes_be(&secret[..]))
    }

    fn with_secret(secret: BigUint) -> Self {
        let n = BigUint::parse_bytes(N_HEX, 16).expect("N is a constant");
        let public = BigUint::from(G).modpow(&secret, &n);
        Self { n, secret, public }
    }

    /// `SRP_A`: plain hexadecimal, not padded.
    pub fn public_hex(&self) -> String {
        self.public.to_str_radix(16)
    }

    /// The key both sides reach only with the right password. `None`: Cognito's values
    /// make no sense (a `B` of zero would give the key away).
    pub fn key(
        &self,
        pool_name: &str,
        user_id: &str,
        password: &str,
        salt_hex: &str,
        b_hex: &str,
    ) -> Option<Zeroizing<[u8; 16]>> {
        let n = &self.n;
        let salt = BigUint::parse_bytes(salt_hex.as_bytes(), 16)?;
        let b = BigUint::parse_bytes(b_hex.as_bytes(), 16)?;
        if &b % n == BigUint::ZERO {
            return None;
        }

        let g = BigUint::from(G);
        let k = number(&hash(&[&padded(n), &padded(&g)]));
        let u = number(&hash(&[&padded(&self.public), &padded(&b)]));
        let identity = hash(&[
            pool_name.as_bytes(),
            user_id.as_bytes(),
            b":",
            password.as_bytes(),
        ]);
        let x = number(&hash(&[&padded(&salt), &identity]));

        // (B - k·g^x) ^ (a + u·x), with N added first: these numbers have no sign.
        let known = (k * g.modpow(&x, n)) % n;
        let base = (&b % n + n - known) % n;
        let shared = base.modpow(&(&self.secret + &u * &x), n);

        // HKDF cut to its first 16 bytes.
        let extracted = hmac(&padded(&u), &[&padded(&shared)]);
        let expanded = hmac(&extracted, &[b"Caldera Derived Key", &[1]]);
        let mut key = Zeroizing::new([0u8; 16]);
        key.copy_from_slice(&expanded[..16]);
        Some(key)
    }
}

/// `PASSWORD_CLAIM_SIGNATURE`. `None`: the secret block isn't base64.
pub(super) fn signature(
    key: &[u8; 16],
    pool_name: &str,
    user_id: &str,
    secret_block: &str,
    timestamp: &str,
) -> Option<String> {
    let block = STANDARD.decode(secret_block).ok()?;
    let signed = hmac(
        key,
        &[
            pool_name.as_bytes(),
            user_id.as_bytes(),
            &block,
            timestamp.as_bytes(),
        ],
    );
    Some(STANDARD.encode(signed))
}

/// `Sun Mar 1 12:00:03 UTC 2026`: in English, and the day without a zero.
pub(super) fn timestamp(utc: OffsetDateTime) -> String {
    utc.format(format_description!(
        "[weekday repr:short] [month repr:short] [day padding:none] \
         [hour]:[minute]:[second] UTC [year]"
    ))
    .expect("a UTC date has every part")
}

fn padded(number: &BigUint) -> Vec<u8> {
    let mut bytes = number.to_bytes_be();
    if bytes[0] >= 0x80 {
        bytes.insert(0, 0);
    }
    bytes
}

fn number(bytes: &[u8]) -> BigUint {
    BigUint::from_bytes_be(bytes)
}

fn hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut sha = Sha256::new();
    for part in parts {
        sha.update(part);
    }
    sha.finalize().into()
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Vector {
        name: String,
        pool_name: String,
        user_id: String,
        password: String,
        a: String,
        b: String,
        salt: String,
        secret_block: String,
        unix_time: i64,
        expected: Expected,
    }

    #[derive(Deserialize)]
    struct Expected {
        a: String,
        timestamp: String,
        hkdf_key: String,
        signature: String,
    }

    /// Invented values, answers computed by Amplify's compiled code: one case where no
    /// number needs padding, one where all start with a high bit, one with odd lengths.
    #[test]
    fn answers_like_amplify() {
        let vectors: Vec<Vector> =
            serde_json::from_str(include_str!("../../tests/srp_vectors.json")).unwrap();
        assert_eq!(vectors.len(), 3);
        for v in vectors {
            let srp = Srp::with_secret(BigUint::parse_bytes(v.a.as_bytes(), 16).unwrap());
            assert_eq!(srp.public_hex(), v.expected.a, "A: {}", v.name);

            let key = srp
                .key(&v.pool_name, &v.user_id, &v.password, &v.salt, &v.b)
                .unwrap();
            let key_hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(key_hex, v.expected.hkdf_key, "key: {}", v.name);

            let when = timestamp(OffsetDateTime::from_unix_timestamp(v.unix_time).unwrap());
            assert_eq!(when, v.expected.timestamp);
            assert_eq!(
                signature(&key, &v.pool_name, &v.user_id, &v.secret_block, &when).unwrap(),
                v.expected.signature,
                "signature: {}",
                v.name
            );
        }
    }
}
