//! The Task Manager: boards shared with people, and their tasks in three columns. The shapes
//! and rules of packages/shared/src/tasks.ts, and what the web keeps in store/tasks.ts.

use std::collections::HashMap;
use std::ops::Range;

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::api::{Api, ApiError, normalize_for_search};
use crate::model::{Attachment, MAX_ATTACHMENTS, Role, readable};

pub const MAX_BOARD_NAME: usize = 60;
pub const MAX_TITLE: usize = 200;
pub const MAX_DESCRIPTION: usize = 2000;
pub const MAX_PROJECT: usize = 40;
pub const MAX_NOTES: usize = 5000;
pub const MAX_FILES: usize = MAX_ATTACHMENTS;
/// Done tasks leave the board after a week.
const ARCHIVED_AFTER_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Before the id of a task the server doesn't have yet.
const PENDING: &str = "pending_";

/// A column of the board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    #[default]
    Todo,
    InProgress,
    Done,
}

impl Status {
    pub const ALL: [Self; 3] = [Self::Todo, Self::InProgress, Self::Done];

    pub fn label(self) -> &'static str {
        match self {
            Self::Todo => "To Do",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub board_id: String,
    #[serde(default)]
    pub name: String,
    pub owner_id: String,
    /// Everyone who can see it, the owner too.
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub created_at: i64,
}

impl Board {
    pub fn is_open_to(&self, user_id: &str) -> bool {
        self.owner_id == user_id || self.members.iter().any(|id| id == user_id)
    }

    /// Its owner, or an admin: a board whose owner left would be stuck otherwise.
    pub fn can_be_deleted_by(&self, user_id: &str, role: Role) -> bool {
        role != Role::Guest && (self.owner_id == user_id || role == Role::Admin)
    }
}

/// How the AI is doing with a task it was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiPhase {
    Queued,
    Running,
    Deploying,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskAi {
    pub phase: AiPhase,
    /// What it did, or why it couldn't.
    #[serde(default)]
    pub summary: Option<String>,
    /// Its work on GitHub, once it started.
    #[serde(default)]
    pub run_url: Option<String>,
}

impl TaskAi {
    /// It is at it: it can't be asked twice.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            AiPhase::Queued | AiPhase::Running | AiPhase::Deploying
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub task_id: String,
    pub board_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, deserialize_with = "or_default")]
    pub status: Status,
    #[serde(default)]
    pub assignee_id: Option<String>,
    /// Any text: "Website".
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default, deserialize_with = "readable")]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub done_at: Option<i64>,
    /// Flagged by the server's daily round. See [`Task::is_old`].
    #[serde(default)]
    pub is_archived: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub ai: Option<TaskAi>,
}

impl Task {
    /// On its way to the server: nothing can be done with it yet.
    pub fn is_pending(&self) -> bool {
        self.task_id.starts_with(PENDING)
    }

    /// Archived: flagged already, or done for over a week before the daily round came.
    pub fn is_old(&self, now: i64) -> bool {
        self.status == Status::Done
            && (self.is_archived || self.done_at.is_some_and(|at| now - at > ARCHIVED_AFTER_MS))
    }
}

/// A value this app doesn't know yet is as good as none: the task is still a task.
fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    from: D,
) -> Result<T, D::Error> {
    let value = Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// A task to be created.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDraft {
    pub title: String,
    pub description: String,
    pub assignee_id: Option<String>,
    pub project: String,
    pub notes: String,
    pub attachments: Vec<Attachment>,
}

/// What changes of a task; the rest stays.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// `Some(None)`: nobody's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee_id: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<Attachment>>,
}

/// Whether it is worth asking the server to invite `text`: the shape of an address.
pub fn looks_like_email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else {
        return false;
    };
    let Some((host, end)) = domain.rsplit_once('.') else {
        return false;
    };
    let clean = |part: &str| {
        let odd = |c: char| c == '@' || c.is_whitespace();
        !part.is_empty() && !part.contains(odd)
    };
    clean(name) && clean(host) && clean(end)
}

/// Which of `tones` colours a project's tag has: always the same for the same name.
pub fn tone_of(project: &str, tones: usize) -> usize {
    let hash = project.chars().fold(0_u32, |hash, c| {
        hash.wrapping_mul(31).wrapping_add(u32::from(c))
    });
    hash as usize % tones.max(1)
}

