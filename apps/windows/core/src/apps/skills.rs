//! AI Skills (packages/shared/src/skills.ts): the team's catalog of Claude Code skills. A skill
//! is a folder with a `SKILL.md`, whose frontmatter names and describes it, and the files that
//! one mentions. Claude Code loads it from `.claude/skills/<slug>`, of a project or of the
//! person; [`install`] puts it in the person's.

use std::collections::HashMap;
use std::fs::{self, File as NewFile};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{Api, ApiError, normalize_for_search};
use crate::files;
use crate::model::readable;

pub const SKILL_MD: &str = "SKILL.md";
/// Claude Code's own limits.
pub const MAX_SLUG: usize = 64;
pub const MAX_DESCRIPTION: usize = 1024;
pub const MAX_SKILL_MD_BYTES: usize = 150_000;
pub const MAX_FILE_BYTES: usize = 380_000;
/// The server doesn't write one from less.
pub const MIN_IDEA: usize = 10;
/// What is installed: the catalog's own limits (120 files, 2.5 MB), with room for `SKILL.md`
/// and for the licence an import brings along.
const MAX_INSTALLED_FILES: usize = 122;
const MAX_INSTALLED_BYTES: usize = 2_800_000;

// --- What a skill is ---------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub enum Category {
    Security,
    Backend,
    Frontend,
    Workflow,
    DevOps,
    Data,
    #[default]
    #[serde(other)]
    Other,
}

impl Category {
    pub const ALL: [Self; 7] = [
        Self::Security,
        Self::Backend,
        Self::Frontend,
        Self::Workflow,
        Self::DevOps,
        Self::Data,
        Self::Other,
    ];

    /// As the server writes it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Security => "Security",
            Self::Backend => "Backend",
            Self::Frontend => "Frontend",
            Self::Workflow => "Workflow",
            Self::DevOps => "DevOps",
            Self::Data => "Data",
            Self::Other => "Other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Security => "Seguridad",
            Self::Backend => "Backend",
            Self::Frontend => "Frontend",
            Self::Workflow => "Flujo de trabajo",
            Self::DevOps => "DevOps",
            Self::Data => "Datos",
            Self::Other => "Otros",
        }
    }

    pub fn of(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|category| category.id() == id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Team,
    Github,
}

/// Everything of a skill but its files.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    pub id: String,
    /// Its folder, and how it is called: `/security-audit`.
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub source_type: Source,
    #[serde(default)]
    pub category: Category,
    /// Of GitHub's: `https://github.com/<owner>/<repo>`, the skill's folder in it (nothing at
    /// its root), the branch it was read from (nothing if it is the main one) and the commit.
    #[serde(default)]
    pub repo_url: Option<String>,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub repo_ref: Option<String>,
    #[serde(default)]
    pub repo_commit: Option<String>,
    #[serde(default)]
    pub author_id: String,
    #[serde(default)]
    pub author_name: String,
}

fn given(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.is_empty())
}

impl About {
    /// The address of its repository, if it came from one.
    pub fn repo(&self) -> Option<&str> {
        given(&self.repo_url).filter(|_| self.source_type == Source::Github)
    }

    /// Its repository is GitHub's, and what its owner called the branch and the folder can go
    /// in a command that someone else will run: nothing that ends a string or an argument in
    /// bash, PowerShell or git, and no way out of the clone. The team's skills have neither.
    fn can_be_cloned(&self) -> bool {
        let safe = |name: Option<&str>| {
            let name = name.unwrap_or_default();
            let fine = |c: char| c.is_alphanumeric() || " ._/@+#&(),-".contains(c);
            name.chars().all(fine) && name.split('/').all(|part| part != "..")
        };
        self.repo().is_none_or(|repo| {
            is_plain(repo)
                && repo.starts_with("https://github.com/")
                && safe(given(&self.repo_ref))
                && safe(given(&self.repo_path))
        })
    }

    /// Where to read it again: the same folder of the same branch.
    pub fn sync_address(&self) -> Option<String> {
        let repo = self.repo()?;
        Some(match (given(&self.repo_ref), given(&self.repo_path)) {
            (None, None) => repo.to_owned(),
            (Some(branch), None) => format!("{repo}/tree/{branch}"),
            (branch, Some(path)) => format!("{repo}/tree/{}/{path}", branch.unwrap_or("HEAD")),
        })
    }

    /// The start of the commit it was read at, as git shows it.
    pub fn commit(&self) -> String {
        let commit = given(&self.repo_commit).unwrap_or_default();
        commit.chars().take(7).collect()
    }

    /// Whoever added it may change it and remove it, and the admins.
    pub fn can_change(&self, me: &str, admin: bool) -> bool {
        admin || self.author_id == me
    }
}

/// `owner/repo`
pub fn repo_label(url: &str) -> &str {
    url.strip_prefix("https://github.com/").unwrap_or(url)
}

/// A file of a skill besides its `SKILL.md`, as the catalog lists it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FileInfo {
    pub path: String,
    #[serde(default)]
    pub size: u64,
}

/// A skill in the catalog, without its contents.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Summary {
    #[serde(flatten)]
    pub about: About,
    #[serde(default, deserialize_with = "readable")]
    pub files: Vec<FileInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct File {
    /// Inside the skill's folder, with `/`.
    pub path: String,
    pub content: String,
}

/// A skill in full.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    #[serde(flatten)]
    pub about: About,
    pub skill_md: String,
    #[serde(default)]
    pub files: Vec<File>,
}

impl Skill {
    /// Everything that goes in its folder: the path and what it says, `SKILL.md` first.
    pub fn bundle(&self) -> Vec<(&str, &str)> {
        let files = self.files.iter();
        std::iter::once((SKILL_MD, self.skill_md.as_str()))
            .chain(files.map(|file| (file.path.as_str(), file.content.as_str())))
            .collect()
    }

    fn summary(&self) -> Summary {
        let files = self.files.iter().map(|file| FileInfo {
            path: file.path.clone(),
            size: file.content.len() as u64,
        });
        Summary {
            about: self.about.clone(),
            files: files.collect(),
        }
    }
}

