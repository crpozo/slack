//! Credentials in messages: spotting them before they are sent in the clear, and
//! splitting a revealed secret into its parts. A port of apps/web/src/lib/credentials.ts:
//! the reasons behind each rule are there.
//!
//! It errs on the side of plain text: a false positive hides someone's message and
//! deletes it a day later, so each rule needs a credential-looking value, not just a word.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::{Regex, RegexSet};

const MIN_LENGTH: usize = 8;
const MAX_PASSWORD_LENGTH: usize = 64;
const MAX_LENGTH: usize = 200;
/// A signed token (JWT) runs longer than any password, and looks like nothing else.
const MAX_JWT_LENGTH: usize = 4096;

/// Usernames that mean "an account login" when a password-looking value follows.
const USERNAMES: [&str; 12] = [
    "admin",
    "administrator",
    "root",
    "user",
    "usuario",
    "username",
    "login",
    "sa",
    "postgres",
    "ubuntu",
    "ec2-user",
    "guest",
];

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)[a-z0-9_.%+-]+@[a-z0-9_-]+(?:\.[a-z0-9_-]+)*\.[a-z]{2,}"));

/// Shapes that look random but aren't credentials.
static NOT_A_CREDENTIAL: LazyLock<RegexSet> = LazyLock::new(|| {
    let shapes = [
        // URLs
        r"(?i)^[a-z][a-z0-9+.-]*://",
        r"(?i)^www\.",
        // Mentions, hashtags
        r"^[@#]",
        // Files
        concat!(
            r"(?i)^[a-z0-9_.-]+\.(?:pdf|docx?|xlsx?|pptx?|png|jpe?g|gif|webp|svg|txt|csv|zip|md",
            r"|js|ts|tsx|py|json|html?|css)$"
        ),
        // Versions
        r"(?i)^v?[0-9]+(?:\.[0-9]+)+(?:[-+][a-z0-9_.]+)?$",
        // Issue keys (PROJ-123)
        r"^[A-Z][A-Z0-9]{1,9}-[0-9]+$",
        // snake_case
        r"^[a-z]+(?:_[a-z0-9]+)+$",
        // Numbers, dates, times, phone numbers
        r"^[0-9\s.,:/+-]+$",
        // A terminal's "user@host", the machine's name in hyphenated words
        r"^[a-z_][a-z0-9_.-]*@[A-Za-z][A-Za-z0-9]*(?:-[A-Za-z0-9]+)+$",
    ];
    RegexSet::new(shapes).expect("fixed patterns")
});

/// A shell prompt: "user@host folder %" (zsh), "user@host:~/x$" (bash).
static SHELL_PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?:^|\s)([A-Za-z0-9_.-]+@[A-Za-z0-9_.-]+)(?::\S*|\s+\S+)?\s*[%$#](?:\s|$)")
});

static JWT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^eyJ[A-Za-z0-9_-]+\.eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*$"));

/// Code, not a password, when it sits in a sentence: calls, generics, assignments, money.
static CODE_LIKE: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"[()\[\]{}<>=;"'`’]|^\p{Sc}|\p{Sc}[0-9]"#));

/// How a message that is a label and its value begins: the word that announces a
/// credential, at most after an article and one more ("the wifi password").
const LABEL: &str = concat!(
    r"(?i)^(?:(?:the|my|our|your|el|la|mi|tu|su)\s+)?(?:[^\s:=]+\s+)?",
    r"\b(?:contrase[ñn]a|password|passwd|passcode|pass|pwd|clave|token|api[ _-]?key|secret|pin)\b"
);

/// "password: x", "pwd=x", "la clave es x": the value ends the message.
static KEYWORD_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"{LABEL}\s*(?:(?P<sep>[:=])\s*|\s+(?:is|es|was|era|:)?\s*)(?P<value>\S+)$"
    ))
});

/// "Contraseña del wifi: x": up to three more words before the value.
static KEYWORD_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"{LABEL}(?:\s+[^\s:=]+){{0,3}}?\s*[:=]\s*(?P<value>\S+)$"
    ))
});

/// A public key is made to be handed out.
static SSH_PUBLIC_KEY: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"^(?:ssh-(?:rsa|ed25519|dss)|ecdsa-sha2-nistp[0-9]+",
        r"|sk-(?:ssh-ed25519|ecdsa-sha2-nistp256)@openssh\.com)",
        r"\s+[A-Za-z0-9+/]{40,}={0,3}(?:\s+\S.*)?$"
    ))
});