// --- What is on screen -------------------------------------------------------------------

/// The boards of one person, and the tasks of those that were opened. Changes are made here
/// at once and put back if the server refuses them.
#[derive(Default)]
pub struct Boards {
    me: String,
    /// The oldest first.
    list: Vec<Board>,
    /// By board, in the order they were created.
    tasks: HashMap<String, Vec<Task>>,
    /// How many tasks were created here, to tell them apart until the server names them.
    created: u64,
}

/// A board taken out, to put it back where it was.
pub struct Removed {
    at: usize,
    board: Board,
    tasks: Option<Vec<Task>>,
}

/// The tasks of a board as it shows them.
#[derive(Debug, Default, PartialEq)]
pub struct Columns<'a> {
    pub todo: Vec<&'a Task>,
    pub in_progress: Vec<&'a Task>,
    pub done: Vec<&'a Task>,
    /// Done for over a week, the latest first.
    pub archived: Vec<&'a Task>,
}

impl Boards {
    pub fn new(me: impl Into<String>) -> Self {
        Self {
            me: me.into(),
            ..Self::default()
        }
    }

    pub fn list(&self) -> &[Board] {
        &self.list
    }

    pub fn mine(&self) -> impl Iterator<Item = &Board> {
        self.list.iter().filter(|board| board.owner_id == self.me)
    }

    pub fn shared(&self) -> impl Iterator<Item = &Board> {
        self.list.iter().filter(|board| board.owner_id != self.me)
    }

    pub fn board(&self, board_id: &str) -> Option<&Board> {
        self.list.iter().find(|board| board.board_id == board_id)
    }

    /// `None`: they weren't asked for, or haven't come.
    pub fn tasks(&self, board_id: &str) -> Option<&[Task]> {
        self.tasks.get(board_id).map(Vec::as_slice)
    }

    pub fn task(&self, task_id: &str) -> Option<&Task> {
        self.tasks
            .values()
            .flatten()
            .find(|task| task.task_id == task_id)
    }

    /// The boards whose tasks are here.
    pub fn opened(&self) -> Vec<String> {
        self.tasks.keys().cloned().collect()
    }

