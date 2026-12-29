//! `phase dispatch` and `phase model` (DEC-016, ASM-003).
//!
//! `phase dispatch <id>` is the one way to start a task worker. It reads the
//! task's level from todo, orders the allowed workers of that level with
//! [`select`], writes the work order to `<git-common-dir>/phase/briefs/<id>.md`
//! and launches the worker through the runner's launch template (by default
//! `orca orchestration worker-start`). A runner Orca does not list, or a launch
//! that fails, falls back to the next candidate and is journaled. The
//! successful dispatch is recorded in state under the lock, so the CODE gate
//! can check that every finished task was dispatched and finished under the
//! dispatched todo agent name.
//!
//! `phase model <id>` previews the same selection without launching or
//! recording anything.
//!
//! Before a real dispatch starts a worker, it removes the worktrees of landed
//! tasks whose workers could not leave (DEC-037, see [`clean_up_landed`]).
//!
//! [`run`] talks to the real `todo` CLI and finds `orca` on `PATH`; [`run_in`]
//! takes any [`DispatchTodo`] and the [`RunOptions`] for the Orca commands, so
//! tests can supply a fake task tracker and a fake `orca` first on `PATH`.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::Serialize;
use serde_json::{Value, json};

use crate::accepted;
use crate::atomic::write_atomic_str;
use crate::cli::{self, DispatchArgs, ModelArgs};
use crate::cmd::finish::same_path;
use crate::cmd::lifecycle::{ORCHESTRATOR_ACTOR, is_active};
use crate::cmd::{Ctx, Report};
use crate::config::{self, AgentSpec, CompiledConfig, Effort, LAUNCH_PLACEHOLDERS, Runner};
use crate::dispatch::select::select;
use crate::error::PhaseError;
use crate::gates;
use crate::git::{Repo, Worktree, normalize_path};
use crate::integrity;
use crate::runner::{RunOptions, RunOutcome, run_shell};
use crate::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use crate::todo_cli::{TaskInfo, TodoCli};
use crate::worktree_ops::{RemovalMethod, find_orca, orca_manages, remove};

/// Directory under `<git-common-dir>/phase/` that holds the work orders.
pub const BRIEFS_DIR_NAME: &str = "briefs";

/// The command that lists the runners Orca can start.
pub const ORCA_INSTALLED_COMMAND: &str = "orca agent installed --json";

/// One dispatch command with its parsed arguments.
#[derive(Debug, Clone, Copy)]
pub enum Dispatch<'a> {
    /// `phase dispatch <id>`.
    Dispatch(&'a DispatchArgs),
    /// `phase model <id>`.
    Model(&'a ModelArgs),
}

/// What `phase dispatch` needs from the task tracker.
///
/// Implemented for [`TodoCli`] in production; tests supply a fake.
pub trait DispatchTodo {
    /// Fetches a single task by ID (`todo show <id> --json`).
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError>;

    /// The work order text of a task (`todo brief <id>`).
    fn brief(&self, id: &str) -> Result<String, PhaseError>;
}

impl DispatchTodo for TodoCli {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        TodoCli::task(self, id)
    }

    fn brief(&self, id: &str) -> Result<String, PhaseError> {
        TodoCli::brief(self, id)
    }
}

/// Runs one dispatch command in the repository at `ctx.dir`, reading tasks
/// from the `todo` CLI and starting workers with the `orca` on `PATH`.
pub fn run(command: &Dispatch<'_>, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let todo = TodoCli::default().with_cwd(repo.root());
    run_in(command, &repo, &todo, &RunOptions::new())
}

/// Runs one dispatch command in `repo`, reading tasks from `todo`.
///
/// `orca` holds the options for the Orca and launch commands (for example a
/// `PATH` with a fake `orca` first). When it sets no working directory, the
/// commands run in the repository root.
pub fn run_in<T>(
    command: &Dispatch<'_>,
    repo: &Repo,
    todo: &T,
    orca: &RunOptions,
) -> Result<Report, PhaseError>
where
    T: DispatchTodo + ?Sized,
{
    let mut options = orca.clone();
    if options.cwd.is_none() {
        options.cwd = Some(repo.root().to_path_buf());
    }
    match command {
        Dispatch::Dispatch(args) => dispatch(args, repo, todo, &options),
        Dispatch::Model(args) => model(args, repo, todo),
    }
}

/// The fixed todo agent name of a dispatched worker: `phase-<id>-<runner>`.
pub fn agent_name(task_id: &str, runner: Runner) -> String {
    format!("phase-{task_id}-{runner}")
}

/// Path of the work order of `task_id`: `<git-common-dir>/phase/briefs/<id>.md`.
pub fn brief_path(repo: &Repo, task_id: &str) -> PathBuf {
    repo.phase_dir()
        .join(BRIEFS_DIR_NAME)
        .join(format!("{task_id}.md"))
}

/// Effort string recorded in state, journal and JSON when an agent entry omits
/// `effort` (DEC-023).
pub const DEFAULT_EFFORT_LABEL: &str = "default";

/// How long after `phase land` a dispatch leaves the task worktree to its
/// worker (DEC-037). In that time the worker reports and runs `phase leave`
/// itself, and a detached `phase leave --wait` may still be retrying; removing
/// the worktree earlier would close a worker that is still writing its report.
pub const LAND_SWEEP_GRACE: chrono::Duration = chrono::Duration::minutes(30);

/// The values a launch template's placeholders are replaced with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchValues<'a> {
    /// The runner, such as `claude`.
    pub runner: &'a str,
    /// The exact model id.
    pub model: &'a str,
    /// The effort, or `None` when `--effort` should be omitted (DEC-023).
    pub effort: Option<&'a str>,
    /// The path of the work order file.
    pub brief: &'a Path,
    /// The main checkout of the repository `phase dispatch` runs in (DEC-016),
    /// not the linked worktree the caller may sit in.
    pub repo: &'a Path,
    /// The task ID, such as `T-042`.
    pub id: &'a str,
    /// The task title.
    pub title: &'a str,
}

