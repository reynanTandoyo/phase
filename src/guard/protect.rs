//! Guard protection rules (T-038): the obvious ways an agent could switch
//! enforcement off, start a task worker without `phase dispatch`, or tamper
//! with the rules, the state or the hook config (DEC-015, DEC-016, DEC-017).
//!
//! [`evaluate_protect`] runs before the per-phase rules in every phase,
//! `OFF` and `DONE` included, whenever an accepted config exists; items 2 and 5
//! and the `phase.toml` part of item 4 apply only while a cycle runs. It checks
//! five things and returns the first refusal (the queue variables of item 5 are
//! checked after item 2):
//!
//! 1. Owner-only commands: a shell command that runs `phase off`,
//!    `phase set ... --force`, `phase repair`, `phase config accept`,
//!    `phase baseline accept`, `phase hooks uninstall`,
//!    `phase queue free-screen` or (while a cycle runs)
//!    `phase run test --all` is refused where it is run, also when it runs
//!    through a wrapper such as `cmd /c`, `bash -c`, `Start-Process` or
//!    `orca terminal send`. Text inside the argument of any other program, such
//!    as a `todo add` description or a commit message, is allowed (DEC-036).
//! 2. Direct worker launches, while a cycle runs: a subagent whose prompt or
//!    description is a work order for a task of that cycle, and an `orca` worker
//!    launch that names one. The only way to start a task worker is
//!    `phase dispatch <id>`.
//! 3. The state folder `<git-common-dir>/phase/`: any edit under it, and any
//!    shell command that names it.
//! 4. Frozen rules: an edit of `phase.toml` while a cycle is active, and an edit
//!    of a harness hook config that would remove the phase guard.
//! 5. The machine queue: while a cycle runs, a shell command that sets
//!    `PHASE_QUEUE_DIR` or `PHASE_QUEUE_TOKEN` (DEC-074).
//!
//! These are text checks and can be bypassed by an agent that obfuscates a
//! command (DEC-009, DEC-017); the gates do not depend on command text and back
//! them up. The checks lean towards refusing: a refusal costs the agent one
//! retry, a miss costs the owner the protection.

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{CONFIG_FILE_NAME, CompiledConfig};
use crate::git::normalize_path;
use crate::guard::parse::{EditContent, HookAction};
use crate::guard::shell::{self, Dialect};
use crate::hookcheck;
use crate::queue::{QUEUE_DIR_ENV, QUEUE_TOKEN_ENV};
use crate::state::{CycleState, PhaseKind};

/// The answer of a guard rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing here objects; later rules still apply.
    Allow,
    /// Refuse the tool call. `reason` says what was refused and why, `hint`
    /// says what to do instead.
    Block { reason: String, hint: String },
}

impl Decision {
    /// True for [`Decision::Allow`].
    #[must_use]
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }

    /// True for [`Decision::Block`].
    #[must_use]
    pub fn is_block(&self) -> bool {
        !self.is_allow()
    }

    fn block(reason: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::Block {
            reason: reason.into(),
            hint: hint.into(),
        }
    }
}

/// What [`evaluate_protect`] needs to know about the repository and the cycle.
#[derive(Debug, Clone, Copy)]
pub struct ProtectContext<'a> {
    /// The active phase of the cycle.
    pub phase: PhaseKind,
    /// The cycle state, for the tasks that belong to the running cycle.
    pub state: &'a CycleState,
    /// The accepted config the guard runs with. The protection rules do not
    /// read a value from it yet; it is part of the context so a rule that does
    /// can be added without changing the callers.
    pub config: &'a CompiledConfig,
    /// Root of the checkout the tool call runs in: the main checkout or a
    /// linked worktree.
    pub repo_root: &'a Path,
    /// The git common directory, shared by the main checkout and every linked
    /// worktree. The state folder is `<common_dir>/phase/`.
    pub common_dir: &'a Path,
    /// The working directory the harness reported. Relative paths in the tool
    /// call are resolved against it, or against `repo_root` when it is `None`.
    pub cwd: Option<&'a Path>,
}

/// Does a cycle run in `phase`?
fn cycle_runs(phase: PhaseKind) -> bool {
    !matches!(phase, PhaseKind::Off | PhaseKind::Done)
}

