//! Windows Hello, where there is none: the Vault is opened with its PIN. Linux has no key of
//! the computer that a program may ask to sign with.

use slack_core::api::Api;
use slack_core::apps::vault::{Refused, Unlocked};

#[derive(Clone, Debug)]
pub struct Hello;

impl Hello {
    pub fn look() -> Option<Self> {
        None
    }

    pub fn opens(&self, _: &[String]) -> bool {
        false
    }

    pub fn offers(&self, _: &[String]) -> bool {
        false
    }
}

pub fn decline() {}

pub async fn unlock(_: Api, _: isize) -> Result<Option<Unlocked>, Refused> {
    Ok(None)
}

pub async fn enroll(_: Api, _: Unlocked, _: isize, _: String, _: String) -> Result<(), Refused> {
    Err(Refused::new(
        "This computer can't open the Vault. Use your PIN.",
    ))
}