/// What there is, by name, with the contents of the ones that have been opened.
#[derive(Debug, Default)]
pub struct Catalog {
    pub skills: Vec<Summary>,
    opened: HashMap<String, Arc<Skill>>,
}

impl Catalog {
    pub fn about(&self, id: &str) -> Option<&About> {
        let found = self.skills.iter().find(|skill| skill.about.id == id);
        found.map(|skill| &skill.about)
    }

    pub fn opened(&self, id: &str) -> Option<&Arc<Skill>> {
        self.opened.get(id)
    }

    /// The contents of one that is already in the list.
    pub fn keep(&mut self, skill: Arc<Skill>) {
        self.opened.insert(skill.about.id.clone(), skill);
    }

    /// One that was saved, imported or synced.
    pub fn put(&mut self, skill: Skill) {
        self.skills.retain(|it| it.about.id != skill.about.id);
        self.skills.push(skill.summary());
        self.skills
            .sort_by_cached_key(|it| normalize_for_search(&it.about.name));
        self.keep(Arc::new(skill));
    }

    pub fn remove(&mut self, id: &str) {
        self.skills.retain(|it| it.about.id != id);
        self.opened.remove(id);
    }
}

// --- Finding one -------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Team,
    Github,
    Security,
    Development,
}

impl Filter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Team,
        Self::Github,
        Self::Security,
        Self::Development,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "Todas",
            Self::Team => "Equipo MindfulTech",
            Self::Github => "GitHub / Oficial",
            Self::Security => "Seguridad",
            Self::Development => "Desarrollo",
        }
    }

    fn takes(self, about: &About) -> bool {
        match self {
            Self::All => true,
            Self::Team => about.source_type == Source::Team,
            Self::Github => about.source_type == Source::Github,
            Self::Security => about.category == Category::Security,
            Self::Development => matches!(
                about.category,
                Category::Backend | Category::Frontend | Category::DevOps | Category::Data
            ),
        }
    }
}

/// The ones with every word of `query` in their name, command or description.
pub fn find<'a>(skills: &'a [Summary], query: &str, filter: Filter) -> Vec<&'a Summary> {
    let query = normalize_for_search(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    let matches = |skill: &&Summary| {
        let about = &skill.about;
        let all = format!("{} {} {}", about.name, about.slug, about.description);
        let all = normalize_for_search(&all);
        filter.takes(about) && words.iter().all(|word| all.contains(word))
    };
    skills.iter().filter(matches).collect()
}

// --- Recommended -------------------------------------------------------------------------

/// A well-known public skill. Importing it reads its last version from GitHub.
#[derive(Debug, PartialEq, Eq)]
pub struct Recommended {
    /// Its folder there, and its slug once it is here.
    pub slug: &'static str,
    pub about: &'static str,
    pub category: Category,
    repo: &'static str,
}

const ANTHROPIC: &str = "anthropics/skills";
const SUPERPOWERS: &str = "obra/superpowers";

impl Recommended {
    pub fn address(&self) -> String {
        let Self { repo, slug, .. } = self;
        format!("https://github.com/{repo}/tree/main/skills/{slug}")
    }

    pub fn by(&self) -> &'static str {
        match self.repo {
            ANTHROPIC => "Anthropic · oficial",
            repo => repo,
        }
    }
}

const fn anthropic(slug: &'static str, category: Category, about: &'static str) -> Recommended {
    Recommended {
        slug,
        about,
        category,
        repo: ANTHROPIC,
    }
}

const fn superpowers(slug: &'static str, about: &'static str) -> Recommended {
    Recommended {
        slug,
        about,
        category: Category::Workflow,
        repo: SUPERPOWERS,
    }
}

/// The list of apps/web/src/lib/recommendedSkills.ts.
pub const RECOMMENDED: &[Recommended] = &[
    anthropic(
        "claude-api",
        Category::Backend,
        "Para construir agentes de IA: uso de herramientas, flujos definidos, Managed Agents y \
         computer use (operar sistemas como una persona).",
    ),
    anthropic(
        "skill-creator",
        Category::Workflow,
        "Crea, mejora y evalúa skills nuevas paso a paso.",
    ),
    anthropic(
        "frontend-design",
        Category::Frontend,
        "Interfaces con diseño cuidado, lejos del aspecto genérico de IA.",
    ),
    anthropic(
        "webapp-testing",
        Category::Frontend,
        "Prueba apps web locales con Playwright: flujos, capturas y logs.",
    ),
    anthropic(
        "mcp-builder",
        Category::Backend,
        "Guía para construir servidores MCP de calidad (herramientas para agentes).",
    ),
    anthropic(
        "pdf",
        Category::Data,
        "Lee, extrae tablas, une, divide y crea PDF; rellena formularios.",
    ),
    anthropic(
        "doc-coauthoring",
        Category::Workflow,
        "Flujo para escribir documentos y specs en conjunto, por etapas.",
    ),
    superpowers(
        "test-driven-development",
        "TDD estricto: la prueba que falla primero, luego el código mínimo.",
    ),
    superpowers(
        "systematic-debugging",
        "Depuración por causa raíz en fases, antes de tocar una sola línea.",
    ),
    superpowers(
        "brainstorming",
        "Convierte una idea vaga en un diseño acordado antes de programar.",
    ),
    superpowers(
        "writing-plans",
        "Planes de implementación en tareas pequeñas y verificables.",
    ),
    superpowers(
        "executing-plans",
        "Ejecuta un plan por lotes, con puntos de revisión.",
    ),
    superpowers(
        "verification-before-completion",
        "No dar nada por terminado sin evidencia: correr y comprobar antes de afirmar.",
    ),
    superpowers(
        "requesting-code-review",
        "Pide una revisión de código con el contexto correcto antes de fusionar.",
    ),
    superpowers(
        "using-git-worktrees",
        "Trabajo aislado por rama con git worktrees.",
    ),
    superpowers(
        "subagent-driven-development",
        "Un subagente por tarea, con revisión entre tareas.",
    ),
    superpowers(
        "dispatching-parallel-agents",
        "Reparte problemas independientes entre agentes en paralelo.",
    ),
    superpowers(
        "receiving-code-review",
        "Cómo responder a una revisión: verificar antes de aceptar o discutir.",
    ),
    superpowers(
        "finishing-a-development-branch",
        "Cierra una rama: pruebas, opciones de merge o PR, y limpieza.",
    ),
    superpowers(
        "writing-skills",
        "Escribe skills probándolas primero, como si fuera TDD.",
    ),
];

