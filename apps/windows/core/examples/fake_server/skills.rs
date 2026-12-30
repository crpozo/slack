//! The skills of the invented server. Nothing is read from GitHub: an import makes up the skill
//! of the address, and some of them fail (`privado`, `varias`). `sin-contenido` can't be opened.

use serde_json::{Value, json};
use slack_core::apps::skills::{is_safe_path, parse_frontmatter, to_slug};
use ulid::Ulid;

use super::apps::{App, Call, Reply};
use super::{ME, PEOPLE, text_of, user_id};

const DAY: i64 = 24 * 60 * 60_000;
const COMMIT: &str = "c1c8a8c1471069fb0e188eeaff69b8e8db6564a8";
/// Its contents never come.
const BROKEN: &str = "sin-contenido";

pub struct Skills {
    /// In full: the list says less of them.
    skills: Vec<Value>,
}

impl Skills {
    pub fn new(now: i64) -> Self {
        let mut skills = vec![audit(now)];
        let team = [
            (
                ME,
                "notas-de-version",
                "Redacta las notas de una versión con lo que se fusionó desde la anterior.",
                "Workflow",
                vec![
                    (
                        "scripts/cambios.sh",
                        "#!/bin/sh\ngit log --oneline \"$1\"..HEAD\n",
                    ),
                    ("PLANTILLA.md", "# Versión X\n\n## Nuevo\n\n## Arreglado\n"),
                ],
            ),
            (
                1,
                "revisar-permisos",
                "Revisa los permisos de una pila: comodines, acciones de más y recursos sin \
                 acotar. Úsalo antes de desplegar, o cuando alguien pregunte si un rol puede \
                 hacer menos de lo que hace.",
                "DevOps",
                vec![("REFERENCIA.md", "Lo mínimo que hace falta, y nada más.\n")],
            ),
            (
                3,
                "consultas-lentas",
                "Encuentra las consultas lentas y propone índices.",
                "Data",
                vec![],
            ),
            (
                4,
                "guion-de-powershell",
                "Tiene una línea que PowerShell no puede llevar dentro de una orden.",
                "Backend",
                vec![("ejemplo.ps1", "$texto = @'\nhola\n'@\n")],
            ),
            (
                5,
                BROKEN,
                "No se puede abrir: para ver qué se dice.",
                "Other",
                vec![],
            ),
        ];
        skills.extend(team.map(|(author, slug, about, category, files)| {
            let files = files.into_iter();
            let files = files.map(|(path, content)| json!({ "path": path, "content": content }));
            json!({
                "id": format!("sk_{slug}"),
                "slug": slug,
                "name": slug,
                "description": about,
                "sourceType": "team",
                "category": category,
                "skillMd": skill_md(slug, about),
                "files": files.collect::<Vec<_>>(),
                "authorId": user_id(author),
                "authorName": PEOPLE[author],
                "createdAt": now - 9 * DAY,
                "updatedAt": now - 2 * DAY,
            })
        }));
        Self { skills }
    }

    fn at(&self, id: &str) -> Option<usize> {
        self.skills.iter().position(|it| text_of(it, "id") == id)
    }

    fn list(&self) -> Reply {
        let mut skills: Vec<Value> = self.skills.iter().map(summary).collect();
        skills.sort_by_key(|it| text_of(it, "name").to_owned());
        Reply::ok(json!({ "skills": skills }))
    }

    /// One command, one skill.
    fn taken(&self, slug: &str, id: &str) -> Option<Reply> {
        let same = |it: &&Value| text_of(it, "slug") == slug && text_of(it, "id") != id;
        let other = self.skills.iter().find(same)?;
        let name = text_of(other, "name");
        let says = format!("A skill named {slug} is already in the catalog ({name}).");
        Some(Reply::refused(409, &says))
    }

    fn put(&mut self, skill: Value) {
        match self.at(text_of(&skill, "id")) {
            Some(at) => self.skills[at] = skill,
            None => self.skills.push(skill),
        }
    }