/// Fills in a launch template in one pass, so a value that itself contains
/// `{model}` or similar text is never expanded again. Unknown `{...}` text is
/// kept as written. When `values.effort` is `None`, `--effort {effort}` and
/// `--effort={effort}` are removed before substitution so no empty `--effort`
/// reaches Orca (DEC-023). The title loses the characters a shell would
/// interpret inside double quotes; the brief path is quoted when it needs
/// quotes.
pub fn render_launch(template: &str, values: &LaunchValues<'_>) -> String {
    let stripped;
    let effective = if values.effort.is_none() {
        stripped = strip_effort_flag(template);
        stripped.as_str()
    } else {
        template
    };
    let mut out = String::with_capacity(effective.len() + 64);
    let mut rest = effective;
    while let Some(open) = rest.find('{') {
        let (before, from_open) = rest.split_at(open);
        out.push_str(before);
        let after_open = from_open.get(1..).unwrap_or_default();
        let replaced = after_open.find('}').and_then(|close| {
            let name = after_open.get(..close)?;
            let value = placeholder_value(name, values)?;
            Some((value, close))
        });
        match replaced {
            Some((value, close)) => {
                out.push_str(&value);
                rest = after_open.get(close + 1..).unwrap_or_default();
            }
            None => {
                out.push('{');
                rest = after_open;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Removes `--effort {effort}` (with any spaces between) and
/// `--effort={effort}` from a launch template without disturbing surrounding
/// arguments or quoted strings.
fn strip_effort_flag(template: &str) -> String {
    const FLAG: &str = "--effort";
    const PLACEHOLDER: &str = "{effort}";

    let mut out = String::with_capacity(template.len());
    let mut cursor = 0;
    while let Some(rel) = template.get(cursor..).and_then(|s| s.find(FLAG)) {
        let start = cursor + rel;
        let preceded_by_boundary = start == 0
            || template
                .get(..start)
                .and_then(|s| s.chars().next_back())
                .is_some_and(char::is_whitespace);
        let after_flag = start + FLAG.len();
        let matched_end = if preceded_by_boundary {
            match_effort_placeholder(template, after_flag, PLACEHOLDER)
        } else {
            None
        };
        if let Some(end) = matched_end {
            let before = template.get(cursor..start).unwrap_or_default();
            out.push_str(before);
            let after_ws = template
                .get(end..)
                .map_or(0, |s| s.len() - s.trim_start().len());
            let has_before = !out.is_empty();
            let has_after = end + after_ws < template.len();
            if has_before && has_after {
                // Keep a single separator between the preceding and following tokens.
                let trimmed_len = out.trim_end().len();
                out.truncate(trimmed_len);
                out.push(' ');
                cursor = end + after_ws;
            } else if has_before {
                let trimmed_len = out.trim_end().len();
                out.truncate(trimmed_len);
                cursor = end + after_ws;
            } else {
                cursor = end + after_ws;
            }
        } else {
            out.push_str(template.get(cursor..after_flag).unwrap_or_default());
            cursor = after_flag;
        }
    }
    out.push_str(template.get(cursor..).unwrap_or_default());
    out
}

/// Matches `={effort}` or `<whitespace>{effort}` starting at `offset`, ending
/// at a whitespace boundary or end of string.
fn match_effort_placeholder(template: &str, offset: usize, placeholder: &str) -> Option<usize> {
    let rest = template.get(offset..)?;
    let after_placeholder = if let Some(after_eq) = rest.strip_prefix('=') {
        after_eq.strip_prefix(placeholder)?;
        offset + 1 + placeholder.len()
    } else {
        let trimmed = rest.trim_start();
        let ws_len = rest.len() - trimmed.len();
        if ws_len == 0 {
            return None;
        }
        trimmed.strip_prefix(placeholder)?;
        offset + ws_len + placeholder.len()
    };
    let followed_by_boundary = after_placeholder == template.len()
        || template
            .get(after_placeholder..)
            .and_then(|s| s.chars().next())
            .is_some_and(char::is_whitespace);
    followed_by_boundary.then_some(after_placeholder)
}

fn placeholder_value(name: &str, values: &LaunchValues<'_>) -> Option<String> {
    if !LAUNCH_PLACEHOLDERS.contains(&name) {
        return None;
    }
    let value = match name {
        "runner" => values.runner.to_owned(),
        "model" => values.model.to_owned(),
        "effort" => values.effort.unwrap_or_default().to_owned(),
        "brief" => quote_path(values.brief),
        "repo" => quote_path(values.repo),
        "id" => values.id.to_owned(),
        "id_lower" => values.id.to_ascii_lowercase(),
        "title" => shell_safe_title(values.title),
        _ => return None,
    };
    Some(value)
}

fn effort_label(effort: Option<Effort>) -> &'static str {
    effort.map_or(DEFAULT_EFFORT_LABEL, Effort::as_str)
}

fn format_model_effort(model: &str, effort: &str) -> String {
    if effort.is_empty() || effort == DEFAULT_EFFORT_LABEL {
        format!("{model} (model default effort)")
    } else {
        format!("{model} at effort {effort}")
    }
}

/// The title without characters that break or expand inside a double-quoted
/// shell argument on `cmd` or `sh`.
fn shell_safe_title(title: &str) -> String {
    title
        .chars()
        .filter_map(|c| match c {
            '"' | '`' => Some('\''),
            '%' | '$' | '\\' | '^' => None,
            '\r' | '\n' | '\t' => Some(' '),
            other => Some(other),
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The path as a shell argument: quoted when it holds spaces or shell characters.
fn quote_path(path: &Path) -> String {
    let text = path.display().to_string();
    let needs_quotes = text
        .chars()
        .any(|c| c.is_whitespace() || "&|<>()^;'!,=".contains(c));
    if needs_quotes {
        format!("\"{text}\"")
    } else {
        text
    }
}

// ---------------------------------------------------------------------------
// dispatch
// ---------------------------------------------------------------------------

/// One launch attempt that did not start a worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedAttempt {
    /// The runner that was tried.
    pub runner: String,
    /// The model it would have run.
    pub model: String,
    /// The effort it would have run with.
    pub effort: String,
    /// Why it did not start.
    pub error: String,
}

/// What `phase dispatch` records and prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DispatchData {
    /// The record stored in state.
    pub record: DispatchRecord,
    /// The Orca dispatch ID from the launch output, when it printed one.
    pub orca_dispatch_id: Option<String>,
    /// The work order file the worker reads.
    pub brief: String,
    /// The launch command that started the worker.
    pub launch: String,
    /// The candidates tried before this one, with their errors.
    pub failed_attempts: Vec<FailedAttempt>,
    /// Tasks whose landed worktree this dispatch removed (DEC-037). Skipped
    /// when empty so the report keeps its shape without cleanups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleaned_up: Vec<String>,
    /// Warning when a default-launcher dispatch found no linked worktree, so
    /// `phase land` will not know the branch. Skipped when `None` so the
    /// report keeps its shape otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn dispatch<T>(
    args: &DispatchArgs,
    repo: &Repo,
    todo: &T,
    options: &RunOptions,
) -> Result<Report, PhaseError>
where
    T: DispatchTodo + ?Sized,
{
    let store = StateStore::from_repo(repo);
    let state = store.read_unlocked()?;
    refuse_outside_code_and_test(state.phase)?;
    integrity::verify(&store)?;
    let config = cycle_config(repo)?.with_frozen_levels(&state.agent_levels);

    let task = todo.task(args.id.trim())?;
    check_task_id(&task.id)?;
    check_not_milestone(&task)?;
    check_dispatchable(&task, &state, args.again)?;
    let candidates = ordered_candidates(&task, &config, &state, args.runner.map(config_runner))?;
    let cleaned_up = clean_up_landed(&store, repo, &state, options);
    let level = task.difficulty.unwrap_or_default();
    let brief_text = todo.brief(&task.id)?;

    let needs_orca = candidates
        .iter()
        .any(|spec| config.uses_default_launcher(spec.runner));
    let has_custom_launcher = candidates
        .iter()
        .any(|spec| !config.uses_default_launcher(spec.runner));
    // Without Orca the default-template candidates cannot start, but a custom
    // launcher can (DEC-025): record the Orca error on each default candidate
    // and go on. When every candidate needs Orca, refuse as before.
    let orca_installed: Result<Vec<String>, String> = if needs_orca {
        match installed_runners(options) {
            Ok(installed) => Ok(installed),
            Err(error) if has_custom_launcher => Err(error.to_string()),
            Err(error) => return Err(error),
        }
    } else {
        Ok(Vec::new())
    };
    let brief = brief_path(repo, &task.id);
    let main_root = main_checkout_root(repo)?;
    let mut failed: Vec<FailedAttempt> = Vec::new();

    let earlier_worktrees: Vec<PathBuf> = state
        .dispatches
        .iter()
        .filter(|record| record.task_id.eq_ignore_ascii_case(&task.id))
        .filter_map(|record| record.worktree_path.as_deref().map(PathBuf::from))
        .collect();

    for (index, spec) in candidates.iter().enumerate() {
        let name = agent_name(&task.id, spec.runner);
        let worktrees_before = linked_worktree_paths(repo);
        if let Err(error) = check_runner_installed(&config, spec.runner, &orca_installed, options) {
            let next = candidates.get(index + 1).map(|next| next.runner.as_str());
            journal_failed_attempt(&store, &task.id, spec, &error, next, None)?;
            failed.push(FailedAttempt {
                runner: spec.runner.as_str().to_owned(),
                model: spec.model.clone(),
                effort: effort_label(spec.effort).to_owned(),
                error,
            });
            continue;
        }
        let started_at = Utc::now().to_rfc3339();
        let pending = DispatchRecord {
            task_id: task.id.clone(),
            level,
            runner: spec.runner.as_str().to_owned(),
            model: spec.model.clone(),
            effort: effort_label(spec.effort).to_owned(),
            agent_name: name.clone(),
            at: started_at.clone(),
            fallback_reason: fallback_reason(&failed),
            worktree_path: None,
            branch: None,
            unconfirmed: true,
        };
        record_dispatch_started(&store, &pending)?;

        match launch(
            &config,
            spec,
            &task,
            &brief,
            &brief_text,
            &main_root,
            options,
        ) {
            Ok(started) => {
                let (worktree_path, branch) = locate_worktree(
                    repo,
                    started.receipt.as_ref(),
                    &task.id,
                    &earlier_worktrees,
                    &worktrees_before,
                );
                let warning = if worktree_path.is_none()
                    && config.uses_default_launcher(spec.runner)
                {
                    Some(format!(
                        "no linked worktree was found for {}; `phase land` will not know the branch",
                        task.id
                    ))
                } else {
                    None
                };
                let data = DispatchData {
                    record: DispatchRecord {
                        task_id: task.id.clone(),
                        level,
                        runner: spec.runner.as_str().to_owned(),
                        model: spec.model.clone(),
                        effort: effort_label(spec.effort).to_owned(),
                        agent_name: name,
                        at: started_at,
                        fallback_reason: fallback_reason(&failed),
                        worktree_path,
                        branch,
                        unconfirmed: false,
                    },
                    orca_dispatch_id: started.orca_dispatch_id,
                    brief: brief.display().to_string(),
                    launch: started.command,
                    failed_attempts: failed,
                    cleaned_up,
                    warning,
                };
                return record_dispatch(&store, data);
            }
            Err(error) => {
                let next = candidates.get(index + 1).map(|next| next.runner.as_str());
                journal_failed_attempt(&store, &task.id, spec, &error, next, Some(&pending))?;
                failed.push(FailedAttempt {
                    runner: spec.runner.as_str().to_owned(),
                    model: spec.model.clone(),
                    effort: effort_label(spec.effort).to_owned(),
                    error,
                });
            }
        }
    }

    Err(all_failed_error(&task.id, &failed, needs_orca))
}

/// The main checkout of the repository `repo` belongs to: the first worktree
/// git lists, also when `repo` is a linked worktree (DEC-016). A failure to
/// list the worktrees is returned, so no worker is started in a wrong
/// repository.
fn main_checkout_root(repo: &Repo) -> Result<PathBuf, PhaseError> {
    let worktrees = repo.worktrees()?;
    Ok(worktrees
        .first()
        .map_or_else(|| repo.root().to_path_buf(), |main| main.path.clone()))
}

/// Is a land at `at` (RFC 3339) younger than [`LAND_SWEEP_GRACE`] at `now`? A
/// time that cannot be read counts as old, so its worktree is still cleaned up.
pub fn landed_recently(at: &str, now: chrono::DateTime<Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(at)
        .is_ok_and(|at| now.signed_duration_since(at) < LAND_SWEEP_GRACE)
}

/// Removes the worktrees of landed tasks that their workers did not leave
/// (DEC-037), before a new worker starts.
///
/// A land record without `left_at` that is older than [`LAND_SWEEP_GRACE`] is
/// cleaned up when its task's last dispatch record names a worktree folder that still exists, is neither the checkout
/// this runs in nor the main checkout, and has a branch. The worktree and its
/// branch are removed from the main checkout: through Orca when it manages the
/// worktree, else with git (never forced). A removal that fails is ignored and
/// leaves the record unset. Each removal journals a `leave` entry with
/// `by: "dispatch"` and sets `left_at` on that land record. Returns the task IDs
/// whose worktree was removed.
fn clean_up_landed(
    store: &StateStore,
    repo: &Repo,
    state: &CycleState,
    options: &RunOptions,
) -> Vec<String> {
    let worktrees = repo.worktrees().unwrap_or_default();
    let main_root = worktrees
        .first()
        .map_or_else(|| repo.root().to_path_buf(), |main| main.path.clone());
    let orca = orca_on_path(options);
    let mut cleaned = Vec::new();
    let now = Utc::now();
    for (index, land) in state.lands.iter().enumerate() {
        if land.left_at.is_some() || landed_recently(&land.at, now) {
            continue;
        }
        let Some(record) = state
            .dispatches
            .iter()
            .rev()
            .find(|record| record.task_id.eq_ignore_ascii_case(&land.task_id))
        else {
            continue;
        };
        let Some(path) = record.worktree_path.as_deref().map(PathBuf::from) else {
            continue;
        };
        if !path.is_dir() || same_path(&path, repo.root()) || same_path(&path, &main_root) {
            continue;
        }
        let listed_branch = worktrees
            .iter()
            .find(|worktree| same_path(&worktree.path, &path))
            .and_then(|worktree| worktree.branch.clone());
        let Some(branch) = record.branch.clone().or(listed_branch) else {
            continue;
        };
        let method = if orca
            .as_deref()
            .is_some_and(|orca| orca_manages(orca, &path, &main_root))
        {
            RemovalMethod::Orca
        } else {
            RemovalMethod::Git
        };
        if remove(method, orca.as_deref(), &path, &branch, &main_root).is_err() {
            continue;
        }
        cleaned.push(land.task_id.clone());
        let entry = JournalEntry::new(
            ORCHESTRATOR_ACTOR,
            "leave",
            json!({"task": land.task_id, "method": method.as_str(), "by": "dispatch"}),
        );
        // The worktree is already gone; a journal or lock error only leaves
        // `left_at` unset, and the next dispatch finds no folder to remove.
        let _ = store.mutate_locked_with_journal(entry, |current| {
            if let Some(land) = current.lands.get_mut(index)
                && land.left_at.is_none()
            {
                land.left_at = Some(Utc::now().to_rfc3339());
            }
            Ok(())
        });
    }
    cleaned
}

/// The `orca` on the `PATH` the dispatch commands run with: the `PATH` in
/// `options` when it sets one, else the process `PATH`.
fn orca_on_path(options: &RunOptions) -> Option<PathBuf> {
    let search_path = options
        .env
        .iter()
        .rev()
        .find(|(key, _)| key.as_os_str() == OsStr::new("PATH"))
        .map(|(_, value)| value.clone())
        .or_else(|| env::var_os("PATH"));
    search_path.as_deref().and_then(find_orca)
}

/// Checks whether `runner` is installed (DEC-025):
/// - Default Orca template: `runner` must appear in `orca agent installed`;
///   when that command failed, its error is the reason.
/// - Custom launch template: runs `installed_check` through the shell runner
///   when set (exit 0 = installed), and counts as installed when unset.
fn check_runner_installed(
    config: &CompiledConfig,
    runner: Runner,
    orca_installed: &Result<Vec<String>, String>,
    options: &RunOptions,
) -> Result<(), String> {
    if config.uses_default_launcher(runner) {
        let installed = orca_installed.as_ref().map_err(Clone::clone)?;
        if installed.iter().any(|id| id == runner.as_str()) {
            return Ok(());
        }
        return Err(format!(
            "runner {runner} is not listed by `orca agent installed`"
        ));
    }
    let Some(command) = config.installed_check(runner) else {
        return Ok(());
    };
    let outcome = run_shell(command, options)
        .map_err(|error| format!("installed_check for {runner} failed: {error}"))?;
    if outcome.command_not_found() {
        return Err(format!(
            "installed_check for {runner} was not found (exit code {})",
            outcome.exit_code
        ));
    }
    if !outcome.success() {
        return Err(format!(
            "installed_check for {runner} exited with code {}: {}",
            outcome.exit_code,
            last_output_line(&outcome)
        ));
    }
    Ok(())
}

/// A worker that started: the launch command, the Orca dispatch ID and the
/// launch's JSON receipt.
struct Started {
    command: String,
    orca_dispatch_id: Option<String>,
    receipt: Option<Value>,
}

/// Writes the work order for `spec` and runs its launch template. `repo` is the
/// main checkout the worker is started in (DEC-016).
fn launch(
    config: &CompiledConfig,
    spec: &AgentSpec,
    task: &TaskInfo,
    brief: &Path,
    brief_text: &str,
    repo: &Path,
    options: &RunOptions,
) -> Result<Started, String> {
    let name = agent_name(&task.id, spec.runner);
    write_atomic_str(brief, &work_order(task, spec, &name, brief_text))
        .map_err(|error| format!("cannot write the work order {}: {error}", brief.display()))?;
    let command = render_launch(
        config.launch_template(spec.runner),
        &LaunchValues {
            runner: spec.runner.as_str(),
            model: &spec.model,
            effort: spec.effort.map(Effort::as_str),
            brief,
            repo,
            id: &task.id,
            title: &task.title,
        },
    );
    let outcome = run_shell(&command, options).map_err(|error| error.to_string())?;
    if outcome.command_not_found() {
        return Err(format!(
            "the launch command was not found (exit code {})",
            outcome.exit_code
        ));
    }
    if !outcome.success() {
        return Err(format!(
            "the launch exited with code {}: {}",
            outcome.exit_code,
            last_output_line(&outcome)
        ));
    }
    let json = parse_json(&outcome.stdout);
    if let Some(reported) = &json
        && reported.get("ok") == Some(&Value::Bool(false))
    {
        return Err(format!(
            "the launch reported a failure: {}",
            json_error_message(reported)
        ));
    }
    Ok(Started {
        command,
        orca_dispatch_id: json.as_ref().and_then(find_dispatch_id),
        receipt: json,
    })
}

/// Normalized paths of the linked worktrees that exist right now, excluding
/// the main checkout, bare entries and prunable entries.
fn linked_worktree_paths(repo: &Repo) -> Vec<PathBuf> {
    repo.worktrees()
        .unwrap_or_default()
        .into_iter()
        .skip(1)
        .filter(|worktree| !worktree.bare && !worktree.prunable)
        .map(|worktree| worktree.path)
        .collect()
}

/// Finds the linked worktree a launch started the worker in (DEC-024), as
/// `(path, branch)`. The launch's JSON receipt wins when it names a worktree
/// path. Without a receipt, linked worktrees that appeared during the launch
/// (not present in `before_worktrees`) are preferred over those that were
/// already there, even when a new worktree reuses the path of an earlier
/// dispatch whose worktree was removed. Among pre-existing worktrees, any path
/// already recorded by an earlier dispatch of the same task in this cycle is
/// skipped. Within each group, the worktree whose folder name is `id_lower` or
/// `<id_lower>-<number>` (the default template passes `--name {id_lower}`, and
/// Orca appends `-2`, `-3`, ... on `dispatch --again`) wins over one whose
/// branch's last `/` segment matches that form (a custom launcher's
/// `git worktree add -b feat/{id_lower}`). The branch comes from the receipt or
/// from `git worktree list`. The main checkout is never recorded; both stay
/// empty when nothing matches.
fn locate_worktree(
    repo: &Repo,
    receipt: Option<&Value>,
    task_id: &str,
    earlier_worktrees: &[PathBuf],
    before_worktrees: &[PathBuf],
) -> (Option<String>, Option<String>) {
    let listed = repo.worktrees().unwrap_or_default();
    // `git worktree list` always prints the main checkout first.
    let main = listed.first().map(|worktree| worktree.path.clone());
    let linked: Vec<_> = listed
        .iter()
        .skip(1)
        .filter(|worktree| !worktree.bare && !worktree.prunable)
        .collect();
    let is_main = |path: &Path| {
        same_path(path, repo.root()) || main.as_deref().is_some_and(|main| same_path(path, main))
    };

    if let Some((path, branch)) = receipt.and_then(receipt_worktree) {
        let path = normalize_path(Path::new(&path));
        if !is_main(&path) {
            let listed_branch = linked
                .iter()
                .find(|worktree| same_path(&worktree.path, &path))
                .and_then(|worktree| worktree.branch.clone());
            return (Some(path.display().to_string()), branch.or(listed_branch));
        }
    }

    let id_lower = task_id.to_ascii_lowercase();
    let was_before = |path: &Path| {
        before_worktrees
            .iter()
            .any(|before| same_path(path, before))
    };
    let is_earlier = |path: &Path| {
        earlier_worktrees
            .iter()
            .any(|earlier| same_path(path, earlier))
    };
    let appeared: Vec<_> = linked
        .iter()
        .copied()
        .filter(|worktree| !is_main(&worktree.path) && !was_before(&worktree.path))
        .collect();
    let preexisting: Vec<_> = linked
        .iter()
        .copied()
        .filter(|worktree| {
            !is_main(&worktree.path) && was_before(&worktree.path) && !is_earlier(&worktree.path)
        })
        .collect();

    match_worktree(&appeared, &id_lower)
        .or_else(|| match_worktree(&preexisting, &id_lower))
        .map_or((None, None), |worktree| {
            (
                Some(worktree.path.display().to_string()),
                worktree.branch.clone(),
            )
        })
}

/// First worktree in `candidates` matching `id_lower` by folder name, or else
/// by the last `/` segment of its branch name.
fn match_worktree<'a>(candidates: &[&'a Worktree], id_lower: &str) -> Option<&'a Worktree> {
    let matches_task =
        |name: Option<&str>| name.is_some_and(|name| matches_task_worktree_name(name, id_lower));
    let by_folder = candidates
        .iter()
        .copied()
        .find(|worktree| matches_task(worktree.path.file_name().and_then(|name| name.to_str())));
    let by_branch = candidates.iter().copied().find(|worktree| {
        matches_task(
            worktree
                .branch
                .as_deref()
                .and_then(|branch| branch.rsplit('/').next()),
        )
    });
    by_folder.or(by_branch)
}

/// True when `name` matches `id_lower` or `<id_lower>-<number>` (case-insensitive),
/// where `<number>` is one or more ASCII digits.
fn matches_task_worktree_name(name: &str, id_lower: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == id_lower {
        return true;
    }
    lower
        .strip_prefix(id_lower)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// The worktree path and branch a launch receipt names: a `worktreePath` or
/// `worktree_path` string, or the `path` of a `worktree` object, searched at
/// any depth. The branch is the `branch` next to the path (or in the same
/// object), without `refs/heads/`.
pub fn receipt_worktree(json: &Value) -> Option<(String, Option<String>)> {
    match json {
        Value::Object(map) => {
            let branch_here = ["branch", "branchName", "branch_name"]
                .iter()
                .find_map(|key| map.get(*key).and_then(Value::as_str))
                .map(strip_heads);
            for key in ["worktreePath", "worktree_path"] {
                if let Some(path) = map.get(key).and_then(Value::as_str)
                    && !path.trim().is_empty()
                {
                    return Some((path.to_owned(), branch_here));
                }
            }
            if let Some(Value::Object(worktree)) = map.get("worktree")
                && let Some(path) = worktree.get("path").and_then(Value::as_str)
                && !path.trim().is_empty()
            {
                let branch = worktree
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(strip_heads)
                    .or(branch_here);
                return Some((path.to_owned(), branch));
            }
            map.values().find_map(receipt_worktree)
        }
        Value::Array(items) => items.iter().find_map(receipt_worktree),
        _ => None,
    }
}

fn strip_heads(branch: &str) -> String {
    let branch = branch.trim();
    branch
        .strip_prefix("refs/heads/")
        .unwrap_or(branch)
        .to_owned()
}

/// The work order the worker reads: the worker rules, its todo agent name and
/// the output of `todo brief`.
fn work_order(task: &TaskInfo, spec: &AgentSpec, name: &str, brief_text: &str) -> String {
    let id = &task.id;
    let rules = WORKER_RULES.replace("{id}", id).replace("{agent}", name);
    let model_effort = format_model_effort(&spec.model, effort_label(spec.effort));
    format!(
        "# Work order for {id}: {title}\n\n\
         Started by `phase dispatch` (DEC-016) on {runner} with model {model_effort}.\n\n\
         ## Your todo agent name\n\n\
         Use `{name}` as your todo agent name: set `TODO_AGENT={name}` or pass \
         `--agent {name}` to every todo command. Claim and finish {id} under this \
         exact name; phase refuses a task finished under any other name.\n\n\
         ## Worker rules\n\n{rules}\n\
         ## Task brief (`todo brief {id}`)\n\n{brief}\n",
        title = task.title,
        runner = spec.runner,
        brief = brief_text.trim_end(),
    )
}

/// The short worker rules used until `src/assets/worker.md` exists.
const WORKER_RULES: &str = "\
- Claim the task first: `todo claim {id} --agent {agent}`.
- Run `phase status` to see the current phase and follow its rules.
- In CODE write code and tests only; never run tests, builds or the program.
- In TEST run the tests only through `phase run test`; do not change production code.
- In LIVE_TEST do not edit source files.
- Change only the files your brief lists.
- Do not start other task workers; only `phase dispatch` starts them.
- Commit with a message starting with `{id}:`, then run `phase land {id} --note \"<result>\"`: it rebases onto the target branch, runs the land check, merges, pushes and runs todo done for you.
- If phase land reports a land conflict, run the todo stuck command it prints and report to the orchestrator; never resolve another task's conflict. If the land check fails in your own files, fix them, commit and run phase land again.
- After a successful land, report to the orchestrator (with Orca: worker_done), then run `phase leave {id}` as your very last command: it removes your worktree and branch and may end this session.
- Your task's verify check runs in TEST: never run `todo done` or `todo verify` yourself in CODE; phase land finishes the task with the check deferred. If a check fails during CODE, report it with `todo stuck` and do not debug it.
- If you cannot finish, run `todo stuck {id} --note \"<problem>\" --agent {agent}`.
";

/// Records the worker before its launch runs, with `unconfirmed: true` and no
/// worktree or branch, so a killed `phase dispatch` still leaves a record
/// (GitHub #82).
fn record_dispatch_started(store: &StateStore, pending: &DispatchRecord) -> Result<(), PhaseError> {
    let entry = JournalEntry::new(
        ORCHESTRATOR_ACTOR,
        "dispatch_started",
        json!({ "record": pending }),
    );
    let pending = pending.clone();
    store.mutate_locked_with_journal(entry, |state| {
        state.dispatches.push(pending);
        Ok(())
    })
}

fn matches_pending(record: &DispatchRecord, task_id: &str, agent_name: &str, at: &str) -> bool {
    record.task_id == task_id && record.agent_name == agent_name && record.at == at
}

/// Replaces the unconfirmed record written before launch with the complete
/// dispatch record and appends its `dispatch` journal entry under the lock.
fn record_dispatch(store: &StateStore, data: DispatchData) -> Result<Report, PhaseError> {
    let details = to_value(&data)?;
    let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "dispatch", details.clone());
    let record = data.record.clone();
    store.mutate_locked_with_journal(entry, |state| {
        if let Some(slot) = state.dispatches.iter_mut().rev().find(|existing| {
            matches_pending(existing, &record.task_id, &record.agent_name, &record.at)
        }) {
            *slot = record;
        } else {
            state.dispatches.push(record);
        }
        Ok(())
    })?;
    let id = &data.record.task_id;
    let human = render_dispatch(&data);
    Ok(Report::new("dispatch", details, human)
        .with_next(vec![format!("todo show {id}"), "phase status".to_owned()]))
}

/// Journals one failed launch attempt, removing `pending` from state in the
/// same mutation when a `dispatch_started` record was pushed before launch.
fn journal_failed_attempt(
    store: &StateStore,
    task_id: &str,
    spec: &AgentSpec,
    error: &str,
    next: Option<&str>,
    pending: Option<&DispatchRecord>,
) -> Result<(), PhaseError> {
    let entry = JournalEntry::new(
        ORCHESTRATOR_ACTOR,
        "dispatch_fallback",
        json!({
            "task_id": task_id,
            "runner": spec.runner.as_str(),
            "model": spec.model,
            "effort": effort_label(spec.effort),
            "error": error,
            "next_runner": next,
        }),
    );
    store.mutate_locked_with_journal(entry, |state| {
        if let Some(pending) = pending
            && let Some(pos) = state.dispatches.iter().rposition(|existing| {
                matches_pending(existing, &pending.task_id, &pending.agent_name, &pending.at)
            })
        {
            state.dispatches.remove(pos);
        }
        Ok(())
    })
}

fn fallback_reason(failed: &[FailedAttempt]) -> Option<String> {
    if failed.is_empty() {
        return None;
    }
    Some(
        failed
            .iter()
            .map(|attempt| format!("{}: {}", attempt.runner, attempt.error))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

fn all_failed_error(task_id: &str, failed: &[FailedAttempt], needs_orca: bool) -> PhaseError {
    let mut message = format!("no worker could be started for {task_id}:");
    for attempt in failed {
        message.push_str(&format!(
            "\n  - {} {} ({}): {}",
            attempt.runner, attempt.model, attempt.effort, attempt.error
        ));
    }
    let hint = if needs_orca {
        "check `orca agent installed` and the launch errors above, then dispatch again"
    } else {
        "check the installed_check and launch errors above, then dispatch again"
    };
    PhaseError::gate_refused(message)
        .with_hint(hint)
        .with_fix(format!("phase dispatch {task_id}"))
}

fn render_dispatch(data: &DispatchData) -> String {
    let record = &data.record;
    let model_effort = format_model_effort(&record.model, &record.effort);
    let mut human = format!(
        "Dispatched {} (level {}) to {} {model_effort}.\n\
         todo agent name: {}\n\
         work order: {}",
        record.task_id, record.level, record.runner, record.agent_name, data.brief
    );
    if let Some(id) = &data.orca_dispatch_id {
        human.push_str(&format!("\nOrca dispatch: {id}"));
    }
    if let Some(path) = &record.worktree_path {
        match &record.branch {
            Some(branch) => human.push_str(&format!("\nworktree: {path} ({branch})")),
            None => human.push_str(&format!("\nworktree: {path}")),
        }
    }
    if let Some(warning) = &data.warning {
        human.push_str(&format!("\nwarning: {warning}"));
    }
    for id in &data.cleaned_up {
        human.push_str(&format!("\nCleaned up the worktree of {id} (landed)."));
    }
    for attempt in &data.failed_attempts {
        human.push_str(&format!(
            "\nFell back from {} {}: {}",
            attempt.runner, attempt.model, attempt.error
        ));
    }
    human
}

// ---------------------------------------------------------------------------
// model
// ---------------------------------------------------------------------------

/// One candidate as `phase model` prints it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CandidateData {
    /// The runner.
    pub runner: String,
    /// The exact model id.
    pub model: String,
    /// The effort.
    pub effort: String,
    /// The todo agent name the worker would get.
    pub agent_name: String,
}

/// What `phase model` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelData {
    /// The task ID.
    pub task_id: String,
    /// The task title.
    pub title: String,
    /// The task's todo level.
    pub level: u8,
    /// The worker `phase dispatch` would try first.
    pub selected: CandidateData,
    /// The workers it would fall back to, in order.
    pub fallbacks: Vec<CandidateData>,
    /// Dispatches per runner in the current cycle.
    pub usage: BTreeMap<String, u32>,
}

fn model<T>(args: &ModelArgs, repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: DispatchTodo + ?Sized,
{
    let state = StateStore::from_repo(repo).read_unlocked()?;
    let config = preview_config(repo, &state)?;
    let task = todo.task(args.id.trim())?;
    let candidates = ordered_candidates(&task, &config, &state, None)?;
    let mut described = candidates.iter().map(|spec| CandidateData {
        runner: spec.runner.as_str().to_owned(),
        model: spec.model.clone(),
        effort: effort_label(spec.effort).to_owned(),
        agent_name: agent_name(&task.id, spec.runner),
    });
    let Some(selected) = described.next() else {
        return Err(PhaseError::gate_refused(format!(
            "no workers are allowed for {}",
            task.id
        )));
    };
    let data = ModelData {
        task_id: task.id.clone(),
        title: task.title.clone(),
        level: task.difficulty.unwrap_or_default(),
        selected,
        fallbacks: described.collect(),
        usage: cycle_usage(&state)
            .into_iter()
            .map(|(runner, count)| (runner.as_str().to_owned(), count))
            .collect(),
    };
    let human = render_model(&data);
    let next = vec![format!("phase dispatch {}", data.task_id)];
    Ok(Report::new("model", to_value(&data)?, human).with_next(next))
}

fn render_model(data: &ModelData) -> String {
    let describe =
        |c: &CandidateData| format!("{} {}", c.runner, format_model_effort(&c.model, &c.effort));
    let mut human = format!(
        "{} (level {}): {}\ntodo agent name: {}",
        data.task_id,
        data.level,
        describe(&data.selected),
        data.selected.agent_name
    );
    if data.fallbacks.is_empty() {
        human.push_str("\nfallbacks: none");
    } else {
        let list = data
            .fallbacks
            .iter()
            .map(describe)
            .collect::<Vec<_>>()
            .join(", then ");
        human.push_str(&format!("\nfallbacks: {list}"));
    }
    human
}

/// The config `phase model` previews with: the accepted copy when it exists,
/// else the working phase.toml.
fn preview_config(repo: &Repo, state: &CycleState) -> Result<CompiledConfig, PhaseError> {
    if is_active(state.phase) {
        return Ok(cycle_config(repo)?.with_frozen_levels(&state.agent_levels));
    }
    if let Some(accepted) = accepted::load_accepted(repo)? {
        return Ok(accepted);
    }
    config::load_discovered(repo.root())?.ok_or_else(|| {
        PhaseError::config_error("no phase.toml found in repository")
            .with_hint("run `phase init` to create phase.toml")
            .with_fix("phase init")
    })
}

// ---------------------------------------------------------------------------
// shared checks
// ---------------------------------------------------------------------------

/// The allowed workers of the task's level in the order to try.
fn ordered_candidates(
    task: &TaskInfo,
    config: &CompiledConfig,
    state: &CycleState,
    requested: Option<Runner>,
) -> Result<Vec<AgentSpec>, PhaseError> {
    let candidates = task
        .difficulty
        .map(|level| config.agents_for_level(level))
        .unwrap_or_default();
    select(
        &task.id,
        task.difficulty,
        candidates,
        &cycle_usage(state),
        requested,
    )
}

/// Dispatches per runner in the current cycle; empty when no cycle is running.
fn cycle_usage(state: &CycleState) -> BTreeMap<Runner, u32> {
    let mut usage = BTreeMap::new();
    if !is_active(state.phase) {
        return usage;
    }
    for record in &state.dispatches {
        if let Some(runner) = Runner::ALL
            .into_iter()
            .find(|runner| runner.as_str().eq_ignore_ascii_case(&record.runner))
        {
            *usage.entry(runner).or_insert(0) += 1;
        }
    }
    usage
}

const fn config_runner(runner: cli::Runner) -> Runner {
    match runner {
        cli::Runner::Claude => Runner::Claude,
        cli::Runner::Antigravity => Runner::Antigravity,
    }
}

/// Workers start only while code and tests are being written or run.
fn refuse_outside_code_and_test(phase: PhaseKind) -> Result<(), PhaseError> {
    match phase {
        PhaseKind::Code | PhaseKind::Test => Ok(()),
        PhaseKind::Off => Err(
            PhaseError::gate_refused("no active cycle; the phase is OFF")
                .with_hint("start a cycle before dispatching workers")
                .with_fix("phase start"),
        ),
        other => Err(PhaseError::gate_refused(format!(
            "phase dispatch runs only in CODE and TEST; the cycle is in {other}"
        ))
        .with_hint("return to CODE with `phase back` to work on a task again")
        .with_fix("phase status")),
    }
}

/// A milestone is not a task a worker can do: its own tasks are dispatched
/// instead (T-137).
fn check_not_milestone(task: &TaskInfo) -> Result<(), PhaseError> {
    if !task.is_milestone {
        return Ok(());
    }
    let id = &task.id;
    Err(
        PhaseError::gate_refused(format!("{id} is a milestone; dispatch its tasks instead"))
            .with_fix(format!("todo list --milestone {id}")),
    )
}

/// The task must be in this cycle's scope, not deferred, and open.
fn check_dispatchable(task: &TaskInfo, state: &CycleState, again: bool) -> Result<(), PhaseError> {
    let id = &task.id;
    if !gates::is_in_scope(task, state) {
        return Err(
            PhaseError::gate_refused(format!("{id} is outside this cycle's scope"))
                .with_hint("dispatch only tasks in the scope frozen at `phase start`")
                .with_fix("phase status"),
        );
    }
    if gates::is_deferred(id, state) {
        return Err(
            PhaseError::gate_refused(format!("{id} is deferred out of this cycle"))
                .with_hint("a deferred task waits for the next cycle")
                .with_fix("phase status"),
        );
    }
    match task.status.as_str() {
        "open" => match task.waiting_on.first() {
            None => check_not_awaiting_worker(id, state, again),
            Some(first) => Err(PhaseError::gate_refused(format!(
                "{id} waits for {}, which {} not done yet",
                task.waiting_on.join(", "),
                if task.waiting_on.len() == 1 {
                    "is"
                } else {
                    "are"
                }
            ))
            .with_hint("dispatch it after its dependencies are done")
            .with_fix(format!("todo show {first}"))),
        },
        "claimed" => {
            let owner = task.owner.as_deref().unwrap_or("another agent");
            Err(PhaseError::gate_refused(format!(
                "{id} is already claimed by {owner}; a worker has it"
            ))
            .with_hint("wait for that worker to finish or release the task")
            .with_fix(format!("todo show {id}")))
        }
        other => Err(PhaseError::gate_refused(format!(
            "{id} is {other}; only open tasks can be dispatched"
        ))
        .with_fix(format!("todo show {id}"))),
    }
}

/// An open task that its dispatched worker has not claimed yet is refused
/// (T-191): that worker has it, and a second dispatch would start another worker
/// under the same todo agent name. `--again` skips this for a worker that
/// stopped or gave the task back.
fn check_not_awaiting_worker(id: &str, state: &CycleState, again: bool) -> Result<(), PhaseError> {
    if again {
        return Ok(());
    }
    let Some(record) = gates::awaiting_dispatched_worker(id, state) else {
        return Ok(());
    };
    Err(PhaseError::gate_refused(format!(
        "{id} was dispatched at {} as {} and has not claimed it yet; wait for that worker, or run phase dispatch {id} --again if it stopped",
        record.at, record.agent_name
    ))
    .with_fix(format!("todo show {id}")))
}

/// The task ID names the work order file, so it must be a plain name.
fn check_task_id(id: &str) -> Result<(), PhaseError> {
    let plain = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.');
    if plain {
        Ok(())
    } else {
        Err(PhaseError::invalid_args(format!(
            "task ID `{id}` is not a plain name of letters, digits, `-`, `_` and `.`"
        )))
    }
}

/// The accepted phase.toml frozen at `phase start` (DEC-017).
fn cycle_config(repo: &Repo) -> Result<CompiledConfig, PhaseError> {
    accepted::load_accepted(repo)?.ok_or_else(|| {
        PhaseError::config_error("no accepted phase.toml; the cycle has no frozen config")
            .with_hint(
                "stop this cycle with `phase off --reason \"<why>\"`, then run `phase start`",
            )
            .with_fix("phase start")
    })
}

// ---------------------------------------------------------------------------
// Orca
// ---------------------------------------------------------------------------

/// The runner ids `orca agent installed` lists. Refuses without Orca.
fn installed_runners(options: &RunOptions) -> Result<Vec<String>, PhaseError> {
    let outcome = run_shell(ORCA_INSTALLED_COMMAND, options)?;
    if outcome.command_not_found() {
        return Err(PhaseError::prereq_missing(
            "Orca is not available: `orca` was not found on PATH",
        )
        .with_hint(
            "install Orca and make sure the `orca` CLI is on PATH; phase dispatch starts every worker through Orca (DEC-016)",
        )
        .with_fix("orca agent installed"));
    }
    if !outcome.success() {
        return Err(PhaseError::command_failed(format!(
            "`{ORCA_INSTALLED_COMMAND}` exited with code {}: {}",
            outcome.exit_code,
            last_output_line(&outcome)
        ))
        .with_hint("start Orca and check that `orca agent installed` lists your runners"));
    }
    Ok(parse_installed(&outcome.stdout))
}

/// Reads the runner ids from `orca agent installed` output: the `id` of each
/// agent in the JSON form, or the first word of each line in the text form.
pub fn parse_installed(stdout: &str) -> Vec<String> {
    if let Some(json) = parse_json(stdout) {
        let agents = json
            .pointer("/result/agents")
            .or_else(|| json.get("agents"))
            .and_then(Value::as_array);
        if let Some(agents) = agents {
            return agents
                .iter()
                .filter_map(|agent| match agent {
                    Value::String(id) => Some(id.clone()),
                    other => other.get("id").and_then(Value::as_str).map(str::to_owned),
                })
                .map(|id| id.to_ascii_lowercase())
                .collect();
        }
    }
    stdout
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The Orca dispatch ID in a launch's JSON output: a `dispatchId` or
/// `dispatch_id` key, the `id` of a `dispatch` object, or any string that
/// starts with `ctx_`.
pub fn find_dispatch_id(json: &Value) -> Option<String> {
    find_key(json).or_else(|| find_ctx_string(json))
}

fn find_key(json: &Value) -> Option<String> {
    match json {
        Value::Object(map) => {
            for key in ["dispatchId", "dispatch_id"] {
                if let Some(Value::String(id)) = map.get(key) {
                    return Some(id.clone());
                }
            }
            if let Some(Value::String(id)) = map.get("dispatch").and_then(|d| d.get("id")) {
                return Some(id.clone());
            }
            map.values().find_map(find_key)
        }
        Value::Array(items) => items.iter().find_map(find_key),
        _ => None,
    }
}

fn find_ctx_string(json: &Value) -> Option<String> {
    match json {
        Value::String(text) if text.starts_with("ctx_") => Some(text.clone()),
        Value::Object(map) => map.values().find_map(find_ctx_string),
        Value::Array(items) => items.iter().find_map(find_ctx_string),
        _ => None,
    }
}

/// Parses command output as JSON: the whole text, or else its last line that
/// parses.
fn parse_json(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    serde_json::from_str(trimmed).ok().or_else(|| {
        trimmed
            .lines()
            .rev()
            .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .filter(Value::is_object)
    })
}

fn json_error_message(json: &Value) -> String {
    json.get("error")
        .and_then(|error| {
            error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| error.as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| "no error message".to_owned())
}

fn last_output_line(outcome: &RunOutcome) -> String {
    let last = |text: &str| {
        text.lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    };
    last(&outcome.stderr)
        .or_else(|| last(&outcome.stdout))
        .unwrap_or_else(|| "no output".to_owned())
}

fn to_value<S: Serialize>(data: &S) -> Result<Value, PhaseError> {
    serde_json::to_value(data).map_err(|error| {
        PhaseError::command_failed(format!("failed to serialize the dispatch report: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values<'a>(brief: &'a Path, title: &'a str) -> LaunchValues<'a> {
        LaunchValues {
            runner: "claude",
            model: "claude-opus-5-5",
            effort: Some("high"),
            brief,
            repo: Path::new("/repo"),
            id: "T-042",
            title,
        }
    }

    #[test]
    fn default_template_renders_every_placeholder() {
        let brief = Path::new("/repo/.git/phase/briefs/T-042.md");
        let command = render_launch(
            config::DEFAULT_LAUNCH_TEMPLATE,
            &values(brief, "Implement dispatch"),
        );
        assert_eq!(
            command,
            "orca orchestration worker-start --agent claude --model claude-opus-5-5 --effort high --spec-file /repo/.git/phase/briefs/T-042.md --task-title \"T-042: Implement dispatch\" --worktree new-child --repo path:/repo --name t-042 --json"
        );
    }

    #[test]
    fn missing_effort_removes_effort_flag_forms() {
        let brief = Path::new("/repo/.git/phase/briefs/T-042.md");
        let vals = LaunchValues {
            runner: "antigravity",
            model: "gemini-4-neon-xhigh",
            effort: None,
            brief,
            repo: Path::new("/repo"),
            id: "T-042",
            title: "Implement dispatch",
        };
        let command = render_launch(config::DEFAULT_LAUNCH_TEMPLATE, &vals);
        assert_eq!(
            command,
            "orca orchestration worker-start --agent antigravity --model gemini-4-neon-xhigh --spec-file /repo/.git/phase/briefs/T-042.md --task-title \"T-042: Implement dispatch\" --worktree new-child --repo path:/repo --name t-042 --json"
        );
        assert!(!command.contains("--effort"));

        let eq_template =
            "orca worker-start --agent {runner} --model={model} --effort={effort} --json";
        assert_eq!(
            render_launch(eq_template, &vals),
            "orca worker-start --agent antigravity --model=gemini-4-neon-xhigh --json"
        );

        let no_effort_template = "orca worker-start --agent {runner} --model {model}";
        assert_eq!(
            render_launch(no_effort_template, &vals),
            "orca worker-start --agent antigravity --model gemini-4-neon-xhigh"
        );
    }

    #[test]
    fn values_are_not_expanded_twice_and_unknown_braces_stay() {
        let brief = Path::new("b.md");
        let command = render_launch("x {title} {nope} {", &values(brief, "say {model}"));
        assert_eq!(command, "x say {model} {nope} {");
    }

    #[test]
    fn repo_placeholder_is_the_main_checkout_and_quoted_when_needed() {
        let brief = Path::new("b.md");
        let mut vals = values(brief, "t");
        vals.repo = Path::new("/a b/main");
        assert_eq!(
            render_launch("--repo path:{repo}", &vals),
            "--repo path:\"/a b/main\""
        );
        vals.repo = Path::new("/main");
        assert_eq!(
            render_launch("--repo path:{repo}", &vals),
            "--repo path:/main"
        );
    }

    #[test]
    fn title_loses_shell_characters_and_paths_with_spaces_are_quoted() {
        assert_eq!(shell_safe_title("a \"b\" 50% $x\n"), "a 'b' 50 x");
        assert_eq!(quote_path(Path::new("/a b/c.md")), "\"/a b/c.md\"");
        assert_eq!(quote_path(Path::new("/a/c.md")), "/a/c.md");
    }

    #[test]
    fn installed_runners_parse_from_json_and_text() {
        let json = r#"{"ok":true,"result":{"agents":[{"id":"claude"},{"id":"antigravity"}]}}"#;
        assert_eq!(parse_installed(json), vec!["claude", "antigravity"]);
        let text = "claude               Claude\nantigravity          Antigravity\n";
        assert_eq!(parse_installed(text), vec!["claude", "antigravity"]);
    }

    #[test]
    fn dispatch_id_is_found_in_several_shapes() {
        let shapes = [
            json!({"result": {"dispatchId": "ctx_1"}}),
            json!({"result": {"dispatch": {"id": "ctx_1"}}}),
            json!({"result": {"worker": {"handle": "x", "ref": "ctx_1"}}}),
        ];
        for shape in shapes {
            assert_eq!(find_dispatch_id(&shape).as_deref(), Some("ctx_1"));
        }
        assert_eq!(find_dispatch_id(&json!({"ok": true})), None);
    }

    #[test]
    fn receipt_worktree_is_found_in_several_shapes() {
        let nested = json!({"ok": true, "result": {"worktree": {
            "path": "C:/work/t-042", "branch": "refs/heads/user/t-042"}}});
        assert_eq!(
            receipt_worktree(&nested),
            Some(("C:/work/t-042".to_owned(), Some("user/t-042".to_owned())))
        );
        let flat = json!({"result": {"worktreePath": "/w/t-042", "branch": "t-042"}});
        assert_eq!(
            receipt_worktree(&flat),
            Some(("/w/t-042".to_owned(), Some("t-042".to_owned())))
        );
        let no_branch = json!({"worktree_path": "/w/t-042"});
        assert_eq!(
            receipt_worktree(&no_branch),
            Some(("/w/t-042".to_owned(), None))
        );
        assert_eq!(
            receipt_worktree(&json!({"ok": true, "worktree": "x"})),
            None
        );
    }

    #[test]
    fn task_ids_must_be_plain_names() {
        assert!(check_task_id("T-042").is_ok());
        assert!(check_task_id("../x").is_err());
        assert!(check_task_id("a/b").is_err());
        assert!(check_task_id("").is_err());
    }
}
