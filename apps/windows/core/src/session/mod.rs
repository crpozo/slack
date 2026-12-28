//! Who is signed in, and what this app keeps on the device.

use std::borrow::Cow;
use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use tokio::sync::Mutex as AsyncMutex;
use zeroize::Zeroizing;

use crate::config::AppConfig;
use crate::model::{Role, SessionUser};

pub mod cache;
mod cognito;
mod disk;
mod srp;

use cognito::{Challenge, Cognito, SignedIn, Step};

const SESSION_FILE: &str = "session.bin";
/// Bump when `Kept` changes: an older file is ignored, and the person signs in again.
const SESSION_VERSION: u32 = 1;
/// A token with less than this left is replaced before it's handed out.
const MIN_LEFT_SECS: i64 = 5 * 60;

/// The invented person of the local server; nothing of theirs touches the disk.
const LOCAL_USER_ID: &str = "00000000-0000-4000-8000-000000000000";
const LOCAL_TOKEN_SECS: i64 = 365 * 24 * 60 * 60;

/// packages/shared/src/roles.ts.
const GUEST_GROUP: &str = "guests";
const ADMIN_GROUP: &str = "admins";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// Cognito refused the session: the person has to sign in again.
    Expired,
    /// No connection, or Cognito is having a bad moment: try later.
    Unavailable,
}

/// A valid Cognito id token for the WebSocket's `?token=` and the API's bearer.
pub trait TokenSource: Send + Sync {
    fn id_token(&self) -> BoxFuture<'_, Result<String, TokenError>>;
}

/// What the login screen shows; never holds what the person typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthError(pub String);

/// A signed-in person. Tokens are never logged, and its `Debug` hides them.
pub struct Session {
    user: SessionUser,
    /// `None` for the invented person of the local server.
    cognito: Option<Cognito>,
    tokens: AsyncMutex<Tokens>,
    /// Whether the session still stands. Locked while its file changes, so a refresh that
    /// ends after signing out can't bring the file back.
    live: Mutex<bool>,
}

/// Where a sign-in got to.
pub enum SignIn {
    Done(Session),
    /// It was with the password of an invitation: one of their own is missing.
    NewPassword(FirstPassword),
}

pub struct FirstPassword {
    cognito: Cognito,
    challenge: Challenge,
}

impl FirstPassword {
    /// `Err((why, over))`; `over`: it took too long, and it has to start again.
    pub async fn choose(
        self,
        password: Zeroizing<String>,
    ) -> Result<Session, (AuthError, Option<Self>)> {
        match self
            .cognito
            .first_password(&self.challenge, &password)
            .await
        {
            Ok(signed_in) => Session::begin(self.cognito, signed_in)
                .await
                .map_err(|err| (err, None)),
            Err(Some(err)) => Err((err, Some(self))),
            Err(None) => Err((
                AuthError("That took too long. Sign in again with your temporary password.".into()),
                None,
            )),
        }
    }
}

fn cognito_of(config: &AppConfig) -> Result<Cognito, AuthError> {
    Cognito::new(config).ok_or_else(|| AuthError("Couldn't sign in. Please try again.".into()))
}

impl Session {
    /// Signs in with Cognito (USER_SRP_AUTH: the password never leaves this computer)
    /// and keeps the refresh token, encrypted by Windows for this user (DPAPI).
    pub async fn sign_in(
        config: &AppConfig,
        email: &str,
        password: Zeroizing<String>,
    ) -> Result<SignIn, AuthError> {
        // Cognito usernames here are emails, matched case-insensitively.
        let email = email.trim().to_lowercase();
        if email.is_empty() {
            return Err(AuthError("Enter your email.".into()));
        }
        if password.is_empty() {
            return Err(AuthError("Enter your password.".into()));
        }
        let cognito = cognito_of(config)?;
        match cognito.sign_in(&email, password).await? {
            Step::In(signed_in) => Self::begin(cognito, signed_in).await.map(SignIn::Done),
            Step::NewPassword(challenge) => {
                Ok(SignIn::NewPassword(FirstPassword { cognito, challenge }))
            }
        }
    }

    async fn begin(cognito: Cognito, signed_in: SignedIn) -> Result<Self, AuthError> {
        let session = Tokens::issued(signed_in.id_token, signed_in.refresh_token)
            .and_then(|tokens| Self::new(Some(cognito), tokens))
            .ok_or_else(|| AuthError("Couldn't read your session. Please try again.".into()))?;
        session.keep(&*session.tokens.lock().await);
        Ok(session)
    }

    /// For a password that was forgotten: a code goes to the email. Where, half hidden.
    pub async fn send_code(config: &AppConfig, email: &str) -> Result<Option<String>, AuthError> {
        let email = email.trim().to_lowercase();
        if email.is_empty() {
            return Err(AuthError("Enter your email.".into()));
        }
        cognito_of(config)?.send_code(&email).await
    }