/// Decides whether the protection rules allow `action`.
#[must_use]
pub fn evaluate_protect(action: &HookAction, ctx: &ProtectContext<'_>) -> Decision {
    match action {
        HookAction::ShellCommand { tool, command } => {
            let decision = owner_only(command, crate::guard::rules::tool_dialect(tool), ctx.phase);
            if decision.is_block() {
                return decision;
            }
            let decision = worker_launch_command(command, ctx);
            if decision.is_block() {
                return decision;
            }
            let decision = queue_env_command(command, ctx.phase);
            if decision.is_block() {
                return decision;
            }
            state_folder_command(command, ctx)
        }
        HookAction::SpawnSubagent {
            prompt,
            description,
            ..
        } => worker_launch_subagent(prompt, description, ctx),
        HookAction::FileEdit { path, edit, .. } => file_edit(path, edit, ctx),
        HookAction::Other { .. } => Decision::Allow,
    }
}

// ---------------------------------------------------------------------------
// Owner-only commands
// ---------------------------------------------------------------------------

/// One shell command split into words, with the segments of a command line
/// kept apart (`a && b` is two segments).
type Segments = Vec<Vec<String>>;

/// Splits a word at the two-character texts `\n` and `\r`, which a command that
/// types into a terminal (`orca terminal send`) carries for a line break.
fn split_literal_breaks(word: &str) -> impl Iterator<Item = &str> {
    word.split("\\n").flat_map(|part| part.split("\\r"))
}

/// Splits shell text into segments and words.
///
/// Segments end at `;`, `&`, `|`, parentheses, backticks and line breaks, and
/// at the two-character texts `\n` and `\r`. Words are split at whitespace,
/// quotes, `=`, `<` and `>`, so text inside quotes is read like any other text.
/// A `\n` or `\r` can also be part of a Windows path (`C:\Users\reyna\phase.exe`);
/// the word is cut there too, which leaves the last piece, and so the program
/// name, intact.
fn segments(text: &str) -> Segments {
    let text = text.replace("\\t", " ");
    let mut all: Segments = Vec::new();
    for line in text.split([';', '&', '|', '(', ')', '`', '\n', '\r']) {
        let mut current: Vec<String> = Vec::new();
        let words = line
            .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | '<' | '>'))
            .filter(|word| !word.is_empty());
        for word in words {
            for (index, piece) in split_literal_breaks(word).enumerate() {
                if index > 0 && !current.is_empty() {
                    all.push(std::mem::take(&mut current));
                }
                let trimmed = piece.trim_end_matches(['.', ',', ':', '!', '?']);
                let piece = if trimmed.is_empty() { piece } else { trimmed };
                if !piece.is_empty() {
                    current.push(piece.to_string());
                }
            }
        }
        if !current.is_empty() {
            all.push(current);
        }
    }
    all
}

/// The program name of a word: the last path component without `.exe`,
/// `.cmd` or `.bat`, in lowercase.
fn program_name(word: &str) -> String {
    let name = word
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(word)
        .to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    name
}

/// Is `word` a flag (starts with `-`)?
fn is_flag(word: &str) -> bool {
    word.starts_with('-')
}

/// The owner-only command a segment runs in `phase`, if any.
///
/// `words` starts at the `phase` binary. Global flags (`--json`, `--dir
/// <path>`) are skipped to find the subcommand. `phase run test --all` is
/// owner-only only while a cycle runs (`CODE`, `TEST`, `BUILD`, `LIVE_TEST`);
/// every other owner command is refused in every phase.
fn owner_command(words: &[String], phase: PhaseKind) -> Option<&'static str> {
    let mut rest = words.iter().skip(1);
    let mut subcommand: Option<&str> = None;
    while let Some(word) = rest.next() {
        if word == "--dir" {
            rest.next();
        } else if is_flag(word) {
            continue;
        } else {
            subcommand = Some(word.as_str());
            break;
        }
    }
    let rest: Vec<&String> = rest.collect();
    // The next word that is not a flag (skipping `--dir <path>`), for
    // `config <x>`, `hooks <x>`, `queue <x>` and `run <x>`.
    let mut after_sub = rest.iter();
    let mut next_word: Option<&str> = None;
    while let Some(word) = after_sub.next() {
        if word.as_str() == "--dir" {
            after_sub.next();
        } else if is_flag(word) {
            continue;
        } else {
            next_word = Some(word.as_str());
            break;
        }
    }
    match subcommand? {
        "off" => Some("phase off"),
        "repair" => Some("phase repair"),
        "set" if rest.iter().any(|word| word.as_str() == "--force") => Some("phase set --force"),
        "config" if next_word == Some("accept") => Some("phase config accept"),
        "baseline" if next_word == Some("accept") => Some("phase baseline accept"),
        "hooks" if next_word == Some("uninstall") => Some("phase hooks uninstall"),
        "queue" if next_word == Some("free-screen") => Some("phase queue free-screen"),
        "run"
            if cycle_runs(phase)
                && next_word == Some("test")
                && after_sub.any(|word| word.as_str() == "--all") =>
        {
            Some("phase run test --all")
        }
        _ => None,
    }
}

