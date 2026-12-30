//! The team, for its admins (packages/shared/src/team.ts): who has an account and as what,
//! inviting by email, and taking someone out. Guests come from a channel's invitations.

use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::api::{Api, ApiError};
use crate::model::{Role, readable};

pub const MAX_DISPLAY_NAME: usize = 40;
/// The ones an admin gives; a guest is never made here.
pub const ROLES: [Role; 2] = [Role::Member, Role::Admin];

/// What each one is called.
pub fn role_label(role: Role) -> &'static str {
    match role {
        Role::Member => "Staff",
        Role::Admin => "Admin",
        Role::Guest => "Guest",
    }
}

/// As the server writes it.
pub fn role_id(role: Role) -> &'static str {
    match role {
        Role::Member => "member",
        Role::Admin => "admin",
        Role::Guest => "guest",
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountStatus {
    /// They haven't set their password yet.
    Invited,
    #[default]
    Active,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub user_id: String,
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub status: AccountStatus,
}

#[derive(Deserialize)]
struct One {
    member: Member,
}

impl Api {
    /// Everyone with an account; the guests, last.
    pub async fn team(&self) -> Result<Vec<Member>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            members: Vec<Member>,
        }
        let answer: Answer = self
            .call(Method::GET, &["admin", "users"], &[], None)
            .await?;
        Ok(answer.members)
    }

    /// They get an email with a password for the first time. `name`: empty, the email's.
    pub async fn invite_to_team(
        &self,
        email: &str,
        name: &str,
        role: Role,
    ) -> Result<Member, ApiError> {
        let mut body = json!({ "email": email.trim(), "role": role_id(role) });
        if !name.trim().is_empty() {
            body["displayName"] = name.trim().into();
        }
        let path = ["admin", "users"];
        let one: One = self.call(Method::POST, &path, &[], Some(body)).await?;
        Ok(one.member)
    }

    pub async fn set_team_role(&self, user_id: &str, role: Role) -> Result<Member, ApiError> {
        let path = ["admin", "users", user_id, "role"];
        let body = json!({ "role": role_id(role) });
        let one: One = self.call(Method::PUT, &path, &[], Some(body)).await?;
        Ok(one.member)
    }

    /// Their account is deleted; what they wrote stays.
    pub async fn remove_from_team(&self, user_id: &str) -> Result<(), ApiError> {
        let path = ["admin", "users", user_id];
        self.tell(Method::DELETE, &path, None).await
    }
}

/// Something that could be an email address: only the server knows more
/// (`PLAUSIBLE_EMAIL` of packages/shared/src/text.ts).
pub fn looks_like_email(text: &str) -> bool {
    let Some((name, host)) = text.split_once('@') else {
        return false;
    };
    // Something before the first dot, which isn't the first character, and after it.
    let dot = host.char_indices().skip(1).find(|(_, c)| *c == '.');
    !name.is_empty()
        && !host.contains('@')
        && !text.contains(char::is_whitespace)
        && !host.starts_with('.')
        && dot.is_some_and(|(at, _)| at + 1 < host.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_email_is_told_from_what_isnt() {
        for good in ["ana@ejemplo.test", "a.b+c@sub.ejemplo.test", "a@b.c"] {
            assert!(looks_like_email(good), "{good}");
        }
        for bad in [
            "",
            "ana",
            "ana@",
            "@ejemplo.test",
            "ana@ejemplo",
            "ana@ejemplo.",
            "ana@.test",
            "a@b@c.test",
            "ana ibarra@ejemplo.test",
        ] {
            assert!(!looks_like_email(bad), "{bad}");
        }
    }

    #[test]
    fn someone_of_the_team_is_read() {
        let one: One = serde_json::from_value(json!({ "member": {
            "userId": "u-1", "email": "ana@ejemplo.test", "displayName": "Ana",
            "role": "admin", "status": "invited", "createdAt": 5,
        } }))
        .unwrap();
        assert_eq!(one.member.role, Role::Admin);
        assert_eq!(one.member.status, AccountStatus::Invited);
        assert_eq!(role_label(one.member.role), "Admin");
    }
}