/// The recommended ones that aren't in the catalog.
pub fn missing(have: &[Summary]) -> Vec<&'static Recommended> {
    let here = |slug: &str| have.iter().any(|skill| skill.about.slug == slug);
    RECOMMENDED.iter().filter(|it| !here(it.slug)).collect()
}

// --- SKILL.md ----------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frontmatter {
    /// Its keys, in their order. Of a nested one, its text as it is.
    pub data: Vec<(String, String)>,
    /// The Markdown under it.
    pub body: String,
}

impl Frontmatter {
    /// `None` for an empty one too.
    pub fn get(&self, key: &str) -> Option<&str> {
        let found = self.data.iter().find(|(name, _)| name == key);
        found
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }
}

/// The YAML a `SKILL.md` begins with, as far as skills use it: `key: value`, with or without
/// quotes, and the blocks of `>` and `|`. `None` if it has none.
pub fn parse_frontmatter(skill_md: &str) -> Option<Frontmatter> {
    let text = skill_md.strip_prefix('\u{feff}').unwrap_or(skill_md);
    let text = text.replace("\r\n", "\n");
    if !text.starts_with("---\n") {
        return None;
    }
    // From the end of the first line: the one that closes it may be the next.
    let end = 3 + text[3..].find("\n---")?;
    let after = &text[end + 4..];
    let body = after.split_once('\n').map_or("", |(_, body)| body);

    let mut data: Vec<(String, String)> = Vec::new();
    let mut lines = text.get(4..end).unwrap_or_default().split('\n').peekable();
    while let Some(line) = lines.next() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let named = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        if key.is_empty() || !key.chars().all(named) {
            continue;
        }
        let rest = rest.trim_start();
        let mut block = Vec::new();
        while let Some(more) = lines.next_if(|line| line.starts_with(char::is_whitespace)) {
            block.push(more.trim());
        }
        let value = match rest {
            ">" | ">-" | ">+" => block.join(" ").trim().to_owned(),
            "|" | "|-" | "|+" => block.join("\n").trim().to_owned(),
            "" if !block.is_empty() => block.join("\n"),
            _ => {
                block.insert(0, rest);
                unquote(&block.join(" "))
            }
        };
        match data.iter_mut().find(|(name, _)| name == key) {
            Some((_, old)) => *old = value,
            None => data.push((key.to_owned(), value)),
        }
    }
    Some(Frontmatter {
        data,
        body: body.to_owned(),
    })
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    let within = |quote: char| {
        let text = value.strip_prefix(quote);
        text.and_then(|text| text.strip_suffix(quote))
    };
    if let Some(text) = within('\'') {
        return text.replace("''", "'");
    }
    let Some(text) = within('"') else {
        return value.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().filter(|_| c == '\\');
        let meant = match next {
            Some('n') => '\n',
            Some('t') => '\t',
            Some(c @ ('"' | '\\' | '/')) => c,
            _ => {
                out.push(c);
                continue;
            }
        };
        chars.next();
        out.push(meant);
    }
    out
}

/// `text` as the name of a skill: words in lowercase joined by hyphens, without accents.
pub fn to_slug(text: &str) -> String {
    let text = normalize_for_search(text);
    let words = text.split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let mut slug = words.join("-");
    slug.truncate(MAX_SLUG);
    let end = slug.trim_end_matches('-').len();
    slug.truncate(end);
    slug
}

/// What a `SKILL.md` says of itself, which is what Claude Code reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Named {
    /// `None` if it has no name.
    pub slug: Option<String>,
    pub described: bool,
}

impl Named {
    pub fn of(skill_md: &str) -> Self {
        let front = parse_frontmatter(skill_md).unwrap_or_default();
        Self {
            slug: front.get("name").map(to_slug),
            described: front.get("description").is_some(),
        }
    }

    /// It can be saved, with a name and a description written beside it for what it lacks.
    pub fn is_enough_with(&self, name: &str, description: &str) -> bool {
        let named = self.slug.as_ref().is_some_and(|slug| !slug.is_empty());
        (named || !to_slug(name).is_empty()) && (self.described || !description.trim().is_empty())
    }
}