    fn save(&mut self, call: &Call) -> Reply {
        let written = text_of(call.body, "skillMd");
        let front = parse_frontmatter(written).unwrap_or_default();
        let said = |key: &str| {
            let said = front.get(key).unwrap_or_else(|| text_of(call.body, key));
            said.to_owned()
        };
        let (slug, description) = (to_slug(&said("name")), said("description"));
        if slug.is_empty() {
            return Reply::refused(400, "name: use letters or numbers");
        }
        if description.is_empty() {
            let says = "description: say what the skill does and when to use it";
            return Reply::refused(400, says);
        }
        let files = call.body["files"].as_array().cloned().unwrap_or_default();
        if !files.iter().all(|file| is_safe_path(text_of(file, "path"))) {
            return Reply::refused(400, "files: not a safe relative file path");
        }
        let id = match text_of(call.body, "id") {
            "" => format!("sk_{}", Ulid::new()),
            id => id.to_owned(),
        };
        if let Some(refused) = self.taken(&slug, &id) {
            return refused;
        }
        let was = self.at(&id).map(|at| self.skills[at].clone());
        let body = match written.trim().is_empty() {
            true => skill_md(&slug, &description),
            false if front.data.is_empty() => {
                format!("---\nname: {slug}\ndescription: {description}\n---\n\n{written}")
            }
            false => written.to_owned(),
        };
        let mut skill = json!({ "id": id, "slug": slug, "name": slug, "description": description,
            "sourceType": "team", "category": call.body["category"], "skillMd": body,
            "files": files, "authorId": user_id(ME), "authorName": PEOPLE[ME],
            "createdAt": call.now, "updatedAt": call.now });
        // Whoever wrote it still did.
        for key in ["authorId", "authorName", "createdAt"] {
            if let Some(was) = &was {
                skill[key] = was[key].clone();
            }
        }
        self.put(skill.clone());
        Reply::ok(json!({ "skill": skill }))
    }

    fn import(&mut self, call: &Call) -> Reply {
        let address = text_of(call.body, "repoUrl").trim_end_matches('/');
        let Some(place) = address.strip_prefix("https://github.com/") else {
            let says = "repoUrl: a GitHub repository URL, e.g. https://github.com/owner/repo";
            return Reply::refused(400, says);
        };
        if place.contains("privado") {
            let says = "That repository or folder doesn't exist on GitHub, or it's private.";
            return Reply::refused(404, says);
        }
        if place.contains("varias") {
            let says = "This repository has 3 skills (skills/uno, skills/dos, skills/tres). Paste \
                        the URL of one's folder.";
            return Reply::refused(422, says);
        }
        let parts: Vec<&str> = place.split('/').collect();
        let (repo, branch, folder) = match parts.as_slice() {
            [owner, repo] => (format!("{owner}/{repo}"), None, String::new()),
            [owner, repo, "tree", branch, folder @ ..] => {
                (format!("{owner}/{repo}"), Some(*branch), folder.join("/"))
            }
            _ => return Reply::refused(400, "repoUrl: a GitHub repository URL"),
        };
        let slug = to_slug(parts.last().unwrap_or(&"skill"));
        let id = format!("gh_{}", to_slug(&format!("{repo} {folder}")));
        let was = self.at(&id).map(|at| self.skills[at].clone());
        let known = was.as_ref().filter(|_| call.body["category"].is_null());
        let category = match known {
            Some(was) => was["category"].clone(),
            None => call.body["category"].as_str().unwrap_or("Workflow").into(),
        };
        let about = format!("Un skill de {repo}, como si se hubiera leído de GitHub.");
        let files = json!([{ "path": "LICENSE", "content": "Una licencia inventada.\n" }]);
        let mut skill = json!({ "id": id, "slug": slug, "name": slug, "description": about,
            "sourceType": "github", "category": category, "skillMd": skill_md(&slug, &about),
            "files": files, "repoUrl": format!("https://github.com/{repo}"), "repoPath": folder,
            "repoCommit": COMMIT, "syncedAt": call.now, "authorId": user_id(ME),
            "authorName": PEOPLE[ME], "createdAt": call.now, "updatedAt": call.now });
        if let Some(branch) = branch.filter(|branch| *branch != "HEAD") {
            skill["repoRef"] = branch.into();
        }
        // What it says is only made up the first time.
        if let Some(was) = &was {
            for key in ["skillMd", "files", "description", "authorId", "authorName"] {
                skill[key] = was[key].clone();
            }
        }
        if call.body["preview"] == true {
            let skipped = json!(["logo.png"]);
            return Reply::ok(
                json!({ "skill": skill, "skipped": skipped, "exists": was.is_some() }),
            );
        }
        if let Some(refused) = self.taken(&slug, &id) {
            return refused;
        }
        self.put(skill.clone());
        Reply::ok(json!({ "skill": skill, "skipped": [] }))
    }