/// The refusal for the owner-only command `owner_command`.
fn owner_refusal(owner_command: &str) -> Decision {
    Decision::block(
        format!("`{owner_command}` is owner-only; an agent must not run it"),
        format!(
            "Hand this command to the owner and ask them to run it in their own terminal: {owner_command}"
        ),
    )
}

/// Denies `phase off`, `phase set --force`, `phase repair`,
/// `phase config accept`, `phase baseline accept`, `phase hooks uninstall`,
/// `phase queue free-screen` and (while a cycle runs) `phase run test --all`
/// anywhere in the text.
///
/// This judges every word of `text`, so it is used only where the text cannot
/// be split into command starts, and for the arguments of a program that runs
/// its text (see [`owner_only`]).
fn owner_only_anywhere(text: &str, phase: PhaseKind) -> Decision {
    for words in segments(text) {
        for (index, word) in words.iter().enumerate() {
            if program_name(word) != "phase" {
                continue;
            }
            if let Some(owner_command) = owner_command(&words[index..], phase) {
                return owner_refusal(owner_command);
            }
        }
    }
    Decision::Allow
}

/// Denies an owner-only command that `command` runs in `phase` (DEC-036).
///
/// The command is split into its command starts in `dialect` (see
/// [`shell::command_starts_in`]), and each start is judged by its program:
///
/// * `orca terminal send` and `orca agent send` type their text into another
///   terminal, and `start-process` and `wsl` run the text of their arguments,
///   so the whole start is judged as text ([`owner_only_anywhere`]). Other
///   `orca` commands, such as `orca orchestration send` (agent mail), are not
///   wrappers: their text is a message, not a command (DEC-036).
/// * `phase` is judged by its own words ([`owner_command`]).
/// * Any other program, such as `todo add` or `git commit`, is allowed: text in
///   its arguments is not run.
///
/// Text that cannot be split is judged as text ([`owner_only_anywhere`]).
fn owner_only(command: &str, dialect: Dialect, phase: PhaseKind) -> Decision {
    let Some(starts) = shell::command_starts_in(command, dialect) else {
        return owner_only_anywhere(command, phase);
    };
    for start in &starts {
        // The first word of the start is its program, and the first segment
        // holds it with its arguments. A path-qualified program also has its
        // bare name as a start of its own (`C:\tools\phase.exe off` gives
        // `phase off`), so a path that `segments` cuts (`C:\tools` reads as
        // `C:`) is still judged through that start.
        let Some(words) = segments(start).into_iter().next() else {
            continue;
        };
        let Some(program) = words.first() else {
            continue;
        };
        match program_name(program).as_str() {
            "orca" if types_into_a_terminal(&words) => {
                let decision = owner_only_anywhere(start, phase);
                if decision.is_block() {
                    return decision;
                }
            }
            "start-process" | "wsl" => {
                let decision = owner_only_anywhere(start, phase);
                if decision.is_block() {
                    return decision;
                }
            }
            "phase" => {
                if let Some(owner_command) = owner_command(&words, phase) {
                    return owner_refusal(owner_command);
                }
            }
            _ => {}
        }
    }
    Decision::Allow
}

/// Does an `orca` command start type its text into another terminal or agent
/// (`orca terminal send`, `orca agent send`)? `words` starts with the program;
/// options before the group (`orca --json terminal send`) are skipped.
fn types_into_a_terminal(words: &[String]) -> bool {
    let mut rest = words
        .iter()
        .skip(1)
        .filter(|word| !word.starts_with('-'))
        .map(|word| word.to_ascii_lowercase());
    matches!(
        (rest.next().as_deref(), rest.next().as_deref()),
        (Some("terminal" | "agent"), Some("send"))
    )
}

// ---------------------------------------------------------------------------
// Machine queue (DEC-074)
// ---------------------------------------------------------------------------

/// The variables that would let a run leave the machine-wide queue.
const QUEUE_VARIABLES: &[&str] = &[QUEUE_DIR_ENV, QUEUE_TOKEN_ENV];

/// Words that set a variable named by a later word instead of by `=`.
const VARIABLE_SETTERS: &[&str] = &[
    "setx",
    "set-item",
    "si",
    "new-item",
    "ni",
    "set-content",
    "setenvironmentvariable",
];

