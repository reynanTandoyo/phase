//! Adapter for reading task metadata from the `todo` CLI.
//!
//! `phase` never reads `TODO.md` directly (DEC-012, DEC-016). Every lookup runs
//! `todo` as a direct child process (no shell) and deserializes only the fields
//! `phase` needs, ignoring unknown fields so `todo` can evolve independently.

use std::collections::BTreeMap;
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
    /// True when the entry is itself a milestone (todo's `type` is `milestone`).
    pub is_milestone: bool,
    /// Every parent milestone ID, nearest first. The first entry is the direct
    /// parent, which equals [`TaskInfo::milestone`]. Empty without a parent.
    pub ancestors: Vec<String>,
    /// The todo dependencies (`depends`) that are not finished yet, in the
    /// order todo lists them. Empty when the task waits for nothing.
    pub waiting_on: Vec<String>,
}

/// Outcome of running `todo verify --wave --json --agent <agent>` (DEC-029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyWaveOutcome {
    /// `todo verify --wave` ran and returned a wave summary.
    Ran {
        /// Number of tasks whose verify checks ran.
        checked: usize,
        /// Task IDs whose verify checks passed.
        passed: Vec<String>,
        /// Tasks whose verify checks failed.
        failed: Vec<VerifyFailure>,
        /// Task IDs that `todo` gave back as stuck.
        given_back: Vec<String>,
    },
    /// Verification is disabled in `todo.toml` (`VERIFY_NOT_RUN`).
    Off,
}