/// The one kind of secret that isn't one line.
static PRIVATE_KEY: LazyLock<Regex> =
    LazyLock::new(|| regex(r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----"));

/// A URL carrying a login: https://user:pass@host
static URL_LOGIN: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)\b[a-z][a-z0-9+.-]*://[^\s/:@]+:[^\s/@]+@"));

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a fixed pattern")
}

/// Whether all of `text` is a key: one random-looking string, or a private key.
pub fn is_token(text: &str) -> bool {
    let text = text.trim();
    // A private key is a secret whatever its shape; a public key never is.
    if PRIVATE_KEY.is_match(text) {
        return true;
    }
    if text.is_empty() || SSH_PUBLIC_KEY.is_match(text) || text.contains(char::is_whitespace) {
        return false;
    }
    let bare = strip(text);
    let jwt = text.len() <= MAX_JWT_LENGTH && JWT.is_match(bare);
    jwt || is_high_entropy(bare) || is_high_entropy(text)
}

/// Whether `text` likely holds a credential, and should go out as a secret.
pub fn is_credential(text: &str) -> bool {
    let text = text.trim();
    if is_token(text) {
        return true;
    }
    // A password is one line: several are notes, code, a list.
    if text.is_empty() || SSH_PUBLIC_KEY.is_match(text) || text.contains(['\r', '\n']) {
        return false;
    }
    (MIN_LENGTH..=MAX_LENGTH).contains(&length(text))
        && (URL_LOGIN.is_match(text)
            || email_and_password(text)
            || user_and_password(text)
            || label_and_value(text)
            || password_in_sentence(text))
}

fn email_and_password(text: &str) -> bool {
    EMAIL.find_iter(text).any(|email| {
        let after = &text[email.end()..];
        let next = after.trim_start_matches(|c: char| c.is_whitespace() || ":/|,;-".contains(c));
        next.len() < after.len()
            && next
                .split_whitespace()
                .next()
                .is_some_and(|word| is_credential_value(strip(word)))
    })
}

/// A common username, then a password (separators like "/" skipped).
fn user_and_password(text: &str) -> bool {
    let words: Vec<&str> = text
        .split_whitespace()
        .map(strip)
        .filter(|word| word.contains(char::is_alphanumeric))
        .collect();
    words.windows(2).any(|pair| {
        is_username(pair[0].trim_end_matches([':', '/', '='])) && is_credential_value(pair[1])
    })
}

/// A label and its value, and nothing else. After ":" or "=" any value of four characters
/// counts; without one it has to look like a password ("the password is wrong" doesn't).
fn label_and_value(text: &str) -> bool {
    let explicit = |value: &str| is_credential_value(value) || length(value) >= 4;
    let keyword = KEYWORD_VALUE.captures(text).is_some_and(|found| {
        let value = strip(&found["value"]);
        match found.name("sep") {
            Some(_) => explicit(value),
            None => is_credential_value(value),
        }
    });
    let label = || KEYWORD_LABEL.captures(text);
    keyword || label().is_some_and(|found| explicit(strip(&found["value"])))
}

/// A sentence is full of words with three kinds of characters that aren't passwords
/// ("iPhone15", "Sprint12!"): here it also needs a symbol of its own. Never the
/// "user@host" of a pasted terminal prompt.
fn password_in_sentence(text: &str) -> bool {
    let prompts: Vec<&str> = SHELL_PROMPT
        .captures_iter(text)
        .filter_map(|found| found.get(1))
        .map(|host| host.as_str())
        .collect();
    text.split_whitespace()
        .filter(|word| !prompts.iter().any(|prompt| word.starts_with(*prompt)))
        .any(|word| {
            let word = word
                .trim_start_matches(['"', '\'', '`', '(', '<', '[', '*', '_', '~'])
                .trim_end_matches([
                    '"', '\'', '`', ')', '>', ']', '*', '_', '~', '.', ',', ';', ':', '!', '?',
                ]);
            is_high_entropy(word)
                && is_mixed_password(word)
                && !only_joiners(word)
                && !CODE_LIKE.is_match(word)
        })
}

/// Without its quotes, brackets and final punctuation.
fn strip(word: &str) -> &str {
    word.trim_start_matches(['"', '\'', '`', '(', '<', '['])
        .trim_end_matches(['"', '\'', '`', ')', '>', ']', ',', '.', ';', '!', '?'])
}

fn is_username(word: &str) -> bool {
    USERNAMES.contains(&word.to_lowercase().as_str())
}

fn is_email(word: &str) -> bool {
    EMAIL
        .find(word)
        .is_some_and(|found| found.len() == word.len())
}

/// As JavaScript counts, like the web app.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Letters in any language are letters: "Averigüe" has no symbol.
struct Kinds {
    lower: bool,
    upper: bool,
    digit: bool,
    symbol: bool,
}