    fn delete(&mut self, id: &str) -> Reply {
        match self.at(id) {
            Some(at) => {
                self.skills.remove(at);
                Reply::ok(json!({ "deleted": id }))
            }
            None => missing(),
        }
    }
}

impl App for Skills {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["skills", path @ ..] = call.path else {
            return None;
        };
        Some(match (call.method, path) {
            ("GET", []) => self.list(),
            ("POST", []) => self.save(call),
            ("POST", ["import-github"]) => self.import(call),
            ("POST", ["generate"]) => generate(call),
            ("GET", [id, ..]) => match self.at(id) {
                Some(at) if text_of(&self.skills[at], "slug") != BROKEN => match path {
                    [_] => Reply::ok(json!({ "skill": self.skills[at] })),
                    // This server only says JSON: what is saved isn't a real .zip.
                    _ => Reply::ok(json!("un .zip de mentira")),
                },
                _ => missing(),
            },
            ("DELETE", [id]) => self.delete(id),
            _ => return None,
        })
    }
}

fn missing() -> Reply {
    Reply::refused(404, "Skill not found")
}

fn generate(call: &Call) -> Reply {
    let idea = text_of(call.body, "prompt");
    if idea.contains("imposible") {
        return Reply::refused(502, "The skill couldn't be generated right now. Try again.");
    }
    let words: Vec<&str> = idea.split_whitespace().take(5).collect();
    let slug = to_slug(&words.join(" "));
    Reply::ok(json!({ "name": slug, "description": idea, "skillMd": skill_md(&slug, idea) }))
}

/// As the list has it: without what it says, and its files with their sizes.
fn summary(skill: &Value) -> Value {
    let mut summary = skill.clone();
    let files = skill["files"].as_array().into_iter().flatten();
    let files =
        files.map(|file| json!({ "path": file["path"], "size": text_of(file, "content").len() }));
    summary["files"] = files.collect();
    if let Some(fields) = summary.as_object_mut() {
        fields.remove("skillMd");
    }
    summary
}

fn skill_md(slug: &str, about: &str) -> String {
    format!(
        "---\nname: {slug}\ndescription: {about}\n---\n\n# {slug}\n\n{about}\n\n\
         ## Pasos\n\n1. Lee lo que haya cambiado.\n2. Anota lo que **importa** y por qué.\n\
         3. Comprueba con `git status` que no queda nada fuera.\n\n\
         ## Qué entregar\n\n- Una lista corta.\n- Lo que no se pudo comprobar, dicho.\n\n\
         ```sh\ngit diff --stat\n```\n"
    )
}

/// The one the catalog starts with: GitHub's, of nobody of the team's, and with many files.
fn audit(now: i64) -> Value {
    let about = "Orientación de seguridad y revisión de vulnerabilidades para código, APIs y \
                 servicios. Úsalo para dudas de seguridad, auditorías y pruebas.";
    let chapter = |n: usize| {
        let line = format!("{n}. Una comprobación inventada, con texto para que ocupe.\n");
        json!({ "path": format!("capitulos/{n:02}-comprobaciones.md"),
            "content": format!("# Capítulo {n}\n\n{}", line.repeat(20 * n)) })
    };
    let files: Vec<Value> = (1..=30).map(chapter).collect();
    json!({
        "id": "gh_auditoria",
        "slug": "auditoria-de-seguridad",
        "name": "auditoria-de-seguridad",
        "description": about,
        "sourceType": "github",
        "category": "Security",
        "repoUrl": "https://github.com/ejemplo/auditoria",
        "repoPath": "skills/auditoria-de-seguridad",
        "repoCommit": COMMIT,
        "skillMd": skill_md("auditoria-de-seguridad", about),
        "files": files,
        "authorId": "system",
        "authorName": "Catálogo inicial",
        "createdAt": now - 40 * DAY,
        "updatedAt": now - 40 * DAY,
    })
}
