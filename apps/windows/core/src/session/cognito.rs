//! What this app asks Cognito for, straight over HTTPS: signing in, new id tokens, and
//! passwords (the first one, another, or one that was forgotten). Its errors become the messages of apps/web/src/lib/auth.ts.

use std::collections::HashMap;
use std::time::Duration;

use reqwest::Client;
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::srp::{self, Srp};
use super::{AuthError, TokenError};
use crate::config::AppConfig;

const TIMEOUT: Duration = Duration::from_secs(15);

const EXTRA_STEP: &str = "This sign-in needs an extra step the app doesn't support yet.";

/// The user pool's app client. It has no secret: SRP is the proof.
pub(super) struct Cognito {
    region: String,
    /// The pool's id without its region, as SRP hashes it.
    pool_name: String,
    pub client_id: String,
}

pub(super) struct SignedIn {
    pub id_token: Zeroizing<String>,
    pub refresh_token: Zeroizing<String>,
}

/// What signing in needs next.
pub(super) enum Step {
    In(SignedIn),
    /// The first time, with the password of the invitation: one's own is missing.
    NewPassword(Challenge),
}

/// A sign-in left halfway. Cognito waits three minutes for the rest.
pub(super) struct Challenge {
    username: String,
    session: Zeroizing<String>,
}

pub(super) struct Renewed {
    pub id: Zeroizing<String>,
    pub access: Zeroizing<String>,
}