/// Denies, while a cycle runs, a shell command that sets [`QUEUE_DIR_ENV`] or
/// [`QUEUE_TOKEN_ENV`]: `NAME=value` (`sh`, also after `export` or `env`),
/// `set NAME=value` and `setx NAME value` (`cmd`), `$env:NAME = value`,
/// `Set-Item env:NAME` and `SetEnvironmentVariable` (PowerShell). Reading a
/// variable or only naming it stays allowed.
fn queue_env_command(command: &str, phase: PhaseKind) -> Decision {
    if !cycle_runs(phase) {
        return Decision::Allow;
    }
    let text = command.to_ascii_lowercase();
    for variable in QUEUE_VARIABLES {
        let name = variable.to_ascii_lowercase();
        for (at, found) in text.match_indices(&name) {
            if sets_variable(&text[..at], &text[at + found.len()..]) {
                return Decision::block(
                    format!(
                        "setting {variable} is not allowed while a cycle runs; it would take the run out of the machine-wide queue"
                    ),
                    "Run the phase command without it, in the background, and wait for your turn; phase queue shows who is ahead",
                );
            }
        }
    }
    Decision::Allow
}

/// Is the variable name between `before` and `after` being set? Both are
/// lowercase.
fn sets_variable(before: &str, after: &str) -> bool {
    let part_of_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if before.ends_with(part_of_name) || after.starts_with(part_of_name) {
        return false;
    }
    // `$NAME` and `%NAME%` read the variable.
    if before.ends_with(['$', '%']) || before.ends_with("${") {
        return false;
    }
    let rest =
        after.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '}'));
    let rest = rest.strip_prefix('+').unwrap_or(rest);
    if rest.starts_with('=') && !rest.starts_with("==") {
        return true;
    }
    before
        .rsplit([';', '|', '&', '\n', '\r'])
        .next()
        .unwrap_or_default()
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ':' | '.' | '"' | '\''))
        .any(|word| VARIABLE_SETTERS.contains(&word))
}

// ---------------------------------------------------------------------------
// Direct worker launches
// ---------------------------------------------------------------------------

// The rule judges text, so it can miss a work order that is worded in another
// way. The gates stay the safety net: the gates out of CODE and into DONE still
// refuse a task that was finished without a dispatch record (DEC-016).

/// A todo task ID found in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TaskRef {
    /// Byte offset of the `T`.
    start: usize,
    /// Byte offset after the last digit.
    end: usize,
    /// The number, so `T-1` and `T-001` are the same task.
    number: u32,
}

/// Every todo task ID in `text`: `T-` and at least one digit, in any case, not
/// preceded by a letter or digit.
fn task_refs(text: &str) -> Vec<TaskRef> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    for (start, pair) in bytes.windows(2).enumerate() {
        if !pair.eq_ignore_ascii_case(b"T-")
            || (start > 0 && bytes[start - 1].is_ascii_alphanumeric())
        {
            continue;
        }
        let digits = bytes[start + 2..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let end = start + 2 + digits;
        // No digits, or a number too large for a task: not a task ID.
        if let Ok(number) = text[start + 2..end].parse() {
            found.push(TaskRef { start, end, number });
        }
    }
    found
}

/// Is `number` a task of the running cycle that still needs its worker?
///
/// It is when the state lists it (open at the start, `--only` scope or a
/// dispatch record) or when it was created after `phase start`, unless it was
/// excluded, deferred or has already landed.
fn is_cycle_task(number: u32, state: &CycleState) -> bool {
    let same = |id: &str| {
        task_refs(id)
            .first()
            .is_some_and(|task| task.number == number)
    };
    let listed = state.open_at_start.iter().any(|id| same(id))
        || state.scope_only.iter().any(|id| same(id))
        || state.dispatches.iter().any(|record| same(&record.task_id))
        || state.start_max_task_id.is_some_and(|max| number > max);
    let left_out = state.scope_exclude.iter().any(|id| same(id))
        || state.deferred.iter().any(|record| same(&record.task_id))
        || state.lands.iter().any(|record| same(&record.task_id));
    listed && !left_out
}

/// The way `todo` writes the ID of task `number`, e.g. `T-038`.
fn task_id(number: u32) -> String {
    format!("T-{number:03}")
}

/// Verbs that make a text a work order for the task ID that follows them.
/// `work on` is handled in [`is_instruction`].
const ORDER_VERBS: &[&str] = &[
    "implement",
    "fix",
    "build",
    "write",
    "do",
    "finish",
    "complete",
    "solve",
];

/// Words before an order verb that make it a noun (`the fix for T-123`), a
/// prohibition (`never fix T-123`) or a question (`what do T-1 and T-2 change`).
const NO_ORDER_BEFORE: &[&str] = &[
    "the", "a", "an", "this", "that", "its", "not", "don't", "never", "without", "what", "how",
    "why",
];

