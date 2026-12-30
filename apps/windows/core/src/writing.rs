//! What is written in the composer before it is a message: `/commands`, passwords for the
//! Vault, and Markdown. The rules of the web's commands.ts, credentials.ts, vault.ts (shared)
//! and markdown.ts.

use std::sync::LazyLock;

use regex::Regex;
use zeroize::Zeroizing;

use crate::api::normalize_for_search;
use crate::credentials::{is_token, secret_parts};

// --- Commands ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Secret,
    Shrug,
    Clear,
    Ventas,
}

impl Command {
    pub const ALL: [Self; 4] = [Self::Secret, Self::Shrug, Self::Clear, Self::Ventas];

    /// Without the slash.
    pub fn name(self) -> &'static str {
        match self {
            Self::Secret => "secret",
            Self::Shrug => "shrug",
            Self::Clear => "clear",
            Self::Ventas => "ventas",
        }
    }

    pub fn usage(self) -> &'static str {
        match self {
            Self::Secret => "[title] [password]",
            Self::Shrug => "[text]",
            Self::Clear => "",
            Self::Ventas => "[acción] [cliente]",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Secret => "Save a password to the Vault and share it here",
            Self::Shrug => "Add ¯\\_(ツ)_/¯ to your message",
            Self::Clear => "Clear what you've typed",
            Self::Ventas => {
                "Asistente de ventas: pronóstico, cliente, preparar, seguimiento, estrategia, demo"
            }
        }
    }
}

/// The commands that fit what is being written: none once it has a space, or if it isn't one.
pub fn commands_for(text: &str) -> Vec<Command> {
    let Some(name) = text.strip_prefix('/') else {
        return Vec::new();
    };
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Vec::new();
    }
    let name = name.to_ascii_lowercase();
    let fits = |command: &Command| command.name().starts_with(&name);
    Command::ALL.into_iter().filter(fits).collect()
}

/// The command a text starts with, and what comes after it.
pub fn command_of(text: &str) -> Option<(Command, &str)> {
    let text = text.trim_start().strip_prefix('/')?;
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let is = |command: &Command| command.name().eq_ignore_ascii_case(name);
    let command = Command::ALL.into_iter().find(is)?;
    Some((command, rest.trim_start()))
}

/// Where `/ventas <words>` goes: a section, an action on an account, or the account.
pub fn sales_path(rest: &str) -> String {
    const TABS: [(&str, &str); 8] = [
        ("panel", "panel"),
        ("cuentas", "cuentas"),
        ("clientes", "cuentas"),
        ("pronostico", "pronostico"),
        ("liderazgo", "liderazgo"),
        ("prospeccion", "prospeccion"),
        ("respuestas", "conocimiento"),
        ("demo", "demo"),
    ];
    const ACTIONS: [&str; 6] = [
        "cuenta",
        "cliente",
        "preparar",
        "seguimiento",
        "estrategia",
        "senales",
    ];
    let words: Vec<&str> = rest.split_whitespace().collect();
    let Some(first) = words.first().map(|word| normalize_for_search(word)) else {
        return "/app/sales".into();
    };
    if let Some((_, tab)) = TABS.iter().find(|(word, _)| *word == first) {
        return format!("/app/sales?tab={tab}");
    }
    let action = ACTIONS.contains(&first.as_str()) && words.len() > 1;
    let account = words[usize::from(action)..].join(" ");
    let mut path = reqwest::Url::parse("x:/app/sales").map_or_else(
        |_| "/app/sales".to_owned(),
        |mut url| {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("tab", "cuentas")
                .append_pair("q", &account);
            if action && !matches!(first.as_str(), "cuenta" | "cliente") {
                query.append_pair("do", &first);
            }
            drop(query);
            format!("/app/sales?{}", url.query().unwrap_or_default())
        },
    );
    path.shrink_to_fit();
    path
}

// --- Passwords for the Vault ---------------------------------------------------------------

const MAX_NAME: usize = 100;
const MAX_USER: usize = 200;

/// What follows `/secret`.
#[derive(PartialEq)]
pub enum SecretCommand {
    /// Nothing: the next message is a secret.
    Mode,
    /// A title and a password: to the Vault, with a card here.
    Vault(VaultDraft),
    /// A title without a password.
    Incomplete,
}

#[derive(PartialEq)]
pub struct VaultDraft {
    pub name: String,
    pub username: Option<String>,
    pub password: Zeroizing<String>,
}

/// The password is the last word, and the title all before it.
pub fn secret_command(rest: &str) -> SecretCommand {
    let rest = rest.trim();
    if rest.is_empty() {
        return SecretCommand::Mode;
    }
    let Some(cut) = rest.rfind(char::is_whitespace) else {
        return SecretCommand::Incomplete;
    };
    let name: String = unwrap(rest[..cut].trim()).chars().take(MAX_NAME).collect();
    let password = unwrap(rest[cut..].trim());
    match name.is_empty() || password.is_empty() {
        true => SecretCommand::Incomplete,
        false => SecretCommand::Vault(VaultDraft {
            name,
            username: None,
            password: Zeroizing::new(password.to_owned()),
        }),
    }
}

/// `"title"`, `'title'` or `[title]` → `title`.
fn unwrap(text: &str) -> &str {
    let inside = [('"', '"'), ('\'', '\''), ('[', ']')]
        .into_iter()
        .find_map(|(open, close)| text.strip_prefix(open)?.strip_suffix(close));
    inside
        .map(str::trim)
        .filter(|it| !it.is_empty())
        .unwrap_or(text)
}