    pub fn columns(&self, board_id: &str, now: i64) -> Columns<'_> {
        let mut columns = Columns::default();
        for task in self.tasks(board_id).unwrap_or_default() {
            match task.status {
                _ if task.is_old(now) => columns.archived.push(task),
                Status::Todo => columns.todo.push(task),
                Status::InProgress => columns.in_progress.push(task),
                Status::Done => columns.done.push(task),
            }
        }
        columns.archived.sort_by_key(|task| {
            let done = task.done_at.unwrap_or(task.updated_at);
            std::cmp::Reverse(done)
        });
        columns
    }

    /// The projects the board's tasks already have, by name.
    pub fn projects(&self, board_id: &str) -> Vec<String> {
        let tasks = self.tasks(board_id).unwrap_or_default().iter();
        let mut projects: Vec<String> = tasks
            .map(|task| task.project.clone())
            .filter(|project| !project.is_empty())
            .collect();
        projects.sort_by_cached_key(|project| (normalize_for_search(project), project.clone()));
        projects.dedup();
        projects
    }

    pub fn set_list(&mut self, list: Vec<Board>) {
        self.list = list;
    }

    pub fn set_tasks(&mut self, board_id: &str, tasks: Vec<Task>) {
        self.tasks.insert(board_id.to_owned(), tasks);
    }

    /// One just created: it has no tasks.
    pub fn add_board(&mut self, board: Board) {
        self.tasks.entry(board.board_id.clone()).or_default();
        match self.board(&board.board_id) {
            Some(_) => self.put_board(board),
            None => self.list.push(board),
        }
    }

    /// The board as the server has it now.
    pub fn put_board(&mut self, board: Board) {
        let there = |it: &&mut Board| it.board_id == board.board_id;
        if let Some(it) = self.list.iter_mut().find(there) {
            *it = board;
        }
    }

    /// The name it had. `None`: there is nothing to change.
    pub fn rename(&mut self, board_id: &str, name: &str) -> Option<String> {
        let board = self.list.iter_mut().find(|it| it.board_id == board_id)?;
        (board.name != name).then(|| std::mem::replace(&mut board.name, name.to_owned()))
    }

    pub fn remove_board(&mut self, board_id: &str) -> Option<Removed> {
        let at = self.list.iter().position(|it| it.board_id == board_id)?;
        Some(Removed {
            at,
            board: self.list.remove(at),
            tasks: self.tasks.remove(board_id),
        })
    }

    pub fn restore_board(&mut self, removed: Removed) {
        let Removed { at, board, tasks } = removed;
        if self.board(&board.board_id).is_some() {
            return;
        }
        if let Some(tasks) = tasks {
            self.tasks.insert(board.board_id.clone(), tasks);
        }
        self.list.insert(at.min(self.list.len()), board);
    }

    /// The task as the server has it now.
    pub fn put_task(&mut self, task: Task) {
        if let Some(it) = self.find(&task.task_id) {
            *it = task;
        }
    }

    fn find(&mut self, task_id: &str) -> Option<&mut Task> {
        self.tasks
            .values_mut()
            .flatten()
            .find(|task| task.task_id == task_id)
    }

    /// The task as it was, to put it back. `None`: there is nothing to change.
    pub fn change(&mut self, task_id: &str, change: &TaskChange, now: i64) -> Option<Task> {
        let task = self.find(task_id)?;
        if task.is_pending() {
            return None;
        }
        let before = task.clone();
        let TaskChange {
            title,
            status,
            assignee_id,
            project,
            notes,
            attachments,
        } = change.clone();
        if let Some(status) = status.filter(|status| *status != before.status) {
            // As the server does: into Done starts the week, and out of it ends it.
            task.status = status;
            task.done_at = (status == Status::Done).then_some(now);
            task.is_archived = false;
        }
        task.title = title.unwrap_or_else(|| before.title.clone());
        task.assignee_id = assignee_id.unwrap_or_else(|| before.assignee_id.clone());
        task.project = project.unwrap_or_else(|| before.project.clone());
        task.notes = notes.unwrap_or_else(|| before.notes.clone());
        task.attachments = attachments.unwrap_or_else(|| before.attachments.clone());
        if *task == before {
            return None;
        }
        task.updated_at = now;
        Some(before)
    }

    /// Back to the column it was in. The rest may have changed meanwhile.
    pub fn undo_move(&mut self, before: &Task) {
        if let Some(task) = self.find(&before.task_id) {
            task.status = before.status;
            task.updated_at = before.updated_at;
            task.done_at = before.done_at;
            task.is_archived = before.is_archived;
        }
    }

    /// Shows a task before the server has it. Its id until then.
    pub fn add_pending(&mut self, board_id: &str, draft: &TaskDraft, now: i64) -> String {
        self.created += 1;
        let task_id = format!("{PENDING}{}", self.created);
        let draft = draft.clone();
        self.tasks
            .entry(board_id.to_owned())
            .or_default()
            .push(Task {
                task_id: task_id.clone(),
                board_id: board_id.to_owned(),
                title: draft.title,
                description: draft.description,
                assignee_id: draft.assignee_id,
                project: draft.project,
                notes: draft.notes,
                attachments: draft.attachments,
                created_at: now,
                updated_at: now,
                ..Task::default()
            });
        task_id
    }

    /// The server has the task, or refused it.
    pub fn settle_pending(&mut self, pending_id: &str, task: Option<Task>) {
        let known = task
            .as_ref()
            .is_some_and(|it| self.task(&it.task_id).is_some());
        match (task, known) {
            (Some(task), false) => {
                if let Some(it) = self.find(pending_id) {
                    *it = task;
                }
            }
            // Refused, or the server told everyone about it before answering.
            _ => drop(self.remove_task(pending_id)),
        }
    }

    /// The task and its place among the board's.
    pub fn remove_task(&mut self, task_id: &str) -> Option<(usize, Task)> {
        self.tasks.values_mut().find_map(|tasks| {
            let at = tasks.iter().position(|task| task.task_id == task_id)?;
            Some((at, tasks.remove(at)))
        })
    }

    pub fn restore_task(&mut self, (at, task): (usize, Task)) {
        if let Some(tasks) = self.tasks.get_mut(&task.board_id) {
            tasks.insert(at.min(tasks.len()), task);
        }
    }

    /// A `board.…` event of the server's. False: it changes nothing here. The same one twice
    /// is as good as once: whoever makes a change hears of it too.
    pub fn apply(&mut self, kind: &str, event: &Value) -> bool {
        let text = |name: &str| event[name].as_str().unwrap_or_default();
        match kind {
            "board.updated" => {
                let Ok(board) = Board::deserialize(&event["board"]) else {
                    return false;
                };
                self.board_updated(board)
            }
            "board.deleted" => self.remove_board(text("boardId")).is_some(),
            "board.task_created" | "board.task_updated" => {
                let Ok(task) = Task::deserialize(&event["task"]) else {
                    return false;
                };
                // Not opened yet: it will be asked for whole.
                let Some(tasks) = self.tasks.get_mut(&task.board_id) else {
                    return false;
                };
                match tasks.iter_mut().find(|it| it.task_id == task.task_id) {
                    Some(it) if *it == task => return false,
                    Some(it) => *it = task,
                    None => {
                        tasks.push(task);
                        tasks.sort_by_key(|task| task.created_at);
                    }
                }
                true
            }
            "board.task_deleted" => self.remove_task(text("taskId")).is_some(),
            _ => false,
        }
    }

    fn board_updated(&mut self, board: Board) -> bool {
        if !board.is_open_to(&self.me) {
            return self.remove_board(&board.board_id).is_some();
        }
        match self.board(&board.board_id) {
            Some(it) if *it == board => return false,
            Some(_) => self.put_board(board),
            None => {
                self.list.push(board);
                self.list.sort_by_key(|board| board.created_at);
            }
        }
        true
    }
}