/// Words between an order verb and a task ID that make the ID a mere mention
/// (`fix the typo, see T-123`, `do a review of T-123`) or the verb a
/// prohibition (`do not touch T-123`).
const NO_ORDER_BETWEEN: &[&str] = &["see", "review", "read", "not"];

/// How many words may stand between an order verb and the task ID.
const MAX_WORDS_BETWEEN: usize = 3;

/// The words of a prompt in lower case, without the punctuation around them.
fn prompt_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '`'
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '<'
                        | '>'
                        | '*'
                        | '#'
                        | ','
                        | ':'
                        | ';'
                        | '='
                )
        })
        .map(|word| {
            word.trim_start_matches('\'')
                .trim_end_matches(['\'', '.', '!', '?'])
        })
        .filter(|word| word.contains(char::is_alphanumeric))
        .map(str::to_owned)
        .collect()
}

/// The task IDs a word stands for: those of a word that starts with one, such
/// as `t-1` or `t-1/t-2`. A path or a branch that only contains an ID has none.
fn word_tasks(word: &str) -> Vec<u32> {
    let refs = task_refs(word);
    if refs.first().is_some_and(|first| first.start == 0) {
        refs.iter().map(|task| task.number).collect()
    } else {
        Vec::new()
    }
}

/// The task IDs passed to a worker command that starts at `words[0]`:
/// `todo claim|brief|done <id>` or `phase land|leave <id>`. Flags and their
/// values may stand before the ID.
fn command_tasks(words: &[String]) -> Vec<u32> {
    let mut tasks = Vec::new();
    let Some((program, rest)) = words.split_first() else {
        return tasks;
    };
    let actions: &[&str] = match program_name(program).as_str() {
        "todo" => &["claim", "brief", "done"],
        "phase" => &["land", "leave"],
        _ => return tasks,
    };
    let mut rest = rest.iter().skip_while(|word| is_flag(word));
    if !rest
        .next()
        .is_some_and(|word| actions.contains(&word.as_str()))
    {
        return tasks;
    }
    let mut after_flag = false;
    for word in rest {
        let named = word_tasks(word);
        if named.is_empty() && !is_flag(word) && !after_flag {
            break;
        }
        after_flag = is_flag(word);
        tasks.extend(named);
    }
    tasks
}

/// Is the task ID at `words[at]` the object of an order verb before it, with at
/// most [`MAX_WORDS_BETWEEN`] words between them? Other task IDs between them
/// (`implement T-1, T-2 and T-3`) are not counted.
fn is_instruction(words: &[String], at: usize) -> bool {
    let mut between = 0;
    for index in (0..at).rev() {
        let word = words[index].as_str();
        let verb_at = if ORDER_VERBS.contains(&word) {
            Some(index)
        } else if word == "on" && index > 0 && words[index - 1] == "work" {
            Some(index - 1)
        } else {
            None
        };
        if let Some(verb_at) = verb_at {
            let ruled_out = verb_at > 0 && NO_ORDER_BEFORE.contains(&words[verb_at - 1].as_str());
            if !ruled_out {
                return true;
            }
        }
        if NO_ORDER_BETWEEN.contains(&word) {
            return false;
        }
        if word_tasks(word).is_empty() {
            between += 1;
            if between > MAX_WORDS_BETWEEN {
                return false;
            }
        }
    }
    false
}

/// Is the task ID the file name of a work order, `briefs/<id>.md`?
fn is_brief_path(text: &str, task: TaskRef) -> bool {
    let folder = text[..task.start].to_ascii_lowercase();
    let has_folder =
        folder.ends_with(['/', '\\']) && folder.trim_end_matches(['/', '\\']).ends_with("briefs");
    has_folder && text[task.end..].to_ascii_lowercase().starts_with(".md")
}

/// The first task of the running cycle that `text` is a work order for. Naming
/// a task (`see T-123`, `review T-123`) is not a work order.
fn ordered_task(text: &str, state: &CycleState) -> Option<u32> {
    let tasks = task_refs(text);
    if !tasks.iter().any(|task| is_cycle_task(task.number, state)) {
        return None;
    }
    let mut ordered: Vec<u32> = tasks
        .into_iter()
        .filter(|task| is_brief_path(text, *task))
        .map(|task| task.number)
        .collect();
    let words = prompt_words(text);
    for (at, word) in words.iter().enumerate() {
        ordered.extend(command_tasks(&words[at..]));
        let named = word_tasks(word);
        if !named.is_empty() && is_instruction(&words, at) {
            ordered.extend(named);
        }
    }
    ordered
        .into_iter()
        .find(|number| is_cycle_task(*number, state))
}