/// What a secret message would be in the Vault: the password, whose it is and a name.
/// `None`: no value is clearly the password.
pub fn vault_draft(text: &str, otherwise: &str) -> Option<VaultDraft> {
    static PASSWORD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)pass|contrase|clave|pwd|secret|token|key|pin\b").expect("a constant")
    });
    static USER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:email|e-mail|correo|mail|user|usuario|username|login|cuenta|account)$")
            .expect("a constant")
    });
    let parts = secret_parts(text);
    let values: Vec<_> = parts.iter().filter(|part| !part.heading).collect();
    let labelled = |of: &Regex| {
        let found = values.iter().filter(|part| {
            let label = part.label.as_deref();
            label.is_some_and(|label| of.is_match(label))
        });
        found.map(|part| part.value.as_str()).collect::<Vec<_>>()
    };
    let password = match (labelled(&PASSWORD).as_slice(), values.as_slice()) {
        ([one], _) => *one,
        ([], [one]) if is_token(text) => one.value.trim(),
        _ => return None,
    };
    let username = labelled(&USER).first().map(|user| (*user).to_owned());
    let heading = parts.iter().find(|part| part.heading);
    let name = heading
        .map(|part| part.value.as_str())
        .or(username.as_deref())
        .unwrap_or(otherwise);
    Some(VaultDraft {
        name: name.chars().take(MAX_NAME).collect(),
        username: username
            .as_deref()
            .map(|user| user.chars().take(MAX_USER).collect()),
        password: Zeroizing::new(password.to_owned()),
    })
}

// --- Markdown --------------------------------------------------------------------------------

/// Whether a text has more Markdown than what a chat message usually does: a heading, a table,
/// a quote, a rule, a link with a name, or a list of two.
pub fn looks_like_markdown(text: &str) -> bool {
    static LINE: LazyLock<[Regex; 4]> = LazyLock::new(|| {
        [
            r"^\s{0,3}#{1,6}\s+\S",
            r"^\s{0,3}(?:-(?:\s*-){2,}|_(?:\s*_){2,}|\*(?:\s*\*){2,})\s*$",
            r"^\s*(?:[-*+•●◦▪‣–]|\d{1,9}[.)])\s+\S",
            r"^\s{0,3}\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)+\|?\s*$",
        ]
        .map(|rule| Regex::new(rule).expect("a constant"))
    });
    static INSIDE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\[[^\]\n]{1,200}\]\(https?://[^\s)]+\)|~~\S[^~\n]*~~").expect("a constant")
    });
    let [heading, rule, item, delimiter] = &*LINE;
    let lines: Vec<&str> = text.lines().collect();
    let (mut items, mut in_code) = (0, false);
    for (ix, line) in lines.iter().enumerate() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let table = || {
            let next = lines.get(ix + 1);
            line.contains('|') && next.is_some_and(|next| delimiter.is_match(next))
        };
        let quote = || line.trim_start().starts_with('>') && line.trim().len() > 1;
        if heading.is_match(line) || table() || quote() {
            return true;
        }
        if rule.is_match(line) {
            // A lone "---" is a message like any other.
            if lines.len() > 2 {
                return true;
            }
        } else if item.is_match(line) {
            items += 1;
            if items >= 2 {
                return true;
            }
        }
    }
    INSIDE.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_offered_until_it_is_chosen() {
        let names = |text| commands_for(text).into_iter().map(Command::name).collect();
        let all: Vec<&str> = names("/");
        assert_eq!(all, ["secret", "shrug", "clear", "ventas"]);
        let some: Vec<&str> = names("/S");
        assert_eq!(some, ["secret", "shrug"]);
        for text in ["/secret hola", "hola /secret", "/x", ""] {
            assert!(commands_for(text).is_empty(), "{text}");
        }
        assert_eq!(command_of("/shrug  va"), Some((Command::Shrug, "va")));
        assert_eq!(command_of("/clear"), Some((Command::Clear, "")));
        assert_eq!(command_of("/nada x"), None);
    }

    #[test]
    fn sales_goes_where_the_words_say() {
        assert_eq!(sales_path(""), "/app/sales");
        assert_eq!(sales_path("Pronóstico"), "/app/sales?tab=pronostico");
        assert_eq!(
            sales_path("preparar Farmacias Andina"),
            "/app/sales?tab=cuentas&q=Farmacias+Andina&do=preparar"
        );
        assert_eq!(
            sales_path("cliente Andina"),
            "/app/sales?tab=cuentas&q=Andina"
        );
        assert_eq!(sales_path("Andina"), "/app/sales?tab=cuentas&q=Andina");
    }

    #[test]
    fn a_secret_has_a_title_and_a_password() {
        assert!(secret_command(" ") == SecretCommand::Mode);
        assert!(secret_command("AWS") == SecretCommand::Incomplete);
        let SecretCommand::Vault(draft) = secret_command("\"AWS prod\" inventada-1") else {
            panic!("it is complete");
        };
        assert_eq!(
            (draft.name.as_str(), draft.password.as_str()),
            ("AWS prod", "inventada-1")
        );
        let text = "Hosting\nusuario: ana\ncontraseña: inventada-2";
        let draft = vault_draft(text, "otro").unwrap();
        assert_eq!(draft.password.as_str(), "inventada-2");
        assert_eq!(draft.username.as_deref(), Some("ana"));
        assert!(vault_draft("nos vemos mañana", "otro").is_none());
    }

    #[test]
    fn markdown_is_more_than_a_line_with_a_dash() {
        for text in [
            "# Plan",
            "1. uno\n2. dos",
            "a | b\n--- | ---\n1 | 2",
            "> cita",
            "ver [el doc](https://example.com)",
            "uno\n---\ndos",
        ] {
            assert!(looks_like_markdown(text), "{text}");
        }
        for text in [
            "- uno",
            "#general",
            "---",
            "hola **a todos**",
            "```\n# no\n```",
        ] {
            assert!(!looks_like_markdown(text), "{text}");
        }
    }
}