    /// Changes a forgotten password with that code, and signs in with it.
    pub async fn reset_password(
        config: &AppConfig,
        email: &str,
        code: &str,
        password: Zeroizing<String>,
    ) -> Result<SignIn, AuthError> {
        let username = email.trim().to_lowercase();
        let cognito = cognito_of(config)?;
        cognito.reset(&username, code.trim(), &password).await?;
        Self::sign_in(config, email, password).await
    }

    /// The session kept from last time, without touching the network. `None`: sign in.
    pub fn restore(config: &AppConfig) -> Option<Self> {
        let cognito = Cognito::new(config)?;
        let content = disk::read(&data_dir().ok()?.join(SESSION_FILE))?;
        let kept: Kept = serde_json::from_slice(&content).ok()?;
        if kept.version != SESSION_VERSION || kept.client_id != cognito.client_id {
            return None;
        }
        let tokens = Tokens {
            id: Zeroizing::new(kept.id_token.into_owned()),
            expires_at: kept.expires_at,
            refresh: Zeroizing::new(kept.refresh_token.into_owned()),
        };
        Self::new(Some(cognito), tokens)
    }

    /// Someone invented, for the local server only (`config.local`).
    pub fn local(config: &AppConfig) -> Self {
        assert!(config.local, "the invented session is for the local server");
        let now = unix_now();
        let claims = json!({
            "sub": LOCAL_USER_ID,
            "email": "persona0@example.test",
            "cognito:groups": [ADMIN_GROUP],
            "iat": now,
            "exp": now + LOCAL_TOKEN_SECS,
        });
        Tokens::issued(unsigned_token(&claims), Zeroizing::default())
            .and_then(|tokens| Self::new(None, tokens))
            .expect("the token was written right here")
    }

    /// As the token of the last sign-in or start says: a role changed since then shows
    /// the next time the app opens (the server enforces the new one at once).
    pub fn user(&self) -> &SessionUser {
        &self.user
    }

    /// Forgets the session and everything of this person on the device.
    pub fn sign_out(&self) {
        self.end();
        cache::clear(&self.user.user_id);
    }

    fn new(cognito: Option<Cognito>, tokens: Tokens) -> Option<Self> {
        Some(Self {
            user: Claims::of(&tokens.id)?.user(),
            cognito,
            tokens: AsyncMutex::new(tokens),
            live: Mutex::new(true),
        })
    }

    async fn current_id_token(&self) -> Result<String, TokenError> {
        // Held while refreshing: whoever asks meanwhile waits here and finds the new token.
        let mut tokens = self.tokens.lock().await;
        if !*self.live() {
            return Err(TokenError::Expired);
        }
        if let Some(cognito) = &self.cognito
            && tokens.expires_at - unix_now() <= MIN_LEFT_SECS
        {
            let id = match cognito.refresh(&tokens.refresh).await {
                Ok(renewed) => renewed.id,
                Err(TokenError::Expired) => {
                    // It will never work again: the next start goes straight to signing in.
                    self.end();
                    return Err(TokenError::Expired);
                }
                Err(err) => return Err(err),
            };
            let renewed = Tokens::issued(id, tokens.refresh.clone());
            *tokens = renewed.ok_or(TokenError::Unavailable)?;
            self.keep(&tokens);
        }
        Ok(tokens.id.as_str().to_owned())
    }

    /// The session as the web app keeps it in its `localStorage` (Amplify's names), for a
    /// window of the web inside this app. The window keeps nothing on the disk.
    pub async fn lend(&self, client_id: &str) -> Result<Vec<(String, String)>, TokenError> {
        let id = self.current_id_token().await?;
        let (access, refresh) = match &self.cognito {
            Some(cognito) => {
                let refresh = self.tokens.lock().await.refresh.clone();
                (cognito.refresh(&refresh).await?.access, refresh)
            }
            // Of the local server's invented person: the page only reads who it is.
            None => (
                Zeroizing::new(id.clone()),
                Zeroizing::new("local".to_owned()),
            ),
        };
        // Cognito's name for the person, which is not always their id.
        let person = username_of(&access).unwrap_or_else(|| self.user.user_id.clone());
        let base = format!("CognitoIdentityServiceProvider.{client_id}");
        let of = |name: &str| format!("{base}.{person}.{name}");
        Ok(vec![
            (format!("{base}.LastAuthUser"), person.clone()),
            (of("idToken"), id),
            (of("accessToken"), access.to_string()),
            (of("refreshToken"), refresh.to_string()),
            (of("clockDrift"), "0".into()),
        ])
    }

    /// Cognito wants the current one too. Neither is kept anywhere.
    pub async fn change_password(
        &self,
        current: Zeroizing<String>,
        new: Zeroizing<String>,
    ) -> Result<(), AuthError> {
        const FAILED: &str = "Couldn't change your password. Please try again.";
        let Some(cognito) = &self.cognito else {
            return Err(AuthError("There are no passwords here.".into()));
        };
        let refresh = self.tokens.lock().await.refresh.clone();
        let renewed = cognito.refresh(&refresh).await;
        let access = renewed.map_err(|_| AuthError(FAILED.into()))?.access;
        cognito.change_password(&access, &current, &new).await
    }