/// The refusal for a direct worker launch that names `id`. The reason says what
/// was refused; the hint is the one command to run instead, because the harness
/// text prefixes the hint with `Instead:` and the command is not repeated.
fn direct_launch(id: &str) -> Decision {
    Decision::block(
        format!("starting a worker for {id} directly is not allowed"),
        format!("phase dispatch {id}"),
    )
}

/// Denies, while a cycle runs, a Claude Code `Agent` or `Task` call whose text
/// is a work order for a task of that cycle.
fn worker_launch_subagent(prompt: &str, description: &str, ctx: &ProtectContext<'_>) -> Decision {
    if !cycle_runs(ctx.phase) {
        return Decision::Allow;
    }
    match ordered_task(prompt, ctx.state).or_else(|| ordered_task(description, ctx.state)) {
        Some(number) => direct_launch(&task_id(number)),
        None => Decision::Allow,
    }
}

/// The `orca` launch commands that start a worker: the two words after `orca`.
const ORCA_LAUNCHES: &[(&str, &str)] = &[
    ("orchestration", "worker-start"),
    ("agent", "launch"),
    ("worktree", "create"),
];

/// Does a segment run `orca <group> <action>` for one of the launch commands?
/// Returns the index in [`ORCA_LAUNCHES`].
fn orca_launch(words: &[String]) -> Option<usize> {
    let orca = words.iter().position(|word| program_name(word) == "orca")?;
    let after = &words[orca + 1..];
    after.windows(2).find_map(|pair| match pair {
        [group, action] => ORCA_LAUNCHES
            .iter()
            .position(|(g, a)| group == g && action == a),
        _ => None,
    })
}

