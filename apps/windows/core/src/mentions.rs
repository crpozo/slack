//! Writing `@someone`, by the web's rules (`apps/web/src/lib/mentions.ts`): a mention is plain
//! text, `@` and the person's name without spaces, in lower case.

use crate::api::normalize_for_search;
use crate::model::UserProfile;

const SHOWN: usize = 6;
const MAX_HANDLE: usize = 64;

fn in_handle(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '_' | '-')
}

pub fn handle_of(name: &str) -> String {
    name.split_whitespace().collect::<String>().to_lowercase()
}

/// The mention being written at `caret` (in bytes): where its `@` is and what follows it.
/// `None` in an email address, a word, or after a space.
pub fn query_at(text: &str, caret: usize) -> Option<(usize, &str)> {
    let before = text.get(..caret)?;
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    let previous = before[..at].chars().next_back();
    let written = query.chars().all(in_handle) && query.chars().count() <= MAX_HANDLE;
    let starts = previous.is_none_or(|c| !in_handle(c) && c != '@');
    (written && starts).then_some((at, query))
}

/// Who to suggest: the names that start like it, then the ones that have it inside.
pub fn candidates(people: Vec<UserProfile>, query: &str) -> Vec<UserProfile> {
    let query = normalize_for_search(query);
    let mut found: Vec<(bool, String, UserProfile)> = people
        .into_iter()
        .filter_map(|person| {
            let name = normalize_for_search(&person.display_name);
            let local = person.email.split('@').next().unwrap_or_default();
            let whole = [
                normalize_for_search(&handle_of(&name)),
                local.to_lowercase(),
            ];
            let mut words = name
                .split_whitespace()
                .chain(whole.iter().map(String::as_str));
            let starts = words.any(|word| word.starts_with(&query)) || name.starts_with(&query);
            let inside = whole.iter().any(|it| it.contains(&query));
            (starts || inside).then_some((!starts, name, person))
        })
        .collect();
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    found.truncate(SHOWN);
    found.into_iter().map(|(_, _, person)| person).collect()
}

/// The text with the mention at `start..caret` written, and where the caret goes.
pub fn insert(text: &str, start: usize, caret: usize, name: &str) -> (String, usize) {
    let written = format!("{}@{} ", &text[..start], handle_of(name));
    let rest = &text[caret..];
    let end = written.len();
    (written + rest.strip_prefix(' ').unwrap_or(rest), end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, email: &str) -> UserProfile {
        UserProfile {
            user_id: name.into(),
            email: email.into(),
            display_name: name.into(),
            role: Default::default(),
        }
    }

    #[test]
    fn a_mention_is_only_one_where_it_can_be() {
        let at = |text: &str| query_at(text, text.len()).map(|(start, q)| (start, q.to_owned()));
        assert_eq!(at("@"), Some((0, String::new())));
        assert_eq!(at("hola @nú"), Some((5, "nú".into())));
        assert_eq!(at("(@ana"), Some((1, "ana".into())));
        assert_eq!(at("yo@empresa"), None);
        assert_eq!(at("@ana y"), None);
        assert_eq!(query_at("ñ@", 1), None);
    }

    #[test]
    fn people_are_suggested_without_accents_and_the_nearest_first() {
        let all = vec![
            person("Mariana Paz", "mp@example.test"),
            person("Ana Núñez", "ana.nunez@example.test"),
            person("Luis", "luis@example.test"),
        ];
        let names = |q: &str| -> Vec<String> {
            let found = candidates(all.clone(), q);
            found.into_iter().map(|p| p.display_name).collect()
        };
        assert_eq!(names("ana"), ["Ana Núñez", "Mariana Paz"]);
        assert_eq!(names("nun"), ["Ana Núñez"]);
        assert_eq!(names("zzz"), Vec::<String>::new());
        assert_eq!(
            insert("hola @nu qué tal", 5, 8, "Ana Núñez"),
            ("hola @ananúñez qué tal".into(), 17)
        );
    }
}
