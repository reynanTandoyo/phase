//! Adapter for reading task metadata from the `todo` CLI.
//!
//! `phase` never reads `TODO.md` directly (DEC-012, DEC-016). Every lookup runs
//! `todo` as a direct child process (no shell) and deserializes only the fields
//! `phase` needs, ignoring unknown fields so `todo` can evolve independently.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde::Deserialize;

use crate::error::PhaseError;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Task metadata returned by `todo show --json` and `todo list --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    /// Task identifier, e.g. `"T-033"`.
    pub id: String,
    /// Human-readable task title.
    pub title: String,
    /// Current status, e.g. `"open"`, `"claimed"`, `"blocked"`, `"done"`, `"dropped"`.
    pub status: String,
    /// Currently claiming agent, if any.
    pub owner: Option<String>,
    /// Agent recorded on the most recent `done` note, if any.
    pub done_by: Option<String>,
    /// Difficulty level (1..=5), if set.
    pub difficulty: Option<u8>,
    /// Parent milestone ID, if any.
    pub milestone: Option<String>,
    /// The todo dependencies (`depends`) that are not finished yet, in the
    /// order todo lists them. Empty when the task waits for nothing.
    pub waiting_on: Vec<String>,
}

/// Client that invokes the `todo` CLI directly without a shell.
#[derive(Debug, Clone)]
pub struct TodoCli {
    program: OsString,
    cwd: Option<PathBuf>,
}

impl Default for TodoCli {
    fn default() -> Self {
        Self::new("todo")
    }
}

impl TodoCli {
    /// Creates a `TodoCli` invoking the given executable path or name.
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            cwd: None,
        }
    }

    /// Sets the working directory used when spawning `todo`.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Fetches a single task by ID via `todo show <id> --json`.
    pub fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        let output = self.run(&["show", id, "--json"])?;
        let env: TodoEnvelope<RawTask> = parse_json_envelope(&output, Some(id))?;
        let raw = unwrap_envelope(env, Some(id))?;
        let waiting_on = raw.unsatisfied_dependencies();
        Ok(raw.into_task_info(waiting_on))
    }

    /// Lists all active tasks (status `open`, `claimed`, or `blocked`),
    /// excluding milestones, questions, and ideas.
    ///
    /// `todo list --json` lists only open, claimed and blocked entries, so a
    /// dependency counts as unfinished when its ID appears in the same list
    /// (milestones included, before the work-task filter).
    pub fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        let output = self.run(&["list", "--json"])?;
        let env: TodoEnvelope<RawListData> = parse_json_envelope(&output, None)?;
        let data = unwrap_envelope(env, None)?;
        let listed: Vec<String> = data.tasks.iter().map(|task| task.id.clone()).collect();
        Ok(data
            .tasks
            .into_iter()
            .filter(RawTask::is_open_work_task)
            .map(|task| {
                let waiting_on = task.listed_dependencies(&listed);
                task.into_task_info(waiting_on)
            })
            .collect())
    }

    /// Returns the human-readable work order for `id` via `todo brief <id>`.
    pub fn brief(&self, id: &str) -> Result<String, PhaseError> {
        let output = self.run(&["brief", id])?;
        if output.status.success() {
            return String::from_utf8(output.stdout).map_err(|err| {
                PhaseError::command_failed(format!("todo brief {id} produced invalid UTF-8: {err}"))
            });
        }
        Err(classify_text_error(&output, Some(id)))
    }

    /// Returns the highest numeric task ID across all statuses (e.g. `33` for `T-033`),
    /// or `0` if there are no numbered tasks.
    pub fn max_task_id(&self) -> Result<u32, PhaseError> {
        let output = self.run(&["list", "--status", "all", "--json"])?;
        let env: TodoEnvelope<RawListData> = parse_json_envelope(&output, None)?;
        let data = unwrap_envelope(env, None)?;
        let max_id = data
            .tasks
            .iter()
            .filter_map(|task| parse_task_number(&task.id))
            .max()
            .unwrap_or(0);
        Ok(max_id)
    }

    fn run(&self, args: &[&str]) -> Result<Output, PhaseError> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args);
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        cmd.output().map_err(|err| {
            PhaseError::command_failed(format!("failed to run todo ({}): {err}", args.join(" ")))
        })
    }
}

/// Fetches a single task by ID using `todo` on `PATH`.
pub fn task(id: &str) -> Result<TaskInfo, PhaseError> {
    TodoCli::default().task(id)
}

/// Lists all open, claimed, or blocked tasks (excluding milestones, questions, and ideas)
/// using `todo` on `PATH`.
pub fn open_tasks() -> Result<Vec<TaskInfo>, PhaseError> {
    TodoCli::default().open_tasks()
}

/// Returns the work order text for `id` using `todo` on `PATH`.
pub fn brief(id: &str) -> Result<String, PhaseError> {
    TodoCli::default().brief(id)
}

/// Returns the highest numeric task ID across all statuses using `todo` on `PATH`.
pub fn max_task_id() -> Result<u32, PhaseError> {
    TodoCli::default().max_task_id()
}

#[derive(Deserialize)]
struct TodoEnvelope<T> {
    ok: bool,
    data: Option<T>,
    #[serde(default)]
    error: Option<TodoErrorBody>,
}

#[derive(Deserialize)]
struct TodoErrorBody {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    task: Option<String>,
}

#[derive(Deserialize)]
struct RawListData {
    #[serde(default)]
    tasks: Vec<RawTask>,
}

#[derive(Deserialize)]
struct RawNote {
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct RawDependency {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    raw: Option<String>,
    #[serde(default)]
    satisfied: Option<bool>,
}

#[derive(Deserialize)]
struct RawTask {
    id: String,
    title: String,
    status: String,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_u8")]
    difficulty: Option<u8>,
    #[serde(default)]
    milestone: Option<String>,
    #[serde(default, rename = "type")]
    task_type: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    notes: Vec<RawNote>,
    #[serde(default)]
    depends: Option<Vec<String>>,
    #[serde(default)]
    dependencies: Option<Vec<RawDependency>>,
}

impl RawTask {
    fn is_open_work_task(&self) -> bool {
        let active_status = matches!(self.status.as_str(), "open" | "claimed" | "blocked");
        if !active_status {
            return false;
        }
        let excluded_kind = |value: &str| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "milestone" | "question" | "idea"
            )
        };
        if self.task_type.as_deref().is_some_and(excluded_kind) {
            return false;
        }
        if self.kind.as_deref().is_some_and(excluded_kind) {
            return false;
        }
        true
    }

    /// The `depends` entries whose IDs appear in `listed` (the IDs of one
    /// `todo list --json` answer, which holds only unfinished entries).
    fn listed_dependencies(&self, listed: &[String]) -> Vec<String> {
        self.depends
            .iter()
            .flatten()
            .map(|dep| dep.trim())
            .filter(|dep| !dep.is_empty())
            .filter(|dep| listed.iter().any(|id| id.trim().eq_ignore_ascii_case(dep)))
            .map(str::to_owned)
            .collect()
    }

    /// The `dependencies[]` entries of `todo show --json` with
    /// `satisfied == false`.
    fn unsatisfied_dependencies(&self) -> Vec<String> {
        self.dependencies
            .iter()
            .flatten()
            .filter(|dep| dep.satisfied == Some(false))
            .filter_map(|dep| {
                dep.id
                    .as_deref()
                    .or(dep.raw.as_deref())
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
            .collect()
    }

    fn into_task_info(self, waiting_on: Vec<String>) -> TaskInfo {
        let done_by = extract_done_by(&self.notes);
        TaskInfo {
            id: self.id,
            title: self.title,
            status: self.status,
            owner: self.owner,
            done_by,
            difficulty: self.difficulty,
            milestone: self.milestone,
            waiting_on,
        }
    }
}

fn deserialize_optional_u8<'de, D>(deserializer: D) -> Result<Option<u8>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrInt {
        Int(u8),
        Str(String),
    }

    let value = Option::<StringOrInt>::deserialize(deserializer)?;
    match value {
        None => Ok(None),
        Some(StringOrInt::Int(n)) => Ok(Some(n)),
        Some(StringOrInt::Str(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                trimmed
                    .parse::<u8>()
                    .map(Some)
                    .map_err(serde::de::Error::custom)
            }
        }
    }
}

fn extract_done_by(notes: &[RawNote]) -> Option<String> {
    notes.iter().rev().find_map(|note| {
        if is_done_note(&note.text) {
            note.agent.clone().filter(|agent| !agent.trim().is_empty())
        } else {
            None
        }
    })
}

fn is_done_note(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("done") {
        return true;
    }
    let Some(rest) = trimmed
        .strip_prefix("done")
        .or_else(|| trimmed.strip_prefix("Done"))
        .or_else(|| trimmed.strip_prefix("DONE"))
    else {
        return false;
    };
    rest.starts_with(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '—' | '–'))
}

fn parse_task_number(id: &str) -> Option<u32> {
    let trimmed = id.trim();
    let digits = trimmed
        .strip_prefix("T-")
        .or_else(|| trimmed.strip_prefix("t-"))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

fn parse_json_envelope<T: for<'de> Deserialize<'de>>(
    output: &Output,
    task_id: Option<&str>,
) -> Result<TodoEnvelope<T>, PhaseError> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err(classify_text_error(output, task_id));
    }

    match serde_json::from_str::<TodoEnvelope<T>>(trimmed) {
        Ok(env) => Ok(env),
        Err(parse_err) => {
            if !output.status.success() {
                return Err(classify_text_error(output, task_id));
            }
            Err(PhaseError::command_failed(format!(
                "failed to parse todo JSON output: {parse_err}"
            )))
        }
    }
}

fn unwrap_envelope<T>(env: TodoEnvelope<T>, requested_id: Option<&str>) -> Result<T, PhaseError> {
    if env.ok {
        return env.data.ok_or_else(|| {
            PhaseError::command_failed("todo returned ok=true without a data payload")
        });
    }

    let err_body = env.error.unwrap_or(TodoErrorBody {
        code: String::new(),
        message: "todo command failed without an error message".to_owned(),
        task: None,
    });

    if err_body.code == "NOT_FOUND" {
        let missing_id = err_body
            .task
            .as_deref()
            .or(requested_id)
            .unwrap_or("unknown");
        return Err(PhaseError::gate_refused(format!(
            "task {missing_id} not found in todo"
        )));
    }

    let msg = if err_body.message.trim().is_empty() {
        format!("todo failed with code {}", err_body.code)
    } else {
        err_body.message
    };
    Err(PhaseError::command_failed(msg))
}

fn classify_text_error(output: &Output, requested_id: Option<&str>) -> PhaseError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stderr}\n{stdout}");

    if let Some(id) = requested_id
        && combined.to_ascii_lowercase().contains("not found")
    {
        return PhaseError::gate_refused(format!("task {id} not found in todo"));
    }

    let message = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .or_else(|| stdout.lines().rev().find(|line| !line.trim().is_empty()))
        .map(|line| line.trim().to_owned())
        .unwrap_or_else(|| format!("todo exited with status {}", output.status));

    PhaseError::command_failed(message)
}