impl Kinds {
    fn of(word: &str) -> Self {
        Self {
            lower: word.contains(char::is_lowercase),
            upper: word.contains(char::is_uppercase),
            digit: word.contains(char::is_numeric),
            symbol: word.contains(|c: char| !c.is_alphanumeric()),
        }
    }

    fn count(&self) -> usize {
        [self.lower, self.upper, self.digit, self.symbol]
            .into_iter()
            .filter(|has| *has)
            .count()
    }
}

/// Symbols that join words and numbers ("ISO-27001:2022"): not a password's.
fn only_joiners(word: &str) -> bool {
    word.chars()
        .all(|c| c.is_alphanumeric() || "-_/.:,'’".contains(c))
}

/// 8 to 64 characters of three kinds. A code in capitals has them too: there the symbol
/// must be more than a joiner.
fn is_mixed_password(word: &str) -> bool {
    let kinds = Kinds::of(word);
    (MIN_LENGTH..=MAX_PASSWORD_LENGTH).contains(&length(word))
        && kinds.count() >= 3
        && (kinds.lower || !only_joiners(word))
}

/// A password, or a key: 20 to 200 random characters of two kinds.
fn is_high_entropy(word: &str) -> bool {
    let length = length(word);
    if !(MIN_LENGTH..=MAX_LENGTH).contains(&length)
        || word.contains(char::is_whitespace)
        || is_email(word)
        || NOT_A_CREDENTIAL.is_match(word)
    {
        return false;
    }
    is_mixed_password(word)
        || (length >= 20 && Kinds::of(word).count() >= 2 && entropy_per_char(word) >= 3.5)
}

/// Bits of randomness per character (Shannon entropy).
fn entropy_per_char(word: &str) -> f64 {
    let mut counts = HashMap::new();
    for c in word.chars() {
        *counts.entry(c).or_insert(0_u32) += 1;
    }
    let all = length(word) as f64;
    let share = counts.values().map(|n| f64::from(*n) / all);
    -share.map(|p| p * p.log2()).sum::<f64>()
}

/// After a keyword or a username: anything random, or six characters with a digit or a
/// symbol ("hola1234"); never a plain word.
fn is_credential_value(word: &str) -> bool {
    if is_high_entropy(word) {
        return true;
    }
    let kinds = Kinds::of(word);
    length(word) >= 6
        && !is_email(word)
        && !NOT_A_CREDENTIAL.is_match(word)
        && (kinds.lower || kinds.upper)
        && (kinds.digit || kinds.symbol)
}

// --- A revealed secret, part by part ------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretPart {
    /// "Email", "User", "Password", or the line's own ("API key: …").
    pub label: Option<String>,
    pub value: String,
    /// A title over the parts under it, not a value to copy.
    pub heading: bool,
}

impl SecretPart {
    fn new(label: Option<&str>, value: &str) -> Self {
        Self {
            label: label.map(str::to_owned),
            value: value.to_owned(),
            heading: false,
        }
    }

    fn heading(value: &str) -> Self {
        Self {
            heading: true,
            ..Self::new(None, value)
        }
    }
}