// --- Pictures in the text ----------------------------------------------------------------

// The tasks of a while ago have their pasted pictures in the text, as
// `![name](attachment:<key>)`. Now a pasted file only joins the task's files, and the text
// is shown, and saved again, without them. `uploading:` was one that never got there.
const ATTACHED: &str = "attachment:";
const UPLOADING: &str = "uploading:";

struct Reference<'a> {
    at: Range<usize>,
    /// The file's, if it got to the server.
    key: Option<&'a str>,
}

fn references(text: &str) -> impl Iterator<Item = Reference<'_>> {
    let mut from = 0;
    std::iter::from_fn(move || {
        while let Some(found) = text[from..].find("![") {
            let start = from + found;
            from = start + 2;
            if let Some(reference) = reference_at(text, start) {
                from = reference.at.end;
                return Some(reference);
            }
        }
        None
    })
}

fn reference_at(text: &str, start: usize) -> Option<Reference<'_>> {
    let name = &text[start + 2..];
    let rest = name[name.find([']', '\n'])?..].strip_prefix("](")?;
    let attached = rest.strip_prefix(ATTACHED);
    let key = attached.or_else(|| rest.strip_prefix(UPLOADING))?;
    let length = key.find(|c: char| c == ')' || c.is_whitespace())?;
    if length == 0 || !key[length..].starts_with(')') {
        return None;
    }
    let end = text.len() - key.len() + length + 1;
    Some(Reference {
        at: start..end,
        key: attached.map(|_| &key[..length]),
    })
}

fn without_references(text: &str) -> String {
    let mut rest = String::with_capacity(text.len());
    let mut from = 0;
    for reference in references(text) {
        rest.push_str(&text[from..reference.at.start]);
        from = reference.at.end;
    }
    rest.push_str(&text[from..]);
    rest
}

/// Whether `text` has pictures that belong with the files and not in the text.
pub fn has_references(text: &str) -> bool {
    references(text).next().is_some()
}

