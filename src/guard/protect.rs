//! Guard protection rules (T-038): the obvious ways an agent could switch
//! enforcement off, start a task worker without `phase dispatch`, or tamper
//! with the rules, the state or the hook config (DEC-015, DEC-016, DEC-017).
//!
//! [`evaluate_protect`] runs before the per-phase rules in every phase,
//! `OFF` and `DONE` included, whenever an accepted config exists. It checks
//! five things and returns the first refusal (the queue variables of item 5 are
//! checked after item 2):
//!
//! 1. Owner-only commands: a shell command that runs `phase off`,
//!    `phase set ... --force`, `phase repair`, `phase config accept`,
//!    `phase baseline accept`, `phase hooks uninstall` or
//!    `phase queue free-screen` is refused where it is run, also when it runs
//!    through a wrapper such as `cmd /c`, `bash -c`, `Start-Process` or
//!    `orca terminal send`. Text inside the argument of any other program, such
//!    as a `todo add` description or a commit message, is allowed (DEC-036).
//! 2. Direct worker launches: a subagent whose prompt or description names a
//!    todo task ID, and an `orca` worker launch that names one. The only way to
//!    start a task worker is `phase dispatch <id>`.
//! 3. The state folder `<git-common-dir>/phase/`: any edit under it, and any
//!    shell command that names it.
//! 4. Frozen rules: an edit of `phase.toml` while a cycle is active, and an edit
//!    of a harness hook config that would remove the phase guard.
//! 5. The machine queue: while a cycle runs, a shell command that sets
//!    `PHASE_QUEUE_DIR` or `PHASE_QUEUE_TOKEN` (DEC-069).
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
use crate::state::PhaseKind;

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

/// Decides whether the protection rules allow `action`.
#[must_use]
pub fn evaluate_protect(action: &HookAction, ctx: &ProtectContext<'_>) -> Decision {
    match action {
        HookAction::ShellCommand { tool, command } => {
            let decision = owner_only(command, crate::guard::rules::tool_dialect(tool));
            if decision.is_block() {
                return decision;
            }
            let decision = worker_launch_command(command);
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
        } => worker_launch_subagent(prompt, description),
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

/// The owner-only command a segment runs, if any.
///
/// `words` starts at the `phase` binary. Global flags (`--json`, `--dir
/// <path>`) are skipped to find the subcommand.
fn owner_command(words: &[String]) -> Option<&'static str> {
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
    // The next word that is not a flag, for `config <x>` and `hooks <x>`.
    let next_word = rest.iter().find(|word| !is_flag(word)).map(|w| w.as_str());
    match subcommand? {
        "off" => Some("phase off"),
        "repair" => Some("phase repair"),
        "set" if rest.iter().any(|word| word.as_str() == "--force") => Some("phase set --force"),
        "config" if next_word == Some("accept") => Some("phase config accept"),
        "baseline" if next_word == Some("accept") => Some("phase baseline accept"),
        "hooks" if next_word == Some("uninstall") => Some("phase hooks uninstall"),
        "queue" if next_word == Some("free-screen") => Some("phase queue free-screen"),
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
/// `phase config accept`, `phase baseline accept`, `phase hooks uninstall` and
/// `phase queue free-screen`
/// anywhere in the text.
///
/// This judges every word of `text`, so it is used only where the text cannot
/// be split into command starts, and for the arguments of a program that runs
/// its text (see [`owner_only`]).
fn owner_only_anywhere(text: &str) -> Decision {
    for words in segments(text) {
        for (index, word) in words.iter().enumerate() {
            if program_name(word) != "phase" {
                continue;
            }
            if let Some(owner_command) = owner_command(&words[index..]) {
                return owner_refusal(owner_command);
            }
        }
    }
    Decision::Allow
}

/// Denies an owner-only command that `command` runs (DEC-036).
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
fn owner_only(command: &str, dialect: Dialect) -> Decision {
    let Some(starts) = shell::command_starts_in(command, dialect) else {
        return owner_only_anywhere(command);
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
                let decision = owner_only_anywhere(start);
                if decision.is_block() {
                    return decision;
                }
            }
            "start-process" | "wsl" => {
                let decision = owner_only_anywhere(start);
                if decision.is_block() {
                    return decision;
                }
            }
            "phase" => {
                if let Some(owner_command) = owner_command(&words) {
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
// Machine queue (DEC-069)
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
    if matches!(phase, PhaseKind::Off | PhaseKind::Done) {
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

/// The first todo task ID in `text`: `T-` and at least one digit, in any case,
/// not preceded by a letter or digit. Returns it in upper case, e.g. `T-038`.
fn find_task_id(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for (start, _) in text.char_indices() {
        let Some(&first) = bytes.get(start) else {
            continue;
        };
        if !first.eq_ignore_ascii_case(&b'T') || bytes.get(start + 1) != Some(&b'-') {
            continue;
        }
        if start > 0 {
            let before = bytes[start - 1];
            if before.is_ascii_alphanumeric() {
                continue;
            }
        }
        let digits = bytes[start + 2..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits > 0 {
            return Some(format!("T-{}", &text[start + 2..start + 2 + digits]));
        }
    }
    None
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

/// Denies a Claude Code `Agent` or `Task` call that names a task ID.
fn worker_launch_subagent(prompt: &str, description: &str) -> Decision {
    match find_task_id(prompt).or_else(|| find_task_id(description)) {
        Some(id) => direct_launch(&id),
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
/// `orca worktree create --agent` when the command names a task ID.
///
/// `worker-start` and `agent launch` start a worker whether or not `--agent`
/// is given (a default runner is used), so they are refused on the task ID
/// alone. `worktree create` only starts a worker with `--agent`; without it,
/// it is the plain creation of a worktree and stays allowed.
fn worker_launch_command(command: &str) -> Decision {
    let Some(id) = find_task_id(command) else {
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
            return direct_launch(&id);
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

    let cycle_active = matches!(
        ctx.phase,
        PhaseKind::Code | PhaseKind::Test | PhaseKind::Build | PhaseKind::LiveTest
    );
    if cycle_active {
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