/// A file's path inside the skill's folder: plain names, nothing that could be somewhere else,
/// and not `SKILL.md` itself.
pub fn is_safe_path(path: &str) -> bool {
    let plain = |part: &str| {
        part.len() <= 100
            && part.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    path.len() <= 200 && path.split('/').all(plain) && !path.eq_ignore_ascii_case(SKILL_MD)
}

/// Lowercase letters, numbers and single hyphens: a folder's name.
fn is_slug(slug: &str) -> bool {
    let word = |word: &str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    slug.len() <= MAX_SLUG && slug.split('-').all(word)
}

// --- The command that installs it --------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Project,
    Global,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shell {
    Bash,
    #[default]
    PowerShell,
}

/// Where Claude Code looks for it.
pub fn skill_dir(slug: &str, scope: Scope) -> String {
    match scope {
        Scope::Project => format!(".claude/skills/{slug}"),
        Scope::Global => format!("~/.claude/skills/{slug}"),
    }
}

/// Puts the skill in its folder from a terminal: GitHub's are cloned, the team's are written
/// file by file. `None` if it can't be done like that: there is the .zip.
pub fn install_command(skill: &Skill, scope: Scope, shell: Shell) -> Option<String> {
    let slug = &skill.about.slug;
    if !is_slug(slug) {
        return None;
    }
    let to = match (shell, scope) {
        (Shell::Bash, Scope::Project) => format!(".claude/skills/{slug}"),
        (Shell::Bash, Scope::Global) => format!("$HOME/.claude/skills/{slug}"),
        (_, Scope::Project) => format!("Join-Path (Get-Location) '.claude/skills/{slug}'"),
        (_, Scope::Global) => format!("Join-Path $HOME '.claude/skills/{slug}'"),
    };
    if !skill.about.can_be_cloned() {
        return None;
    }
    match (skill.about.repo(), shell) {
        (Some(repo), Shell::Bash) => Some(clone_with_bash(&skill.about, repo, &to)),
        (Some(repo), Shell::PowerShell) => Some(clone_with_powershell(&skill.about, repo, &to)),
        (None, Shell::Bash) => Some(write_with_bash(skill, &to)),
        (None, Shell::PowerShell) => write_with_powershell(skill, &to),
    }
}

fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// To PowerShell the curly quotes are quotes too: they also end a string.
const PS_QUOTES: [char; 5] = ['\'', '‘', '’', '‚', '‛'];

fn ps_quote(text: &str) -> String {
    let mut quoted = String::from("'");
    for c in text.chars() {
        quoted.push(c);
        if PS_QUOTES.contains(&c) {
            quoted.push(c);
        }
    }
    quoted.push('\'');
    quoted
}

/// Nothing in it means something to a shell. The names in a repository are its owner's choice,
/// and this command is run by whoever copies it.
fn is_plain(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-/:".contains(c))
}

fn quoted_if_odd(text: &str, quote: fn(&str) -> String) -> String {
    match is_plain(text) {
        true => text.to_owned(),
        false => quote(text),
    }
}

fn clone(about: &About, repo: &str, quote: fn(&str) -> String) -> String {
    let branch = given(&about.repo_ref).map(|branch| quoted_if_odd(branch, quote));
    let branch = branch.map_or_else(String::new, |branch| format!(" --branch {branch}"));
    let repo = quoted_if_odd(repo, quote);
    format!("git clone --depth 1{branch} {repo}")
}

fn clone_with_bash(about: &About, repo: &str, to: &str) -> String {
    let from = match given(&about.repo_path) {
        Some(path) if is_plain(path) => format!(r#""$tmp/{path}""#),
        Some(path) => format!(r#""$tmp"/{}"#, sh_quote(path)),
        None => r#""$tmp""#.to_owned(),
    };
    [
        r#"tmp="$(mktemp -d)""#.to_owned(),
        format!(r#"{} "$tmp""#, clone(about, repo, sh_quote)),
        format!(r#"mkdir -p "$(dirname "{to}")""#),
        format!(r#"rm -rf "{to}""#),
        format!(r#"cp -R {from} "{to}""#),
        format!(r#"rm -rf "$tmp" "{to}/.git""#),
    ]
    .join(" && ")
}

fn clone_with_powershell(about: &About, repo: &str, to: &str) -> String {
    let from = match given(&about.repo_path) {
        Some(path) if is_plain(path) => format!(r#""$t/{path}""#),
        Some(path) => format!("(Join-Path $t {})", ps_quote(path)),
        None => r#""$t""#.to_owned(),
    };
    [
        "$t = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid())".to_owned(),
        format!("{} $t", clone(about, repo, ps_quote)),
        format!("$d = {to}"),
        "Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue".to_owned(),
        "New-Item -ItemType Directory -Force (Split-Path $d) | Out-Null".to_owned(),
        format!("Copy-Item -Recurse {from} $d"),
        "Remove-Item -Recurse -Force $t, (Join-Path $d '.git') -ErrorAction SilentlyContinue"
            .to_owned(),
    ]
    .join("; ")
}

/// The folders its files are in, each once.
fn folders<'a>(files: &[(&'a str, &str)]) -> Vec<&'a str> {
    let mut folders = Vec::new();
    for (path, _) in files {
        if let Some((folder, _)) = path.rsplit_once('/')
            && !folders.contains(&folder)
        {
            folders.push(folder);
        }
    }
    folders
}

fn write_with_bash(skill: &Skill, to: &str) -> String {
    let files = skill.bundle();
    let mut lines = vec![
        format!(r#"d="{to}""#),
        r#"rm -rf "$d""#.to_owned(),
        r#"mkdir -p "$d""#.to_owned(),
    ];
    for folder in folders(&files) {
        lines.push(format!(r#"mkdir -p "$d"/{}"#, sh_quote(folder)));
    }
    for (path, content) in files {
        let end = if content.ends_with('\n') { "" } else { "\n" };
        // What ends the text can't be a line of it.
        let mut tag = "SKILL_EOF".to_owned();
        let mut count = 0;
        while content.split('\n').any(|line| line == tag) {
            count += 1;
            tag = format!("SKILL_EOF_{count}");
        }
        lines.push(format!(r#"cat > "$d"/{} <<'{tag}'"#, sh_quote(path)));
        lines.push(format!("{content}{end}{tag}"));
    }
    lines.join("\n")
}

fn write_with_powershell(skill: &Skill, to: &str) -> Option<String> {
    let files = skill.bundle();
    // A line that starts like this ends PowerShell's text: such a file can't be inside one.
    let ends = |content: &str| {
        let mut lines = content.split(['\r', '\n']);
        lines.any(|line| {
            line.strip_prefix(PS_QUOTES)
                .is_some_and(|rest| rest.starts_with('@'))
        })
    };
    if files.iter().any(|(_, content)| ends(content)) {
        return None;
    }
    let mut lines = vec![
        format!("$d = {to}"),
        "Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue".to_owned(),
        "New-Item -ItemType Directory -Force $d | Out-Null".to_owned(),
    ];
    for folder in folders(&files) {
        let folder = ps_quote(folder);
        lines.push(format!(
            "New-Item -ItemType Directory -Force (Join-Path $d {folder}) | Out-Null"
        ));
    }
    for (path, content) in files {
        // This way it is UTF-8 without a mark at its beginning, which would hide the
        // frontmatter.
        let path = ps_quote(path);
        lines.push(format!("[IO.File]::WriteAllText((Join-Path $d {path}), @'"));
        lines.push(content.strip_suffix('\n').unwrap_or(content).to_owned());
        lines.push("'@ + \"`n\")".to_owned());
    }
    Some(lines.join("\n"))
}

// --- On this computer --------------------------------------------------------------------

/// Of this computer, not the server's.
fn here(message: impl Into<String>) -> ApiError {
    ApiError {
        status: 0,
        message: message.into(),
    }
}

/// On a thread that may wait for the disk.
async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|_| here("It couldn't be done. Try again."))
}

/// Puts the skill in `~/.claude/skills/<slug>`, where Claude Code finds it in every project, in
/// the place of the one there was. Answers with its folder.
pub async fn install(skill: Arc<Skill>) -> Result<PathBuf, ApiError> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let Some(home) = home.filter(|home| home.is_absolute()) else {
        return Err(here("Windows doesn't say where your folder is."));
    };
    let skills = home.join(".claude").join("skills");
    let written = apart(move || write_skill(&skills, &skill)).await?;
    written.map_err(here)
}

/// One at a time: they would share the folder where each is prepared.
static WRITING: Mutex<()> = Mutex::new(());

/// The new one is written beside the old and then takes its place: if something fails, what
/// there was stays. The checks are those of apps/desktop/src-tauri/src/lib.rs.
fn write_skill(skills: &Path, skill: &Skill) -> Result<PathBuf, String> {
    let slug = &skill.about.slug;
    if !is_slug(slug) {
        return Err(format!("not a skill name: {slug}"));
    }
    if skill.skill_md.trim().is_empty() {
        return Err("the skill has no SKILL.md".into());
    }
    let files = skill.bundle();
    if files.len() > MAX_INSTALLED_FILES {
        return Err("the skill has too many files".into());
    }
    let total: usize = files.iter().map(|(_, content)| content.len()).sum();
    if total > MAX_INSTALLED_BYTES {
        return Err("the skill is too large".into());
    }
    if let Some(file) = skill.files.iter().find(|file| !is_safe_path(&file.path)) {
        return Err(format!("not a safe file path: {}", file.path));
    }

    let _one = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let failed = |what: &'static str| move |err: io::Error| format!("{what}: {err}");
    fs::create_dir_all(skills).map_err(failed("creating ~/.claude/skills"))?;
    let target = skills.join(slug);
    // No skill is called like these: a slug has no dots.
    let new = skills.join(format!(".{slug}.installing"));
    let old = skills.join(format!(".{slug}.replaced"));
    // Of a time the app was closed halfway.
    for left in [&new, &old] {
        remove(left).map_err(failed("cleaning up"))?;
    }
    let placed = write_files(&new, &files)
        .map_err(failed("writing a file"))
        .and_then(|()| swap(&new, &target, &old).map_err(failed("replacing the old version")));
    if placed.is_err() {
        let _ = remove(&new);
    }
    placed.map(|()| target)
}

fn write_files(folder: &Path, files: &[(&str, &str)]) -> io::Result<()> {
    for (path, content) in files {
        let path = folder.join(path.split('/').collect::<PathBuf>());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Never over another of its files: to Windows, `A.md` and `a.md` are the same.
        NewFile::create_new(path)?.write_all(content.as_bytes())?;
    }
    Ok(())
}

fn swap(new: &Path, target: &Path, old: &Path) -> io::Result<()> {
    let there = target.symlink_metadata().is_ok();
    if there {
        fs::rename(target, old)?;
    }
    if let Err(err) = fs::rename(new, target) {
        if there {
            let _ = fs::rename(old, target);
        }
        return Err(err);
    }
    if remove(old).is_err() {
        // The new one is in its place: this only takes room until the next time.
        log::warn!("the version of a skill that was replaced couldn't be deleted");
    }
    Ok(())
}

/// Whatever is there, if anything. Of a link, the link: what it leads to is somewhere else.
fn remove(path: &Path) -> io::Result<()> {
    let Ok(found) = path.symlink_metadata() else {
        return Ok(());
    };
    let kind = found.file_type();
    match () {
        () if kind.is_symlink() => fs::remove_dir(path).or_else(|_| fs::remove_file(path)),
        () if kind.is_dir() => fs::remove_dir_all(path),
        () => fs::remove_file(path),
    }
}

/// What isn't UTF-8 in it is replaced, as a browser does. `None`: it can't be read, or it is
/// larger than `max`.
fn read_text(path: &Path, max: usize) -> Option<String> {
    let found = fs::metadata(path).ok()?;
    if !found.is_file() || found.len() > max as u64 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn unusable(names: &[String]) -> String {
    format!("{}: nombre no válido o demasiado grande", names.join(", "))
}

/// A `SKILL.md` the person has chosen.
pub async fn read_skill_md(path: PathBuf) -> Result<String, ApiError> {
    let read = apart(move || {
        read_text(&path, MAX_SKILL_MD_BYTES).ok_or_else(|| unusable(&[name_of(&path)]))
    });
    read.await?.map_err(here)
}

/// The files the person has chosen to go with a `SKILL.md`, and what to say of the ones that
/// can't.
pub async fn read_files(paths: Vec<PathBuf>) -> Result<(Vec<File>, Option<String>), ApiError> {
    apart(move || {
        let mut files = Vec::new();
        let mut refused = Vec::new();
        for path in paths {
            let name = name_of(&path);
            let content = is_safe_path(&name).then(|| read_text(&path, MAX_FILE_BYTES));
            match content.flatten() {
                Some(content) => files.push(File {
                    path: name,
                    content,
                }),
                None => refused.push(name),
            }
        }
        (files, (!refused.is_empty()).then(|| unusable(&refused)))
    })
    .await
}

/// Only its `SKILL.md`, to the Downloads folder.
pub async fn download_skill_md(skill: Arc<Skill>) -> Result<PathBuf, ApiError> {
    let kept = apart(move || files::keep(SKILL_MD, skill.skill_md.as_bytes())).await?;
    kept.map_err(here)
}

// --- Asking the server -------------------------------------------------------------------

/// A skill of the team's, new or changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// Of the one that is changed.
    pub id: Option<String>,
    pub category: Category,
    pub skill_md: String,
    /// For a `SKILL.md` that doesn't say them: what it says wins.
    pub name: String,
    pub description: String,
    pub files: Vec<File>,
}

impl Draft {
    fn body(&self) -> Value {
        let mut body = json!({ "category": self.category.id(), "files": self.files });
        if let Some(id) = &self.id {
            body["id"] = id.as_str().into();
        }
        if !self.skill_md.trim().is_empty() {
            body["skillMd"] = self.skill_md.as_str().into();
        }
        let named = Named::of(&self.skill_md);
        if named.slug.is_none() || !named.described {
            for (key, text) in [("name", &self.name), ("description", &self.description)] {
                if !text.trim().is_empty() {
                    body[key] = text.trim().into();
                }
            }
        }
        body
    }
}

/// What an import read.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Import {
    pub skill: Skill,
    /// The files that stay out.
    #[serde(default)]
    pub skipped: Vec<String>,
    /// It is in the catalog already.
    #[serde(default)]
    pub exists: bool,
}

#[derive(Deserialize)]
struct One {
    skill: Skill,
}

impl Api {
    pub async fn skills(&self) -> Result<Vec<Summary>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            skills: Vec<Summary>,
        }
        let answer: Answer = self.call(Method::GET, &["skills"], &[], None).await?;
        Ok(answer.skills)
    }

    pub async fn skill(&self, id: &str) -> Result<Skill, ApiError> {
        let one: One = self.call(Method::GET, &["skills", id], &[], None).await?;
        Ok(one.skill)
    }

    pub async fn save_skill(&self, draft: &Draft) -> Result<Skill, ApiError> {
        let body = Some(draft.body());
        let one: One = self.call(Method::POST, &["skills"], &[], body).await?;
        Ok(one.skill)
    }

    pub async fn delete_skill(&self, id: &str) -> Result<(), ApiError> {
        self.tell(Method::DELETE, &["skills", id], None).await
    }

    /// Reads one from GitHub and saves it, over the one of the same folder if it was here.
    /// `preview`: only reads it. Without a category, the server chooses it.
    pub async fn import_skill(
        &self,
        address: &str,
        category: Option<Category>,
        preview: bool,
    ) -> Result<Import, ApiError> {
        let mut body = json!({ "repoUrl": address });
        if let Some(category) = category {
            body["category"] = category.id().into();
        }
        if preview {
            body["preview"] = true.into();
        }
        let path = ["skills", "import-github"];
        self.call(Method::POST, &path, &[], Some(body)).await
    }

    /// A `SKILL.md` that Claude Haiku writes from an idea. Nothing is saved.
    pub async fn generate_skill(&self, idea: &str) -> Result<String, ApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            skill_md: String,
        }
        let body = Some(json!({ "prompt": idea }));
        let path = ["skills", "generate"];
        let answer: Answer = self.call(Method::POST, &path, &[], body).await?;
        Ok(answer.skill_md)
    }

    /// Its folder in a .zip, to the Downloads folder.
    pub async fn download_skill(&self, id: &str, slug: &str) -> Result<PathBuf, ApiError> {
        let path = ["skills", id, "download"];
        let (status, said) = self.reply(Method::GET, &path, None, None).await?;
        if !(200..300).contains(&status) {
            return Err(refusal(status, &said));
        }
        let name = format!("{slug}.zip");
        let kept = apart(move || files::keep(&name, &said)).await?;
        kept.map_err(here)
    }
}

fn refusal(status: u16, said: &[u8]) -> ApiError {
    #[derive(Deserialize)]
    struct Said {
        message: String,
    }
    let said = serde_json::from_slice::<Said>(said).ok();
    let message = match status {
        401 => "Your session expired. Please sign in again.".to_owned(),
        _ => said.map_or_else(|| format!("Request failed ({status})"), |said| said.message),
    };
    ApiError { status, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, content: &str) -> File {
        File {
            path: path.into(),
            content: content.into(),
        }
    }

    fn team(slug: &str, skill_md: &str, files: Vec<File>) -> Skill {
        Skill {
            about: About {
                id: format!("sk_{slug}"),
                slug: slug.into(),
                name: slug.into(),
                ..About::default()
            },
            skill_md: skill_md.into(),
            files,
        }
    }

    fn github() -> Skill {
        let mut skill = team("security-audit", "x", Vec::new());
        skill.about.source_type = Source::Github;
        skill.about.repo_url = Some("https://github.com/ejemplo/auditoria".into());
        skill.about.repo_path = Some("skills/security-audit".into());
        skill
    }

    #[test]
    fn the_frontmatter_is_read_as_claude_code_does() {
        let front = parse_frontmatter(
            "\u{feff}---\r\nname: 'it''s-a-skill'\r\ndescription: >\r\n  Folded\r\n  lines\r\n\
             notes: |\r\n  one\r\n  two\r\nquoted: \"a: b \\\"c\\\"\"\r\nmetadata:\r\n  \
             version: 1\r\n---\r\nBody\r\n",
        )
        .unwrap();
        let keys: Vec<&str> = front.data.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["name", "description", "notes", "quoted", "metadata"]);
        assert_eq!(front.get("name"), Some("it's-a-skill"));
        assert_eq!(front.get("description"), Some("Folded lines"));
        assert_eq!(front.get("notes"), Some("one\ntwo"));
        assert_eq!(front.get("quoted"), Some("a: b \"c\""));
        assert_eq!(front.get("metadata"), Some("version: 1"));
        assert_eq!(front.body, "Body\n");

        assert_eq!(parse_frontmatter("# Just markdown"), None);
        assert_eq!(parse_frontmatter("---\nname: x\n"), None);
        assert_eq!(parse_frontmatter("---\n---\nx").unwrap().body, "x");
    }

    #[test]
    fn names_that_claude_code_accepts() {
        assert_eq!(
            to_slug("Auditoría de IAM en CDK!"),
            "auditoria-de-iam-en-cdk"
        );
        assert_eq!(to_slug("  --Security   Audit-- "), "security-audit");
        assert_eq!(to_slug(&"a".repeat(80)).len(), MAX_SLUG);
        // Cut at a hyphen, it goes too.
        assert_eq!(to_slug(&format!("{} b", "a".repeat(63))), "a".repeat(63));
        assert!(is_slug("security-audit") && is_slug("a1"));
        let long = "a".repeat(65);
        for bad in [
            "", "Security", "a--b", "-a", "a-", "a/b", "..", "a b", &long,
        ] {
            assert!(!is_slug(bad), "{bad}");
        }
    }

    #[test]
    fn what_a_new_one_lacks_is_asked_beside_it() {
        let whole = Named::of("---\nname: Mi Skill\ndescription: Hace algo.\n---\n");
        assert_eq!(whole.slug.as_deref(), Some("mi-skill"));
        assert!(whole.is_enough_with("", ""));

        let bare = Named::of("# Only steps");
        assert!(!bare.is_enough_with("", "Hace algo."));
        assert!(!bare.is_enough_with("!!", "Hace algo."));
        assert!(bare.is_enough_with("Mis pasos", "Hace algo."));

        let mut draft = Draft {
            skill_md: "# Only steps".into(),
            name: " Mis pasos ".into(),
            description: "Hace algo.".into(),
            ..Draft::default()
        };
        assert_eq!(
            draft.body(),
            json!({ "category": "Other", "files": [], "skillMd": "# Only steps",
                "name": "Mis pasos", "description": "Hace algo." })
        );
        // What it says of itself wins.
        draft.skill_md = "---\nname: a\ndescription: b\n---\n".into();
        draft.id = Some("sk_1".into());
        draft.category = Category::DevOps;
        assert_eq!(
            draft.body(),
            json!({ "id": "sk_1", "category": "DevOps", "files": [], "skillMd": draft.skill_md })
        );
    }

    #[test]
    fn the_catalog_stays_in_step_and_is_searched() {
        let list = json!([
            { "id": "a", "slug": "auditoria", "name": "auditoria", "category": "Security",
              "description": "Auditoría de seguridad", "sourceType": "github",
              "files": [{ "path": "x.md", "size": 3 }], "authorId": "u1" },
            { "id": "b", "slug": "cdk-iam", "name": "cdk-iam", "category": "DevOps",
              "description": "Reviews IAM in CDK stacks", "sourceType": "team", "files": [] },
            { "id": "c", "slug": "notas", "name": "notas", "category": "Something new",
              "description": "Release notes", "sourceType": "team", "files": [] },
        ]);
        let mut catalog = Catalog {
            skills: serde_json::from_value(list).unwrap(),
            ..Catalog::default()
        };
        let ids = |query: &str, filter| -> Vec<String> {
            let found = find(&catalog.skills, query, filter).into_iter();
            found.map(|skill| skill.about.id.clone()).collect()
        };
        assert_eq!(ids("AUDITORIA", Filter::All), ["a"]);
        assert_eq!(ids("iam cdk", Filter::All), ["b"]);
        assert_eq!(ids("", Filter::Team), ["b", "c"]);
        assert_eq!(ids("", Filter::Github), ["a"]);
        assert_eq!(ids("", Filter::Security), ["a"]);
        assert_eq!(ids("", Filter::Development), ["b"]);
        assert_eq!(catalog.skills[2].about.category, Category::Other);
        assert!(catalog.skills[0].about.can_change("u1", false));
        assert!(catalog.skills[0].about.can_change("u2", true));
        assert!(!catalog.skills[0].about.can_change("u2", false));

        catalog.put(team("beta", "x", vec![file("a.md", "héllo")]));
        let names: Vec<&str> = catalog.skills.iter().map(|it| &*it.about.name).collect();
        assert_eq!(names, ["auditoria", "beta", "cdk-iam", "notas"]);
        // The list has sizes, in bytes, and not what the files say.
        assert_eq!(catalog.skills[1].files[0].size, 6);
        assert!(catalog.opened("sk_beta").is_some());
        catalog.remove("sk_beta");
        assert!(catalog.about("sk_beta").is_none() && catalog.opened("sk_beta").is_none());
    }

    #[test]
    fn only_what_is_missing_is_recommended() {
        for it in RECOMMENDED {
            assert_eq!(to_slug(it.slug), it.slug);
            let same = RECOMMENDED.iter().filter(|other| other.slug == it.slug);
            assert_eq!(same.count(), 1, "{}", it.slug);
        }
        assert_eq!(
            RECOMMENDED[0].address(),
            "https://github.com/anthropics/skills/tree/main/skills/claude-api"
        );
        let left = missing(&[team("pdf", "", Vec::new()).summary()]);
        assert_eq!(left.len(), RECOMMENDED.len() - 1);
        assert!(left.iter().all(|it| it.slug != "pdf"));
    }

    #[test]
    fn it_is_synced_from_where_it_came() {
        let mut skill = github();
        let address = |skill: &Skill| skill.about.sync_address().unwrap();
        assert_eq!(
            address(&skill),
            "https://github.com/ejemplo/auditoria/tree/HEAD/skills/security-audit"
        );
        skill.about.repo_ref = Some("v2".into());
        skill.about.repo_path = Some(String::new());
        assert_eq!(
            address(&skill),
            "https://github.com/ejemplo/auditoria/tree/v2"
        );
        skill.about.repo_ref = None;
        assert_eq!(address(&skill), "https://github.com/ejemplo/auditoria");
        assert_eq!(repo_label(&address(&skill)), "ejemplo/auditoria");
        assert_eq!(team("x", "", Vec::new()).about.sync_address(), None);
    }

    #[test]
    fn githubs_are_installed_by_cloning_them() {
        let mut skill = github();
        let command = |skill: &Skill, scope, shell| install_command(skill, scope, shell).unwrap();
        assert_eq!(
            command(&skill, Scope::Project, Shell::Bash),
            r#"tmp="$(mktemp -d)" && git clone --depth 1 https://github.com/ejemplo/auditoria "$tmp" && mkdir -p "$(dirname ".claude/skills/security-audit")" && rm -rf ".claude/skills/security-audit" && cp -R "$tmp/skills/security-audit" ".claude/skills/security-audit" && rm -rf "$tmp" ".claude/skills/security-audit/.git""#
        );
        let powershell = command(&skill, Scope::Global, Shell::PowerShell);
        assert!(powershell.contains("$d = Join-Path $HOME '.claude/skills/security-audit'"));
        assert!(powershell.contains(r#"Copy-Item -Recurse "$t/skills/security-audit" $d"#));

        // An unusual name is quoted.
        skill.about.repo_ref = Some("release@v2".into());
        skill.about.repo_path = Some("a/Mi Año (C#) & más".into());
        let bash = command(&skill, Scope::Global, Shell::Bash);
        assert!(bash.contains("git clone --depth 1 --branch 'release@v2' https"));
        assert!(bash.contains(r#"cp -R "$tmp"/'a/Mi Año (C#) & más' "$HOME/.claude"#));
        let powershell = command(&skill, Scope::Global, Shell::PowerShell);
        assert!(powershell.contains("(Join-Path $t 'a/Mi Año (C#) & más') $d"));
    }

    /// The repository's owner names its folders and branches; whoever copies the command runs it.
    #[test]
    fn a_name_that_means_something_to_a_shell_gives_no_command() {
        for name in [
            "x\"; echo PWNED; \"",
            "x$(echo PWNED)",
            "x`echo PWNED`",
            "x; echo PWNED",
            "x | echo PWNED",
            "x\necho PWNED",
            "x'; echo PWNED; '",
            "x’; echo PWNED; ’",
            "x“; echo PWNED; ”",
            "x\" --config core.fsmonitor=calc \"",
            r"x\..\..\y",
            "../../.ssh",
            "x\u{1b}[201~",
        ] {
            let mut folder = github();
            folder.about.repo_path = Some(name.into());
            let mut branch = github();
            branch.about.repo_ref = Some(name.into());
            for shell in [Shell::Bash, Shell::PowerShell] {
                for skill in [&folder, &branch] {
                    assert_eq!(
                        install_command(skill, Scope::Project, shell),
                        None,
                        "{name}"
                    );
                }
            }
        }
        let mut elsewhere = github();
        elsewhere.about.repo_url = Some("https://evil.test/a/b".into());
        assert_eq!(
            install_command(&elsewhere, Scope::Project, Shell::Bash),
            None
        );
        assert_eq!(ps_quote("a’b'c"), "'a’’b''c'");
    }

    #[test]
    fn the_teams_are_installed_by_writing_them() {
        let steps = "Use 'quotes' and $HOME literally.\nSKILL_EOF\n";
        let skill = team("cdk-iam", steps, vec![file("scripts/check.sh", "echo")]);
        let bash = install_command(&skill, Scope::Project, Shell::Bash).unwrap();
        assert_eq!(
            bash,
            format!(
                "d=\".claude/skills/cdk-iam\"\nrm -rf \"$d\"\nmkdir -p \"$d\"\n\
                 mkdir -p \"$d\"/'scripts'\n\
                 cat > \"$d\"/'SKILL.md' <<'SKILL_EOF_1'\n{steps}SKILL_EOF_1\n\
                 cat > \"$d\"/'scripts/check.sh' <<'SKILL_EOF'\necho\nSKILL_EOF"
            )
        );
        let powershell = install_command(&skill, Scope::Global, Shell::PowerShell).unwrap();
        assert!(powershell.contains(
            "New-Item -ItemType Directory -Force (Join-Path $d 'scripts') | Out-Null\n\
             [IO.File]::WriteAllText((Join-Path $d 'SKILL.md'), @'\nUse 'quotes'"
        ));
        assert!(powershell.ends_with("\necho\n'@ + \"`n\")"));

        for steps in ["a\n’@; b", "a\r'@; b"] {
            let odd = team("odd", steps, Vec::new());
            let command = install_command(&odd, Scope::Project, Shell::PowerShell);
            assert_eq!(command, None);
        }
        let odd = team("odd", "a\n'@ breaks it", Vec::new());
        assert_eq!(
            install_command(&odd, Scope::Project, Shell::PowerShell),
            None
        );
        assert!(install_command(&odd, Scope::Project, Shell::Bash).is_some());
    }

    #[test]
    fn its_files_stay_inside_its_folder() {
        assert!(is_safe_path("scripts/check.sh") && is_safe_path("_notes.md"));
        for bad in [
            "",
            "../x",
            "a/../../x",
            "/etc/passwd",
            "C:/Windows/x",
            "a\\b",
            ".git/config",
            "a//b",
            "a/./b",
            "a b.md",
            "SKILL.md",
            "skill.md",
        ] {
            assert!(!is_safe_path(bad), "{bad}");
        }
    }

    #[test]
    fn a_skill_is_installed_over_an_older_one() {
        let home = std::env::temp_dir().join(format!("skills-test-{}", std::process::id()));
        let skills = home.join(".claude").join("skills");
        let _ = fs::remove_dir_all(&home);

        let first = team(
            "cdk-iam",
            "v1",
            vec![file("scripts/scan.sh", "echo"), file("old.md", "old")],
        );
        let target = write_skill(&skills, &first).unwrap();
        assert_eq!(target, skills.join("cdk-iam"));
        let read = |path: &str| fs::read_to_string(target.join(path)).unwrap_or_default();
        assert_eq!(read("scripts/scan.sh"), "echo");

        // The files it no longer has are gone.
        write_skill(&skills, &team("cdk-iam", "v2", Vec::new())).unwrap();
        assert_eq!(read("SKILL.md"), "v2");
        assert!(!target.join("old.md").exists() && !target.join("scripts").exists());

        // Refused, or halfway: the one there was stays.
        for bad in [
            team("cdk-iam", "v3", vec![file("../evil", "x")]),
            team("cdk-iam", "v3", vec![file("a.md", "x"), file("a.md", "y")]),
            team("cdk-iam", " ", Vec::new()),
            team("../x", "v3", Vec::new()),
        ] {
            assert!(write_skill(&skills, &bad).is_err());
        }
        assert_eq!(read("SKILL.md"), "v2");
        assert!(!skills.join("evil").exists() && !home.join(".claude").join("x").exists());
        let left = fs::read_dir(&skills).unwrap().flatten();
        let left: Vec<_> = left.map(|entry| entry.file_name()).collect();
        assert_eq!(left, ["cdk-iam"]);

        fs::remove_dir_all(&home).unwrap();
    }
}