/// `text` without its pictures: a line that was only one goes with it; all the rest, empty
/// lines too, stays as it was written.
pub fn strip_references(text: &str) -> String {
    let lines = text.split('\n').filter_map(|line| {
        if !has_references(line) {
            return Some(line.to_owned());
        }
        let rest = without_references(line);
        let rest = rest.trim_end_matches([' ', '\t']);
        (!rest.trim().is_empty()).then(|| rest.to_owned())
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// What a card shows of a task's text.
pub fn summary_of(text: &str) -> String {
    let mut summary = without_references(text);
    while summary.contains("\n\n\n") {
        summary = summary.replace("\n\n\n", "\n\n");
    }
    summary.trim().to_owned()
}

/// A task's pictures: the ones its text shows first, and then the rest of its files.
pub fn pictures_of(task: &Task) -> Vec<&Attachment> {
    let pictures = || {
        let files = task.attachments.iter();
        files.filter(|file| file.content_type.starts_with("image/"))
    };
    let mut found: Vec<&Attachment> = Vec::new();
    let mentioned = references(&task.description)
        .filter_map(|reference| pictures().find(|file| Some(file.key.as_str()) == reference.key));
    for file in mentioned.chain(pictures()) {
        if !found.iter().any(|it| it.key == file.key) {
            found.push(file);
        }
    }
    found
}

/// A screenshot is always called `image.png`: each one gets a name worth reading in a list.
pub fn pasted_name(name: &str, content_type: &str, now: i64) -> String {
    let plain = name
        .get(..6)
        .is_some_and(|start| start.eq_ignore_ascii_case("image."))
        && name[6..].chars().all(|c| c.is_alphanumeric() || c == '_');
    if !name.is_empty() && !plain {
        return name.to_owned();
    }
    let kind = content_type.split('/').nth(1).unwrap_or_default();
    let kind: String = kind
        .replace("jpeg", "jpg")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let kind = if kind.is_empty() { "png" } else { &kind };
    let at = OffsetDateTime::from_unix_timestamp(now.div_euclid(1000));
    let at = at.unwrap_or(OffsetDateTime::UNIX_EPOCH);
    format!(
        "pasted-{}{:02}{:02}-{:02}{:02}{:02}.{kind}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

// --- The requests ------------------------------------------------------------------------

#[derive(Deserialize)]
struct OneBoard {
    board: Board,
}

#[derive(Deserialize)]
struct OneTask {
    task: Task,
}

fn body(of: &impl Serialize) -> Option<Value> {
    serde_json::to_value(of).ok()
}

impl Api {
    pub async fn boards(&self) -> Result<Vec<Board>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            boards: Vec<Board>,
        }
        let answer: Answer = self.call(Method::GET, &["boards"], &[], None).await?;
        Ok(answer.boards)
    }

    pub async fn create_board(&self, name: &str) -> Result<Board, ApiError> {
        let body = json!({ "name": name });
        let answer: OneBoard = self
            .call(Method::POST, &["boards"], &[], Some(body))
            .await?;
        Ok(answer.board)
    }

    pub async fn rename_board(&self, board_id: &str, name: &str) -> Result<Board, ApiError> {
        let (path, body) = (["boards", board_id], json!({ "name": name }));
        let answer: OneBoard = self.call(Method::PUT, &path, &[], Some(body)).await?;
        Ok(answer.board)
    }

    /// With everything on it, for everyone.
    pub async fn delete_board(&self, board_id: &str) -> Result<(), ApiError> {
        self.tell(Method::DELETE, &["boards", board_id], None).await
    }

    pub async fn add_to_board(
        &self,
        board_id: &str,
        user_ids: &[String],
    ) -> Result<Board, ApiError> {
        let (path, body) = (
            ["boards", board_id, "members"],
            json!({ "userIds": user_ids }),
        );
        let answer: OneBoard = self.call(Method::POST, &path, &[], Some(body)).await?;
        Ok(answer.board)
    }

    /// By email. True: they had no account, and got one from outside the team.
    pub async fn invite_to_board(
        &self,
        board_id: &str,
        email: &str,
    ) -> Result<(Board, bool), ApiError> {
        #[derive(Deserialize)]
        struct Invited {
            #[serde(default)]
            created: bool,
        }
        #[derive(Deserialize)]
        struct Answer {
            board: Board,
            invited: Invited,
        }
        let (path, body) = (["boards", board_id, "invites"], json!({ "email": email }));
        let answer: Answer = self.call(Method::POST, &path, &[], Some(body)).await?;
        Ok((answer.board, answer.invited.created))
    }

    pub async fn board_tasks(&self, board_id: &str) -> Result<Vec<Task>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            tasks: Vec<Task>,
        }
        let path = ["boards", board_id, "tasks"];
        let answer: Answer = self.call(Method::GET, &path, &[], None).await?;
        Ok(answer.tasks)
    }

    pub async fn create_task(&self, board_id: &str, draft: &TaskDraft) -> Result<Task, ApiError> {
        let path = ["boards", board_id, "tasks"];
        let answer: OneTask = self.call(Method::POST, &path, &[], body(draft)).await?;
        Ok(answer.task)
    }

    pub async fn update_task(&self, task_id: &str, change: &TaskChange) -> Result<Task, ApiError> {
        let path = ["tasks", task_id];
        let answer: OneTask = self.call(Method::PUT, &path, &[], body(change)).await?;
        Ok(answer.task)
    }

    pub async fn delete_task(&self, task_id: &str) -> Result<(), ApiError> {
        self.tell(Method::DELETE, &["tasks", task_id], None).await
    }

    /// Hands a task to the AI: it writes the change, and it goes to production. Admins.
    pub async fn start_task_ai(&self, task_id: &str) -> Result<Task, ApiError> {
        let path = ["tasks", task_id, "ai"];
        let answer: OneTask = self.call(Method::POST, &path, &[], None).await?;
        Ok(answer.task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn task(id: &str, status: &str, created: i64) -> Task {
        serde_json::from_value(json!({
            "taskId": id, "boardId": "b_1", "title": id, "status": status,
            "createdAt": created, "updatedAt": created,
        }))
        .unwrap()
    }

    fn board(id: &str, owner: &str, members: &[&str], created: i64) -> Value {
        json!({ "boardId": id, "name": id, "ownerId": owner, "members": members,
            "createdAt": created })
    }

    fn boards() -> Boards {
        let mut boards = Boards::new("ana");
        boards.set_list(vec![
            Board::deserialize(board("b_1", "ana", &["ana", "leo"], 1)).unwrap(),
        ]);
        boards.set_tasks("b_1", vec![task("t_1", "TODO", 1), task("t_2", "DONE", 2)]);
        boards
    }

    #[test]
    fn a_task_from_another_version_is_still_a_task() {
        let odd: Task = serde_json::from_value(json!({
            "taskId": "t", "boardId": "b", "status": "REVIEW", "ai": { "phase": "thinking" },
            "attachments": [{ "key": "k", "name": "a.png" }, { "size": "?" }],
        }))
        .unwrap();
        assert_eq!((odd.status, odd.ai), (Status::Todo, None));
        assert_eq!(odd.attachments.len(), 1);
    }

    #[test]
    fn a_change_says_only_what_changes() {
        let change = TaskChange {
            status: Some(Status::InProgress),
            assignee_id: Some(None),
            ..TaskChange::default()
        };
        assert_eq!(
            serde_json::to_value(change).unwrap(),
            json!({ "status": "IN_PROGRESS", "assigneeId": null })
        );
    }

    #[test]
    fn done_tasks_are_archived_after_a_week() {
        let mut boards = boards();
        let done = |id: &str, at: i64, flagged: bool| Task {
            done_at: Some(at),
            is_archived: flagged,
            ..task(id, "DONE", 1)
        };
        let now = 30 * DAY;
        boards.set_tasks(
            "b_1",
            vec![
                done("recent", now - DAY, false),
                done("old", now - 8 * DAY, false),
                done("flagged", now - 2 * DAY, true),
            ],
        );
        let columns = boards.columns("b_1", now);
        let ids = |tasks: &[&Task]| -> Vec<String> {
            tasks.iter().map(|task| task.task_id.clone()).collect()
        };
        assert_eq!(ids(&columns.done), ["recent"]);
        assert_eq!(ids(&columns.archived), ["flagged", "old"]);
    }

    #[test]
    fn a_move_shows_at_once_and_can_be_put_back() {
        let mut boards = boards();
        let to = |status| TaskChange {
            status: Some(status),
            ..TaskChange::default()
        };
        assert!(boards.change("t_1", &to(Status::Todo), 9).is_none());
        let before = boards.change("t_1", &to(Status::Done), 9).unwrap();
        assert_eq!(boards.task("t_1").unwrap().done_at, Some(9));
        boards.undo_move(&before);
        assert_eq!(boards.task("t_1"), Some(&before));
    }

    #[test]
    fn a_new_task_is_there_once_whoever_speaks_first() {
        let mut boards = boards();
        let draft = TaskDraft {
            title: "Nueva".into(),
            ..TaskDraft::default()
        };
        let saved = json!({ "taskId": "t_3", "boardId": "b_1", "title": "Nueva", "createdAt": 5 });
        let id = boards.add_pending("b_1", &draft, 5);
        assert!(boards.task(&id).unwrap().is_pending());
        assert!(boards.apply("board.task_created", &json!({ "task": saved })));
        boards.settle_pending(&id, Some(Task::deserialize(&saved).unwrap()));
        assert_eq!(boards.tasks("b_1").unwrap().len(), 3);

        let refused = boards.add_pending("b_1", &draft, 6);
        boards.settle_pending(&refused, None);
        assert_eq!(boards.tasks("b_1").unwrap().len(), 3);
    }

    #[test]
    fn boards_come_and_go_as_they_are_shared() {
        let mut boards = boards();
        let updated = |board: Value| json!({ "board": board });
        let shared = updated(board("b_0", "leo", &["leo", "ana"], 0));
        assert!(boards.apply("board.updated", &shared));
        assert!(!boards.apply("board.updated", &shared));
        let names: Vec<_> = boards.list().iter().map(|it| it.name.as_str()).collect();
        assert_eq!(names, ["b_0", "b_1"]);
        assert_eq!(boards.shared().count(), 1);
        assert!(boards.apply("board.updated", &updated(board("b_0", "leo", &["leo"], 0))));
        assert_eq!(boards.list().len(), 1);
        // Of a board that isn't open.
        let elsewhere = json!({ "task": { "taskId": "t_9", "boardId": "b_9" } });
        assert!(!boards.apply("board.task_created", &elsewhere));
        assert!(boards.apply("board.deleted", &json!({ "boardId": "b_1" })));
        assert!(boards.list().is_empty() && boards.tasks("b_1").is_none());
    }

    #[test]
    fn who_deletes_a_board() {
        let board = Board::deserialize(board("b", "ana", &["ana", "leo"], 1)).unwrap();
        assert!(board.can_be_deleted_by("ana", Role::Member));
        assert!(board.can_be_deleted_by("eva", Role::Admin));
        assert!(!board.can_be_deleted_by("leo", Role::Member));
        assert!(!board.can_be_deleted_by("ana", Role::Guest));
    }

    #[test]
    fn the_text_is_shown_without_its_pictures() {
        let old = "See:\n![pasted.png](attachment:attachments/b_1/01X-pasted.png)\nthanks";
        assert_eq!(strip_references(old), "See:\nthanks");
        assert_eq!(strip_references("x ![a.png](attachment:b/a.png) y"), "x  y");
        assert_eq!(strip_references("![b](uploading:7)"), "");
        for text in [
            "![a](https://x.test/a.png)",
            "![a](attachment:)",
            "a\n\n\nb ",
        ] {
            assert_eq!(strip_references(text), text);
            assert!(!has_references(text));
        }
        assert_eq!(summary_of("a\n\n![b](attachment:k)\n\n\nc\n"), "a\n\nc");
    }

    #[test]
    fn the_pictures_of_the_text_go_first() {
        let file = |key: &str, kind: &str| json!({ "key": key, "name": key, "contentType": kind });
        let task: Task = serde_json::from_value(json!({
            "taskId": "t", "boardId": "b", "description": "![x](attachment:b) ![x](attachment:z)",
            "attachments": [file("a", "image/png"), file("b", "image/png"),
                file("c", "application/pdf")],
        }))
        .unwrap();
        let keys: Vec<_> = pictures_of(&task).iter().map(|it| it.key.clone()).collect();
        assert_eq!(keys, ["b", "a"]);
    }

    #[test]
    fn names_worth_reading() {
        // 2026-10-29 16:27:03 UTC
        let now = 1_793_291_223_000;
        assert_eq!(
            pasted_name("image.png", "image/jpeg", now),
            "pasted-20261029-162703.jpg"
        );
        assert_eq!(pasted_name("plano.pdf", "", now), "plano.pdf");
        assert!(looks_like_email("ana@example.test"));
        for text in [
            "ana",
            "ana@",
            "ana@example",
            "a na@example.test",
            "a@b@c.test",
        ] {
            assert!(!looks_like_email(text), "{text}");
        }
        // As the web does it, so a tag has the same colour in both.
        assert_eq!(tone_of("Web", 5), (87 * 961 + 101 * 31 + 98) % 5);
    }
}