/// The parts of a secret, to copy one by one. A single value stays whole.
pub fn secret_parts(text: &str) -> Vec<SecretPart> {
    // A key is one thing to copy, never its words.
    if PRIVATE_KEY.is_match(text) {
        return vec![SecretPart::new(Some("Private key"), text.trim())];
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut parts = Vec::new();
    for (i, line) in lines.iter().copied().enumerate() {
        // "Acme Store:" over an account's email and password.
        let titled = line.strip_suffix(':').map(str::trim_end);
        if let Some(name) = titled.filter(|name| lines.len() > 1 && is_name(name)) {
            parts.push(SecretPart::heading(name));
            continue;
        }
        // The first of several lines, just a name: what the secret is for.
        if i == 0 && lines.len() > 2 && is_name(line) && !is_username(line) {
            parts.push(SecretPart::heading(line));
            continue;
        }
        if SSH_PUBLIC_KEY.is_match(line) {
            parts.push(SecretPart::new(Some("SSH key"), line));
            continue;
        }
        if let Some((label, value)) = labeled(line) {
            parts.push(SecretPart::new(Some(label), value));
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let labels: Vec<_> = words.iter().map(|word| label_for(word)).collect();
        if matches!(words.len(), 2 | 3) && labels.iter().any(Option::is_some) {
            let each = words.iter().zip(labels);
            parts.extend(each.map(|(word, label)| SecretPart::new(label, word)));
            continue;
        }
        let alone = lines.len() > 1 && words.len() == 1;
        parts.push(SecretPart::new(
            alone.then(|| label_for(line)).flatten(),
            line,
        ));
    }
    if parts.is_empty() {
        parts.push(SecretPart::new(None, text));
    }
    parts
}

/// An account's or a company's name: words, no digits, hardly a symbol.
fn is_name(line: &str) -> bool {
    line.starts_with(char::is_alphabetic)
        && line.chars().count() <= 60
        && line
            .chars()
            .all(|c| c.is_alphabetic() || " &.'-/()".contains(c))
}

/// "Label: value" or "label=value". A URL is neither.
fn labeled(line: &str) -> Option<(&str, &str)> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if line
        .split_once("://")
        .is_some_and(|(scheme, _)| !scheme.is_empty() && scheme.chars().all(word))
    {
        return None;
    }
    let (label, value) = line.split_once([':', '='])?;
    let (label, value) = (label.trim_end(), value.trim_start());
    let is_label = label.starts_with(char::is_alphabetic)
        && label.chars().count() <= 30
        && label
            .chars()
            .all(|c| c.is_alphabetic() || c.is_ascii_digit() || " _.-".contains(c));
    (is_label && !value.is_empty()).then_some((label, value))
}

fn label_for(word: &str) -> Option<&'static str> {
    if is_email(word) {
        Some("Email")
    } else if is_username(word) {
        Some("User")
    } else {
        is_credential_value(word).then_some("Password")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Invented values, the most telling cases of credentials.test.ts.
    #[test]
    fn credentials_are_spotted_and_ordinary_messages_left_alone() {
        for text in [
            "admin@company.com MyP@ssw0rd",
            "usuario: ana.perez@empresa.test / Clave2024!",
            "root Tr0ub4dor&3",
            "admin / S3cret!!",
            "contraseña: hola1234",
            "la clave es Sol2024!",
            "password: perro",
            "pwd=Xy7#kq",
            "Contraseña del wifi: Casa2024",
            "the wifi password: Casa2024",
            "AKIAIOSFODNN7EXAMPLE",
            "Pingüino2024!",
            "Nombre123",
            "PASSWORD2026!",
            "hunter2!",
            "P@ssw0rd2026!\n",
            "usa Nombre123# para entrar",
            "try `Tr0ub4dor&3` on staging",
            "db: postgres://app:S3cr3tPw@db.internal:5432/main",
            "luis@Luis-MacBook-Pro app % y la clave es Xk9#vRQ2pLm",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----",
        ] {
            assert!(is_credential(text), "{text}");
        }
        for text in [
            "",
            "hola, ¿cómo estás?",
            "the password is wrong",
            "Necesito resetear mi password: ¿cómo lo hago?",
            "ana@empresa.test, luis@empresa.test",
            "the root cause is the cache",
            "PROJ-1234",
            "v2.10.3-beta",
            "report_v2.pdf",
            "https://github.test/team/slack/pull/62",
            "+593 99 123 4567",
            "Kubernetes",
            "Here is the password: password123",
            "ana@empresa.test\nTr0ub4dor&3",
            "the new iPhone15 is out, McDonald's later?",
            "Great job on Sprint12! See GitHub-Actions for the run",
            "it costs USD$1,500.00 or R$7500.50 in Brazil",
            "call useState<Map2>() or set limit=Max10; in the config",
            "ISO-27001:2022",
            "Averigüe",
            "Ab1!xyz",
            "corre esto en deploy@web-server-2:~/app$ npm run build",
        ] {
            assert!(!is_credential(text), "{text}");
        }
        let public = format!("ssh-ed25519 {} ana@laptop", "AbC4".repeat(16));
        assert!(!is_credential(&public));
        assert_eq!(
            secret_parts(&public),
            [SecretPart::new(Some("SSH key"), &public)]
        );
    }

    #[test]
    fn a_secret_splits_into_what_there_is_to_copy() {
        let text = "Example Group\nAcme Store:\nana@example.test\nSample123!\nhost=db.internal";
        assert_eq!(
            secret_parts(text),
            [
                SecretPart::heading("Example Group"),
                SecretPart::heading("Acme Store"),
                SecretPart::new(Some("Email"), "ana@example.test"),
                SecretPart::new(Some("Password"), "Sample123!"),
                SecretPart::new(Some("host"), "db.internal"),
            ]
        );
        assert_eq!(
            secret_parts("root Tr0ub4dor&3"),
            [
                SecretPart::new(Some("User"), "root"),
                SecretPart::new(Some("Password"), "Tr0ub4dor&3"),
            ]
        );
        for whole in ["MyP@ssw0rd", "postgres://app:S3cr3t@db/main"] {
            assert_eq!(secret_parts(whole), [SecretPart::new(None, whole)]);
        }
    }
}