/// One failed task check reported by `todo verify --wave --json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VerifyFailure {
    /// Task identifier, e.g. `"T-042"`.
    pub task: String,
    /// Process exit code, when available.
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// Final line of output captured by `todo`.
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub last_line: String,
    /// True when the verify command timed out.
    #[serde(default)]
    pub timed_out: bool,
    /// Path to the captured log file, if `todo` wrote one.
    #[serde(default)]
    pub log: Option<String>,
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
        let ancestors = raw.show_ancestors();
        Ok(raw.into_task_info(waiting_on, ancestors))
    }

    /// Lists all active tasks (status `open`, `claimed`, or `blocked`),
    /// excluding milestones, questions, and ideas.
    ///
    /// `todo list --json` lists only open, claimed and blocked entries, so a
    /// dependency counts as unfinished when its ID appears in the same list
    /// (milestones included, before the work-task filter).
    pub fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        let output = self.list_json(&["list", "--json"])?;
        let env: TodoEnvelope<RawListData> = parse_json_envelope(&output, None)?;
        let data = unwrap_envelope(env, None)?;
        let listed: Vec<String> = data.tasks.iter().map(|task| task.id.clone()).collect();
        let parents = self.parent_map()?;
        Ok(data
            .tasks
            .into_iter()
            .filter(RawTask::is_open_work_task)
            .map(|task| {
                let waiting_on = task.listed_dependencies(&listed);
                let ancestors = task.list_ancestors(&parents);
                task.into_task_info(waiting_on, ancestors)
            })
            .collect())
    }

    /// Maps every entry ID to its parent milestone ID, over all statuses
    /// (`todo list --status all --json --fields milestone`). A done parent
    /// milestone is missing from the plain list, so the walk up needs this one.
    fn parent_map(&self) -> Result<BTreeMap<String, String>, PhaseError> {
        let output = self.list_json(&["list", "--status", "all", "--json"])?;
        let env: TodoEnvelope<RawListData> = parse_json_envelope(&output, None)?;
        let data = unwrap_envelope(env, None)?;
        Ok(data
            .tasks
            .into_iter()
            .filter_map(|task| {
                let parent = task.parent_milestone()?;
                Some((task.id, parent))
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
        let output = self.list_json(&["list", "--status", "all", "--json"])?;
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

    /// Returns the IDs of the done tasks whose deferred verify check has not
    /// run yet, sorted (DEC-030). Such a task has a `verify` command other than
    /// `false` and no `verified` value in `todo list --status done --json
    /// --fields verify,verified`.
    pub fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        let output = self.run(&[
            "list",
            "--status",
            "done",
            "--json",
            "--fields",
            "verify,verified",
        ])?;
        let env: TodoEnvelope<RawDeferredList> = parse_json_envelope(&output, None)?;
        let data = unwrap_envelope(env, None)?;
        let mut ids: Vec<String> = data
            .tasks
            .into_iter()
            .filter(RawDeferredRow::has_pending_check)
            .map(|row| row.id)
            .collect();
        ids.sort();
        Ok(ids)
    }

    /// Runs deferred task verification checks via
    /// `todo verify --wave --json --agent <agent>` (DEC-029).
    pub fn verify_wave(&self, agent: &str) -> Result<VerifyWaveOutcome, PhaseError> {
        let output = self.run(&["verify", "--wave", "--json", "--agent", agent])?;
        parse_verify(&output, "todo verify --wave")
    }

    /// Finishes again the tasks that a failed check gave back, whose check
    /// now passes: `todo verify --retry-given-back --json --agent <agent>`
    /// (todo 1.5.0). It prints the same envelope as `verify --wave`: `passed`
    /// lists the tasks made done again.
    pub fn retry_given_back(&self, agent: &str) -> Result<VerifyWaveOutcome, PhaseError> {
        let output = self.run(&["verify", "--retry-given-back", "--json", "--agent", agent])?;
        parse_verify(&output, "todo verify --retry-given-back")
    }

    /// Runs the deferred checks of the listed tasks only, via
    /// `todo verify --wave --json --agent <agent> --only <ids>` (todo 1.6.0).
    /// Empty `ids` runs nothing and returns an empty summary: `todo` must not
    /// get an empty `--only`, which could widen the wave to every task.
    pub fn verify_wave_only(
        &self,
        agent: &str,
        ids: &[String],
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        if ids.is_empty() {
            return Ok(VerifyWaveOutcome::Ran {
                checked: 0,
                passed: Vec::new(),
                failed: Vec::new(),
                given_back: Vec::new(),
            });
        }
        let only = ids.join(",");
        let output = self.run(&[
            "verify",
            "--wave",
            "--json",
            "--agent",
            agent,
            "--only",
            only.as_str(),
        ])?;
        parse_verify(&output, "todo verify --wave")
    }

    /// Finishes again only the listed tasks that a failed check gave back, via
    /// `todo verify --retry-given-back --json --agent <agent> --only <ids>`
    /// (todo 1.6.0). Empty `ids` runs nothing, as in [`TodoCli::verify_wave_only`].
    pub fn retry_given_back_only(
        &self,
        agent: &str,
        ids: &[String],
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        if ids.is_empty() {
            return Ok(VerifyWaveOutcome::Ran {
                checked: 0,
                passed: Vec::new(),
                failed: Vec::new(),
                given_back: Vec::new(),
            });
        }
        let only = ids.join(",");
        let output = self.run(&[
            "verify",
            "--retry-given-back",
            "--json",
            "--agent",
            agent,
            "--only",
            only.as_str(),
        ])?;
        parse_verify(&output, "todo verify --retry-given-back")
    }

    /// Returns true when `todo verify --help` lists `--retry-given-back`
    /// (todo 1.5.0), and false on any error.
    pub fn supports_retry_given_back(&self) -> bool {
        let Ok(output) = self.run(&["verify", "--help"]) else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        String::from_utf8_lossy(&output.stdout).contains("--retry-given-back")
            || String::from_utf8_lossy(&output.stderr).contains("--retry-given-back")
    }

    /// Returns true when `todo done --help` lists `--defer-verify` (DEC-029),
    /// and false on any error.
    pub fn supports_defer_verify(&self) -> bool {
        let Ok(output) = self.run(&["done", "--help"]) else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        String::from_utf8_lossy(&output.stdout).contains("--defer-verify")
            || String::from_utf8_lossy(&output.stderr).contains("--defer-verify")
    }

    /// Finishes task `id` with the landed `commit` under `agent`, via
    /// `todo done <id> --commit <commit> --agent <agent> --note <note> --json`.
    ///
    /// With `defer_verify` the task's check waits for TEST (`--defer-verify`,
    /// DEC-030). Otherwise the check is skipped with `--no-verify --force`, the
    /// form for todo builds that do not list `--defer-verify`.
    pub fn done(
        &self,
        id: &str,
        commit: &str,
        agent: &str,
        note: &str,
        defer_verify: bool,
    ) -> Result<(), PhaseError> {
        let mut args = vec![
            "done", id, "--commit", commit, "--agent", agent, "--note", note, "--json",
        ];
        if defer_verify {
            args.push("--defer-verify");
        } else {
            args.extend(["--no-verify", "--force"]);
        }
        let output = self.run(&args)?;
        let env: TodoEnvelope<serde::de::IgnoredAny> = parse_json_envelope(&output, Some(id))?;
        if env.ok {
            return Ok(());
        }
        unwrap_envelope(env, Some(id)).map(|_| ())
    }

    /// Runs `todo list` for `base` with the milestone column (`--fields
    /// milestone`). Todo 1.4+ leaves the parent milestone out of a list row
    /// unless it is asked for, and then returns it in the row's `values`.
    ///
    /// A todo too old to know `--fields` (1.3) rejects that flag; the call is
    /// retried once without it, so its rows carry no milestone, as before.
    fn list_json(&self, base: &[&str]) -> Result<Output, PhaseError> {
        const MILESTONE_FIELDS: &[&str] = &["--fields", "milestone"];
        let with_fields = [base, MILESTONE_FIELDS].concat();
        let output = self.run(&with_fields)?;
        if output.status.success() || !rejects_fields_flag(&output) {
            return Ok(output);
        }
        self.run(base)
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

/// Runs deferred task verification checks via `todo verify --wave --json --agent <agent>`
/// using `todo` on `PATH`.
pub fn verify_wave(agent: &str) -> Result<VerifyWaveOutcome, PhaseError> {
    TodoCli::default().verify_wave(agent)
}

/// Finishes again the tasks a failed check gave back, using `todo` on `PATH`
/// (`todo verify --retry-given-back --json --agent <agent>`, todo 1.5.0).
pub fn retry_given_back(agent: &str) -> Result<VerifyWaveOutcome, PhaseError> {
    TodoCli::default().retry_given_back(agent)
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
    #[serde(default)]
    tasks: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawVerifyWaveData {
    #[serde(default)]
    checked: usize,
    #[serde(default)]
    passed: Vec<String>,
    #[serde(default)]
    failed: Vec<VerifyFailure>,
    #[serde(default)]
    given_back: Vec<String>,
}

#[derive(Deserialize)]
struct RawListData {
    #[serde(default)]
    tasks: Vec<RawTask>,
}

#[derive(Deserialize)]
struct RawDeferredList {
    #[serde(default)]
    tasks: Vec<RawDeferredRow>,
}

/// One row of `todo list --fields verify,verified`: the ID and the `values`
/// columns. Only `verify` and `verified` are asked for.
#[derive(Deserialize)]
struct RawDeferredRow {
    id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    values: BTreeMap<String, Option<String>>,
}

impl RawDeferredRow {
    /// True when the row has a verify command that has not run: `verify` is a
    /// non-empty string other than `false`, and `verified` is null or missing.
    fn has_pending_check(&self) -> bool {
        let has_check = self
            .values
            .get("verify")
            .and_then(|value| value.as_deref())
            .is_some_and(|command| {
                let command = command.trim();
                !command.is_empty() && command != "false"
            });
        let not_verified = self.values.get("verified").is_none_or(Option::is_none);
        has_check && not_verified
    }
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

/// The `values` object of a `todo list --fields` row. Only `milestone` is read;
/// other columns are ignored, whatever their JSON type.
#[derive(Deserialize)]
struct RawValues {
    #[serde(default)]
    milestone: Option<String>,
}

/// One entry of the `milestones` array of `todo show --json`.
#[derive(Deserialize)]
struct RawMilestoneRef {
    #[serde(default)]
    id: Option<String>,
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
    /// Top-level milestone, as `todo show --json` returns it.
    #[serde(default)]
    milestone: Option<String>,
    /// Column values, as `todo list --json --fields milestone` returns them.
    #[serde(default)]
    values: Option<RawValues>,
    #[serde(default, rename = "type")]
    task_type: Option<String>,
    /// Parent milestones, as `todo show --json` returns them: top down.
    #[serde(default, deserialize_with = "deserialize_null_default")]
    milestones: Vec<RawMilestoneRef>,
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

    /// The parent milestone ID: the top-level `milestone`, else the one in
    /// `values`. Blank IDs count as no parent.
    fn parent_milestone(&self) -> Option<String> {
        self.milestone
            .as_deref()
            .or_else(|| self.values.as_ref()?.milestone.as_deref())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    }

    fn is_milestone(&self) -> bool {
        self.task_type
            .as_deref()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("milestone"))
    }

    /// The parent milestones of a `todo show` answer, nearest first: its
    /// `milestones` array (listed top down) reversed. An answer with only a
    /// `milestone` gives that one.
    fn show_ancestors(&self) -> Vec<String> {
        let mut ancestors: Vec<String> = self
            .milestones
            .iter()
            .rev()
            .filter_map(|entry| entry.id.as_deref())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();
        if ancestors.is_empty()
            && let Some(parent) = self.parent_milestone()
        {
            ancestors.push(parent);
        }
        ancestors
    }

    /// The parent milestones of a `todo list` row, nearest first: the row's
    /// own parent, then the parent of each milestone found in `parents`. The
    /// walk stops at a missing parent or when an ID repeats.
    fn list_ancestors(&self, parents: &BTreeMap<String, String>) -> Vec<String> {
        let mut ancestors: Vec<String> = Vec::new();
        let mut next = self
            .parent_milestone()
            .or_else(|| parents.get(&self.id).cloned());
        while let Some(id) = next {
            if id == self.id || ancestors.contains(&id) {
                break;
            }
            next = parents.get(&id).cloned();
            ancestors.push(id);
        }
        ancestors
    }

    fn into_task_info(self, waiting_on: Vec<String>, ancestors: Vec<String>) -> TaskInfo {
        let done_by = extract_done_by(&self.notes);
        let is_milestone = self.is_milestone();
        let milestone = self
            .milestone
            .or_else(|| self.values.and_then(|values| values.milestone));
        TaskInfo {
            id: self.id,
            title: self.title,
            status: self.status,
            owner: self.owner,
            done_by,
            difficulty: self.difficulty,
            milestone,
            is_milestone,
            ancestors,
            waiting_on,
        }
    }
}

/// True when a failed `todo list` says that its argument parser does not know
/// `--fields`, as opposed to failing for any other reason.
fn rejects_fields_flag(output: &Output) -> bool {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    )
    .to_ascii_lowercase();
    text.contains("--fields")
        && [
            "unexpected argument",
            "unknown argument",
            "unrecognized",
            "wasn't expected",
        ]
        .into_iter()
        .any(|marker| text.contains(marker))
}

/// Parses the envelope of a `todo verify` call (`--wave` or
/// `--retry-given-back`). `what` names the command in error messages.
/// `VERIFY_NOT_RUN` maps to [`VerifyWaveOutcome::Off`] and `ALREADY_CLAIMED`
/// to a gate refusal; other failures are command failures.
fn parse_verify(output: &Output, what: &str) -> Result<VerifyWaveOutcome, PhaseError> {
    let env: TodoEnvelope<RawVerifyWaveData> = parse_json_envelope(output, None)?;
    if env.ok {
        let data = env.data.ok_or_else(|| {
            PhaseError::command_failed(format!("{what} returned ok=true without data"))
        })?;
        return Ok(VerifyWaveOutcome::Ran {
            checked: data.checked,
            passed: data.passed,
            failed: data.failed,
            given_back: data.given_back,
        });
    }

    let err_body = env.error.unwrap_or(TodoErrorBody {
        code: String::new(),
        message: format!("{what} failed without an error message"),
        task: None,
        tasks: None,
    });

    match err_body.code.as_str() {
        "VERIFY_NOT_RUN" => Ok(VerifyWaveOutcome::Off),
        "ALREADY_CLAIMED" => Err(already_claimed_error(&err_body)),
        _ => {
            let msg = if err_body.message.trim().is_empty() {
                format!("{what} failed with code {}", err_body.code)
            } else {
                err_body.message
            };
            Err(PhaseError::command_failed(msg))
        }
    }
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn already_claimed_error(err_body: &TodoErrorBody) -> PhaseError {
    let mut ids: Vec<&str> = Vec::new();
    if let Some(tasks) = &err_body.tasks {
        for id in tasks {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                ids.push(trimmed);
            }
        }
    }
    if let Some(task) = err_body.task.as_deref() {
        let trimmed = task.trim();
        if !trimmed.is_empty() && !ids.contains(&trimmed) {
            ids.push(trimmed);
        }
    }

    let base = err_body.message.trim();
    let missing_ids: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| !base.contains(id))
        .collect();

    let message = match (base.is_empty(), missing_ids.is_empty()) {
        (true, true) => "cannot verify wave while tasks are claimed".to_owned(),
        (true, false) => format!(
            "cannot verify wave while tasks are claimed: {}",
            missing_ids.join(", ")
        ),
        (false, true) => base.to_owned(),
        (false, false) => format!("{base} ({})", missing_ids.join(", ")),
    };

    PhaseError::gate_refused(message)
        .with_hint("finish or release the claimed tasks, then run `phase run test` again")
        .with_fix("todo list")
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
        tasks: None,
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