enum Failure {
    /// Nothing came back: no connection, or it took too long.
    Offline,
    /// Cognito said no.
    Refused { name: String, message: String },
    /// An answer this app can't use.
    Unexpected,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Answer {
    challenge_name: Option<String>,
    challenge_parameters: Option<HashMap<String, String>>,
    session: Option<String>,
    authentication_result: Option<Issued>,
    code_delivery_details: Option<Delivery>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Delivery {
    /// Where the code went, half hidden: `p***@m***`.
    destination: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Issued {
    id_token: String,
    access_token: Option<String>,
    /// Only when signing in: a refresh keeps the one it was made with.
    refresh_token: Option<String>,
}

impl Cognito {
    /// `None` for the local server, which must never see a real session, or if the
    /// pool's id isn't one.
    pub fn new(config: &AppConfig) -> Option<Self> {
        let (region, pool_name) = config.user_pool_id.split_once('_')?;
        // It becomes part of the address the tokens go to.
        let is_region = !region.is_empty()
            && region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        (!config.local && is_region).then(|| Self {
            region: region.to_owned(),
            pool_name: pool_name.to_owned(),
            client_id: config.user_pool_client_id.clone(),
        })
    }

    pub async fn sign_in(
        &self,
        email: &str,
        password: Zeroizing<String>,
    ) -> Result<Step, AuthError> {
        let sign_in_error = |failure| Doing::SignIn.failed(&failure);
        let http = client().map_err(sign_in_error)?;
        let srp = Srp::new();
        let request = json!({
            "AuthFlow": "USER_SRP_AUTH",
            "ClientId": self.client_id,
            "AuthParameters": { "USERNAME": email, "SRP_A": srp.public_hex() },
        });
        let challenge = self
            .call(&http, "InitiateAuth", &request)
            .await
            .map_err(sign_in_error)?;
        if challenge.challenge_name.as_deref() != Some("PASSWORD_VERIFIER") {
            return Err(AuthError(EXTRA_STEP.into()));
        }

        let request = self
            .password_answer(&srp, &challenge, &password)
            .ok_or_else(|| sign_in_error(Failure::Unexpected))?;
        drop(password);
        let answer = self
            .call(&http, "RespondToAuthChallenge", &request)
            .await
            .map_err(sign_in_error)?;
        if answer.challenge_name.as_deref() == Some("NEW_PASSWORD_REQUIRED") {
            let username = challenge.challenge_parameters.unwrap_or_default();
            let username = username.get("USER_ID_FOR_SRP").cloned();
            let session = answer.session.map(Zeroizing::new);
            let (Some(username), Some(session)) = (username, session) else {
                return Err(sign_in_error(Failure::Unexpected));
            };
            return Ok(Step::NewPassword(Challenge { username, session }));
        }
        signed_in(answer, Doing::SignIn).map(Step::In)
    }

    /// Ends a first sign-in with a password of one's own. `Err(None)`: it took too long, and
    /// it has to start again.
    pub async fn first_password(
        &self,
        challenge: &Challenge,
        password: &str,
    ) -> Result<SignedIn, Option<AuthError>> {
        let doing = Doing::FirstPassword;
        let request = json!({
            "ChallengeName": "NEW_PASSWORD_REQUIRED",
            "ClientId": self.client_id,
            "Session": challenge.session.as_str(),
            "ChallengeResponses": {
                "USERNAME": challenge.username,
                "NEW_PASSWORD": password,
            },
        });
        let http = client().map_err(|failure| doing.failed(&failure))?;
        match self.call(&http, "RespondToAuthChallenge", &request).await {
            Ok(answer) => signed_in(answer, doing).map_err(Some),
            Err(Failure::Refused { name, message })
                if name == "NotAuthorizedException"
                    && message.to_lowercase().contains("session") =>
            {
                Err(None)
            }
            Err(failure) => Err(Some(doing.failed(&failure))),
        }
    }

    /// Sends a code to change a password that was forgotten; where, if Cognito says it.
    pub async fn send_code(&self, email: &str) -> Result<Option<String>, AuthError> {
        let failed = |failure| Doing::AskCode.failed(&failure);
        let request = json!({ "ClientId": self.client_id, "Username": email });
        let http = client().map_err(failed)?;
        let answer = self.call(&http, "ForgotPassword", &request).await;
        let delivery = answer.map_err(failed)?.code_delivery_details;
        Ok(delivery.and_then(|it| it.destination))
    }

    pub async fn reset(&self, email: &str, code: &str, password: &str) -> Result<(), AuthError> {
        let failed = |failure| Doing::Reset.failed(&failure);
        let request = json!({
            "ClientId": self.client_id,
            "Username": email,
            "ConfirmationCode": code,
            "Password": password,
        });
        let http = client().map_err(failed)?;
        let reset = self.call(&http, "ConfirmForgotPassword", &request).await;
        reset.map(drop).map_err(failed)
    }

    pub async fn refresh(&self, refresh_token: &str) -> Result<Renewed, TokenError> {
        let http = client().map_err(refresh_error)?;
        let request = json!({
            "AuthFlow": "REFRESH_TOKEN_AUTH",
            "ClientId": self.client_id,
            "AuthParameters": { "REFRESH_TOKEN": refresh_token },
        });
        let answer = self
            .call(&http, "InitiateAuth", &request)
            .await
            .map_err(refresh_error)?;
        let issued = answer
            .authentication_result
            .ok_or(TokenError::Unavailable)?;
        Ok(Renewed {
            id: Zeroizing::new(issued.id_token),
            access: Zeroizing::new(issued.access_token.unwrap_or_default()),
        })
    }

    /// `access`: a token of the person who changes it. Their other devices stay signed in.
    pub async fn change_password(
        &self,
        access: &str,
        current: &str,
        new: &str,
    ) -> Result<(), AuthError> {
        let failed = |failure| Doing::Change.failed(&failure);
        let http = client().map_err(failed)?;
        let request = json!({
            "AccessToken": access,
            "PreviousPassword": current,
            "ProposedPassword": new,
        });
        let changed = self.call(&http, "ChangePassword", &request).await;
        changed.map(drop).map_err(failed)
    }

    /// The answer to `PASSWORD_VERIFIER`. `None`: the challenge lacks something.
    fn password_answer(&self, srp: &Srp, challenge: &Answer, password: &str) -> Option<Value> {
        let parameters = challenge.challenge_parameters.as_ref()?;
        // The person's id, not the email: it is what their password was hashed with.
        let user_id = parameters.get("USER_ID_FOR_SRP")?;
        let secret_block = parameters.get("SECRET_BLOCK")?;
        let key = srp.key(
            &self.pool_name,
            user_id,
            password,
            parameters.get("SALT")?,
            parameters.get("SRP_B")?,
        )?;
        let timestamp = srp::timestamp(OffsetDateTime::now_utc());
        let signature = srp::signature(&key, &self.pool_name, user_id, secret_block, &timestamp)?;
        let mut request = json!({
            "ChallengeName": "PASSWORD_VERIFIER",
            "ClientId": self.client_id,
            "ChallengeResponses": {
                "USERNAME": user_id,
                "PASSWORD_CLAIM_SECRET_BLOCK": secret_block,
                "TIMESTAMP": timestamp,
                "PASSWORD_CLAIM_SIGNATURE": signature,
            },
        });
        if let Some(session) = &challenge.session {
            request["Session"] = json!(session);
        }
        Some(request)
    }

    async fn call(
        &self,
        http: &Client,
        operation: &str,
        request: &Value,
    ) -> Result<Answer, Failure> {
        let offline = |err: reqwest::Error| {
            log::warn!("Cognito {operation}: {}", err.without_url());
            Failure::Offline
        };
        let response = http
            .post(format!(
                "https://cognito-idp.{}.amazonaws.com/",
                self.region
            ))
            // Before `json`, which only sets a content type when there is none.
            .header(CONTENT_TYPE, "application/x-amz-json-1.1")
            .header(
                "X-Amz-Target",
                format!("AWSCognitoIdentityProviderService.{operation}"),
            )
            .json(request)
            .send()
            .await
            .map_err(offline)?;
        let status = response.status();
        let body = response.bytes().await.map_err(offline)?;
        if status.is_success() {
            // The parser's own error could quote the answer, so it isn't logged.
            return serde_json::from_slice(&body).map_err(|_| Failure::Unexpected);
        }
        let failure = refusal(&body);
        match &failure {
            Failure::Refused { name, .. } => log::warn!("Cognito {operation}: {status}, {name}"),
            _ => log::warn!("Cognito {operation}: {status}"),
        }
        Err(failure)
    }
}

/// One client per operation: it's needed once an hour, and none is left holding a
/// connection or memory in between.
fn client() -> Result<Client, Failure> {
    Client::builder()
        .timeout(TIMEOUT)
        .https_only(true)
        .build()
        .map_err(|_| Failure::Unexpected)
}

fn refusal(body: &[u8]) -> Failure {
    #[derive(Deserialize)]
    struct Body {
        #[serde(rename = "__type")]
        name: String,
        #[serde(default, alias = "Message")]
        message: String,
    }
    match serde_json::from_slice::<Body>(body) {
        Ok(Body { name, message }) => Failure::Refused {
            // AWS may put a namespace in front: `com.amazonaws…#Name`.
            name: name.rsplit('#').next().unwrap_or_default().to_owned(),
            message,
        },
        Err(_) => Failure::Unexpected,
    }
}

fn refresh_error(failure: Failure) -> TokenError {
    match failure {
        Failure::Refused { name, .. }
            if matches!(
                name.as_str(),
                "NotAuthorizedException"
                    | "UserNotFoundException"
                    | "PasswordResetRequiredException"
            ) =>
        {
            TokenError::Expired
        }
        _ => TokenError::Unavailable,
    }
}

fn signed_in(answer: Answer, doing: Doing) -> Result<SignedIn, AuthError> {
    match (answer.authentication_result, answer.challenge_name) {
        (
            Some(Issued {
                id_token,
                refresh_token: Some(refresh_token),
                ..
            }),
            _,
        ) => Ok(SignedIn {
            id_token: Zeroizing::new(id_token),
            refresh_token: Zeroizing::new(refresh_token),
        }),
        (_, Some(_)) => Err(AuthError(EXTRA_STEP.into())),
        _ => Err(doing.failed(&Failure::Unexpected)),
    }
}

/// What the person was at when Cognito said no: the same error means different things.
#[derive(Clone, Copy)]
enum Doing {
    SignIn,
    FirstPassword,
    AskCode,
    Reset,
    Change,
}

impl Doing {
    /// `authErrorMessage` of apps/web/src/lib/auth.ts.
    fn failed(self, failure: &Failure) -> AuthError {
        let text = match failure {
            Failure::Offline => "You're offline. Check your connection and try again.",
            Failure::Unexpected => self.fallback(),
            // Cognito's 7-day limit on the emailed temporary password.
            Failure::Refused { name, message }
                if name == "NotAuthorizedException"
                    && message
                        .to_lowercase()
                        .contains("temporary password has expired") =>
            {
                "Your invitation has expired. Ask whoever invited you to invite you again: \
                 you'll get a new email."
            }
            Failure::Refused { name, .. } => self.refused(name),
        };
        AuthError(text.into())
    }

    fn refused(self, name: &str) -> &'static str {
        match (name, self) {
            ("NotAuthorizedException", Self::Change) => "Your current password is incorrect.",
            // An invitation not used yet.
            ("NotAuthorizedException", Self::AskCode) => {
                "You haven't chosen a password yet. Sign in with the temporary password from your \
                 invitation email."
            }
            ("InvalidParameterException", Self::AskCode) => {
                "There's no verified email on this account to send a code to. Ask your \
                 administrator to reset your password."
            }
            ("InvalidParameterException", Self::FirstPassword | Self::Reset | Self::Change) => {
                "Passwords can't start or end with a space."
            }
            ("NotAuthorizedException" | "UserNotFoundException", _) => {
                "Incorrect email or password."
            }
            ("UserNotConfirmedException", _) => {
                "Your account is not confirmed yet. Contact your administrator."
            }
            ("PasswordResetRequiredException", _) => {
                "You need to reset your password: use “Forgot password?” to get a code by email."
            }
            (
                "LimitExceededException"
                | "TooManyRequestsException"
                | "TooManyFailedAttemptsException",
                _,
            ) => "Too many attempts. Wait a moment and try again.",
            ("InvalidPasswordException", _) => "Choose a password of at least 8 characters.",
            ("CodeMismatchException", _) => "That code isn't right. Check the email and try again.",
            ("ExpiredCodeException", _) => "That code has expired. Send a new one.",
            _ => self.fallback(),
        }
    }

    fn fallback(self) -> &'static str {
        match self {
            Self::SignIn => "Couldn't sign in. Please try again.",
            Self::FirstPassword => "Couldn't set your password. Please try again.",
            Self::AskCode => "Couldn't send the code. Please try again.",
            Self::Reset => "Couldn't reset your password. Please try again.",
            Self::Change => "Couldn't change your password. Please try again.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_ends_the_session_and_a_bad_moment_does_not() {
        let revoked = br#"{"__type":"NotAuthorizedException","message":"Token revoked"}"#;
        assert_eq!(refresh_error(refusal(revoked)), TokenError::Expired);
        let busy = br#"{"__type":"TooManyRequestsException","message":"Rate exceeded"}"#;
        assert_eq!(refresh_error(refusal(busy)), TokenError::Unavailable);
        assert_eq!(refresh_error(refusal(b"<html>")), TokenError::Unavailable);
        assert_eq!(refresh_error(Failure::Offline), TokenError::Unavailable);

        assert_eq!(
            Doing::SignIn.failed(&refusal(revoked)).0,
            "Incorrect email or password."
        );
        let old_invitation = br#"{"__type":"NotAuthorizedException",
            "message":"Temporary password has expired and must be reset by an administrator."}"#;
        assert!(
            Doing::SignIn
                .failed(&refusal(old_invitation))
                .0
                .starts_with("Your invitation has expired.")
        );
    }
}