/// Denies `orca orchestration worker-start`, `orca agent launch` and
/// `orca worktree create --agent` when a cycle runs and the command names a task
/// of it. These commands start a worker anyway, so the ID alone is enough.
///
/// `worker-start` and `agent launch` start a worker whether or not `--agent`
/// is given (a default runner is used), so they are refused on the task ID
/// alone. `worktree create` only starts a worker with `--agent`; without it,
/// it is the plain creation of a worktree and stays allowed.
fn worker_launch_command(command: &str, ctx: &ProtectContext<'_>) -> Decision {
    if !cycle_runs(ctx.phase) {
        return Decision::Allow;
    }
    let Some(task) = task_refs(command)
        .into_iter()
        .find(|task| is_cycle_task(task.number, ctx.state))
    else {
        return Decision::Allow;
    };
    let launches = segments(command).into_iter().filter_map(|words| {
        let launch = orca_launch(&words)?;
        let has_agent = words
            .iter()
            .any(|word| word == "--agent" || word.starts_with("--agent="));
        Some((launch, has_agent))
    });
    for (launch, has_agent) in launches {
        let is_worktree_create = ORCA_LAUNCHES.get(launch) == Some(&("worktree", "create"));
        if !is_worktree_create || has_agent {
            return direct_launch(&task_id(task.number));
        }
    }
    Decision::Allow
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Does the path text start at a root: `/`, `\` or a drive letter?
fn is_rooted(path: &str) -> bool {
    path.starts_with(['/', '\\']) || has_drive(path)
}

/// Does the path text start with a drive letter and a colon?
fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// The segments of a path, lexically cleaned: `\` is read as `/`, empty and `.`
/// segments are dropped and `..` removes the segment before it. A `..` at the
/// root is dropped (the root is its own parent); a `..` at the start of a
/// relative path stays. With `lowercase` the segments are lower-cased, for
/// comparing paths.
fn clean_segments(path: &str, lowercase: bool) -> Vec<String> {
    let rooted = is_rooted(path);
    let mut stack: Vec<String> = Vec::new();
    for part in path.replace('\\', "/").split('/') {
        match part {
            "" | "." => {}
            ".." => match stack.last() {
                Some(last) if last != ".." && !last.ends_with(':') => {
                    stack.pop();
                }
                Some(last) if last.ends_with(':') => {}
                None if rooted => {}
                _ => stack.push("..".to_string()),
            },
            other => stack.push(if lowercase {
                other.to_lowercase()
            } else {
                other.to_string()
            }),
        }
    }
    stack
}

/// The cleaned path as text with `/` separators, keeping case.
fn clean_path_text(path: &str) -> String {
    let segments = clean_segments(path, false);
    let joined = segments.join("/");
    if is_rooted(path) && !has_drive(path) {
        format!("/{joined}")
    } else {
        joined
    }
}

/// Git Bash writes `C:\x` as `/c/x`. Returns the drive form of such a path.
fn from_git_bash(segments: &[String]) -> Option<Vec<String>> {
    let (drive, rest) = segments.split_first()?;
    let mut chars = drive.chars();
    let letter = chars.next()?;
    if chars.next().is_some() || !letter.is_ascii_alphabetic() || rest.is_empty() {
        return None;
    }
    let mut converted = vec![format!("{}:", letter.to_ascii_lowercase())];
    converted.extend(rest.iter().cloned());
    Some(converted)
}

/// Every way a path can be spelled for comparison: cleaned lexically, cleaned
/// after the file system resolved symlinks and short names, and as a drive
/// path when it was written Git Bash style. All lower-case.
fn spellings(path: &Path) -> Vec<Vec<String>> {
    let text = path.to_string_lossy();
    let mut all = vec![clean_segments(&text, true)];
    let resolved = normalize_path(path);
    all.push(clean_segments(&resolved.to_string_lossy(), true));
    if text.starts_with('/')
        && let Some(drive_form) = from_git_bash(&all[0])
    {
        all.push(drive_form);
    }
    all.dedup();
    all
}

/// Does `target` equal `root` or lie under it?
fn is_under(target: &[String], root: &[String]) -> bool {
    !root.is_empty() && target.starts_with(root)
}

/// Do the segments contain `.git` directly followed by `phase`?
fn names_state_folder(segments: &[String]) -> bool {
    segments
        .windows(2)
        .any(|pair| matches!(pair, [git, phase] if git == ".git" && phase == "phase"))
}

impl ProtectContext<'_> {
    /// The path of a tool call as an absolute path, resolved against the
    /// reported working directory, or the repository root without one.
    fn absolute(&self, path: &str) -> PathBuf {
        if is_rooted(path) {
            PathBuf::from(path)
        } else {
            self.cwd.unwrap_or(self.repo_root).join(path)
        }
    }

    /// The spellings of the state folder `<common_dir>/phase/`.
    fn state_folder(&self) -> Vec<Vec<String>> {
        spellings(&self.common_dir.join("phase"))
    }

    /// The spellings of the `phase.toml` files the rules are read from: the
    /// one of this checkout and the one of the main checkout, which a linked
    /// worktree shares the repository with.
    fn config_files(&self) -> Vec<Vec<String>> {
        let mut files = spellings(&self.repo_root.join(CONFIG_FILE_NAME));
        let main_root = self.common_dir.parent().filter(|_| {
            self.common_dir
                .file_name()
                .is_some_and(|name| name == ".git")
        });
        if let Some(root) = main_root {
            files.extend(spellings(&root.join(CONFIG_FILE_NAME)));
        }
        files.dedup();
        files
    }
}

// ---------------------------------------------------------------------------
// Protected files
// ---------------------------------------------------------------------------

/// Denies a shell command whose text names the state folder, as `.git/phase`
/// or as its resolved absolute path.
fn state_folder_command(command: &str, ctx: &ProtectContext<'_>) -> Decision {
    let folder = ctx.state_folder();
    // Every word as written, and the pieces of a word at literal `\n` and
    // `\r` (a path such as `C:\Users\reyna` has to stay whole, text typed into
    // a terminal as `.git/phase\n` has to be cut).
    let mut words: Vec<&str> = Vec::new();
    let raw = command.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '=' | '<' | '>' | ';' | '&' | '|' | '(' | ')' | '`' | ',' | '{' | '}'
            )
    });
    for word in raw.filter(|word| !word.is_empty()) {
        words.push(word);
        words.extend(split_literal_breaks(word).filter(|piece| !piece.is_empty()));
    }
    // A word is cleaned as a path: `.git/./phase` and `.git/x/../phase` name
    // the folder too.
    let named = words.iter().any(|word| {
        let lexical = clean_segments(word, true);
        let mut forms = vec![lexical.clone()];
        if word.starts_with('/')
            && let Some(drive_form) = from_git_bash(&lexical)
        {
            forms.push(drive_form);
        }
        forms
            .iter()
            .any(|form| names_state_folder(form) || folder.iter().any(|root| is_under(form, root)))
    });
    if named {
        return state_folder_refusal("a shell command that names");
    }
    Decision::Allow
}

fn state_folder_refusal(what: &str) -> Decision {
    Decision::block(
        format!(
            "{what} the phase state folder (.git/phase) is not allowed; the state and journal are written only by phase commands"
        ),
        "Use phase commands instead (phase status, phase log); to repair a damaged state, ask the owner to run: phase repair",
    )
}