    fn live(&self) -> MutexGuard<'_, bool> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the session down. If it can't, the person is signed in until the app closes.
    fn keep(&self, tokens: &Tokens) {
        let Some(cognito) = &self.cognito else {
            return;
        };
        let live = self.live();
        if !*live {
            return;
        }
        let kept = Kept {
            version: SESSION_VERSION,
            client_id: cognito.client_id.as_str().into(),
            id_token: tokens.id.as_str().into(),
            expires_at: tokens.expires_at,
            refresh_token: tokens.refresh.as_str().into(),
        };
        let written = serde_json::to_vec(&kept)
            .map_err(io::Error::from)
            .and_then(|content| {
                let content = Zeroizing::new(content);
                disk::write(&data_dir()?.join(SESSION_FILE), &content)
            });
        if let Err(err) = written {
            log::warn!("The session could not be kept: {err}");
        }
    }

    fn end(&self) {
        let mut live = self.live();
        *live = false;
        if self.cognito.is_some()
            && let Ok(dir) = data_dir()
        {
            disk::remove(&dir.join(SESSION_FILE));
        }
    }
}

impl TokenSource for Session {
    fn id_token(&self) -> BoxFuture<'_, Result<String, TokenError>> {
        Box::pin(self.current_id_token())
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("user_id", &self.user.user_id)
            .finish_non_exhaustive()
    }
}

/// `%LOCALAPPDATA%\MindfulTech Slack Native`, created on demand.
pub fn data_dir() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?;
    let dir = PathBuf::from(local).join("MindfulTech Slack Native");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Tokens {
    id: Zeroizing<String>,
    /// When `id` runs out, in seconds of this computer's clock.
    expires_at: i64,
    refresh: Zeroizing<String>,
}

impl Tokens {
    /// Tokens that have just arrived. `None`: the id token can't be read.
    fn issued(id: Zeroizing<String>, refresh: Zeroizing<String>) -> Option<Self> {
        let claims = Claims::of(&id)?;
        Some(Self {
            id,
            // Its lifetime counted from now, not its own `exp`: this clock may be wrong.
            expires_at: unix_now() + (claims.exp - claims.iat),
            refresh,
        })
    }
}

/// What `session.bin` holds. The id token too: opening the app again within the hour
/// doesn't need Cognito.
#[derive(Serialize, Deserialize)]
struct Kept<'a> {
    version: u32,
    /// Tokens of another user pool's client are of no use.
    client_id: Cow<'a, str>,
    id_token: Cow<'a, str>,
    expires_at: i64,
    refresh_token: Cow<'a, str>,
}

/// The id token's payload. Its signature is the server's to check: it came from Cognito
/// over TLS, and here it only decides what is shown.
#[derive(Deserialize)]
struct Claims {
    sub: String,
    email: String,
    #[serde(rename = "cognito:groups", default)]
    groups: Vec<String>,
    iat: i64,
    exp: i64,
}

impl Claims {
    fn of(token: &str) -> Option<Self> {
        let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
        serde_json::from_slice(&payload).ok()
    }

    fn user(self) -> SessionUser {
        SessionUser {
            role: role_from_groups(&self.groups),
            user_id: self.sub,
            email: self.email,
        }
    }
}

/// `roleFromGroups` of packages/shared/src/roles.ts: someone in both groups is a guest.
fn role_from_groups(groups: &[String]) -> Role {
    let is_in = |group: &str| groups.iter().any(|g| g == group);
    if is_in(GUEST_GROUP) {
        Role::Guest
    } else if is_in(ADMIN_GROUP) {
        Role::Admin
    } else {
        Role::Member
    }
}

fn username_of(access: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Access {
        username: Option<String>,
    }
    let payload = URL_SAFE_NO_PAD.decode(access.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Access>(&payload).ok()?.username
}

fn unsigned_token(claims: &serde_json::Value) -> Zeroizing<String> {
    let header = URL_SAFE_NO_PAD.encode(json!({ "alg": "none" }).to_string());
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    Zeroizing::new(format!("{header}.{payload}."))
}

fn unix_now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_token_says_who_and_what_role() {
        let user = |groups: Option<&[&str]>| {
            let mut claims = json!({
                "sub": "u1", "email": "persona@example.test", "iat": 1000, "exp": 4600,
            });
            if let Some(groups) = groups {
                claims["cognito:groups"] = json!(groups);
            }
            Claims::of(&unsigned_token(&claims)).unwrap().user()
        };
        assert_eq!(
            user(None),
            SessionUser {
                user_id: "u1".into(),
                email: "persona@example.test".into(),
                role: Role::Member,
            }
        );
        assert_eq!(user(Some(&["admins"])).role, Role::Admin);
        assert_eq!(user(Some(&["admins", "guests"])).role, Role::Guest);
        assert_eq!(user(Some(&["another-app"])).role, Role::Member);
        assert!(Claims::of("not a token").is_none());
    }
}