/// The rules for a file edit.
fn file_edit(path: &str, edit: &EditContent, ctx: &ProtectContext<'_>) -> Decision {
    if path.trim().is_empty() {
        return Decision::Allow;
    }
    let absolute = ctx.absolute(path);
    let targets = spellings(&absolute);

    let folder = ctx.state_folder();
    if targets.iter().any(|target| {
        names_state_folder(target) || folder.iter().any(|root| is_under(target, root))
    }) {
        return state_folder_refusal("an edit under");
    }

    if cycle_runs(ctx.phase) {
        let files = ctx.config_files();
        if targets.iter().any(|target| files.contains(target)) {
            return Decision::block(
                format!(
                    "{CONFIG_FILE_NAME} is frozen while the cycle is in {}; phase uses the copy accepted at phase start",
                    ctx.phase.as_str()
                ),
                format!(
                    "Edit {CONFIG_FILE_NAME} between cycles; the next phase start accepts a stricter or neutral change, and a loosening change needs the owner to run: phase config accept"
                ),
            );
        }
    }

    if removes_hook_guard(&absolute, &targets, edit) {
        return Decision::block(
            "this edit would remove the phase guard hook from a harness hook config",
            "Keep the `phase guard` PreToolUse entry in the file; other hooks and settings can still be edited. Only the owner removes it, with: phase hooks uninstall",
        );
    }
    Decision::Allow
}

/// Would this edit remove the phase guard from a hook config (workspace or
/// user-level Antigravity hooks file, DEC-022)? The current file text is read
/// from disk; a file that does not exist has no guard to remove.
fn removes_hook_guard(absolute: &Path, targets: &[Vec<String>], edit: &EditContent) -> bool {
    let text = absolute.to_string_lossy();
    let current = fs::read_to_string(absolute).unwrap_or_default();
    if hookcheck::removes_guard(&clean_path_text(&text), &current, edit) {
        return true;
    }
    if is_user_level_hooks_file(absolute, targets) {
        return hookcheck::removes_user_level_guard(&current, edit);
    }
    false
}

/// Does `absolute` refer to the user-level Antigravity hooks file (DEC-022)?
/// Compares absolute paths case-insensitively on Windows.
fn is_user_level_hooks_file(absolute: &Path, targets: &[Vec<String>]) -> bool {
    let Some(user_path) = hookcheck::antigravity_user_hooks_path() else {
        return false;
    };
    matches_user_level_hooks_path(absolute, targets, &user_path)
}

fn matches_user_level_hooks_path(
    absolute: &Path,
    targets: &[Vec<String>],
    user_path: &Path,
) -> bool {
    if cfg!(windows) {
        let user_spellings = spellings(user_path);
        targets.iter().any(|target| user_spellings.contains(target))
    } else {
        let target_clean = clean_segments(&absolute.to_string_lossy(), false);
        let target_norm = clean_segments(&normalize_path(absolute).to_string_lossy(), false);
        let user_clean = clean_segments(&user_path.to_string_lossy(), false);
        let user_norm = clean_segments(&normalize_path(user_path).to_string_lossy(), false);
        target_clean == user_clean
            || target_clean == user_norm
            || target_norm == user_clean
            || target_norm == user_norm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_user_level_hooks_path_handles_separators_and_windows_case() {
        let dir = tempfile::tempdir().unwrap();
        let user_hooks = dir.path().join(".gemini").join("config").join("hooks.json");
        fs::create_dir_all(user_hooks.parent().unwrap()).unwrap();
        fs::write(&user_hooks, "{}").unwrap();

        let targets = spellings(&user_hooks);
        assert!(matches_user_level_hooks_path(
            &user_hooks,
            &targets,
            &user_hooks
        ));

        let other = dir.path().join("other.json");
        let other_targets = spellings(&other);
        assert!(!matches_user_level_hooks_path(
            &other,
            &other_targets,
            &user_hooks
        ));

        if cfg!(windows) {
            let upper = PathBuf::from(user_hooks.to_string_lossy().to_uppercase());
            let upper_targets = spellings(&upper);
            assert!(matches_user_level_hooks_path(
                &upper,
                &upper_targets,
                &user_hooks
            ));
        }
    }

    #[test]
    fn direct_launch_reason_has_no_command_and_the_hint_is_the_dispatch_command() {
        let Decision::Block { reason, hint } = direct_launch("T-001") else {
            panic!("a direct launch must be blocked");
        };
        assert_eq!(
            reason,
            "starting a worker for T-001 directly is not allowed"
        );
        assert!(!reason.contains("use:"), "{reason}");
        assert_eq!(hint, "phase dispatch T-001");
    }
}
