//! `phase guard`: the PreToolUse hook entry point (DEC-005, DEC-009, T-022).
//!
//! The harness pipes one tool call as JSON into stdin. The guard decides it in
//! this order and answers once:
//!
//! 1. Parse the payload ([`crate::guard::parse`]). A tool that is not a shell,
//!    edit or subagent tool is allowed at once, before any file or git access.
//! 2. Find the repository from the payload `cwd`, load the frozen
//!    `config.accepted.toml` (never the working `phase.toml`, DEC-017) and read
//!    the cycle state without a lock.
//! 3. Run the protection rules ([`crate::guard::protect`]) in every phase, then
//!    the per-phase rules ([`crate::guard::rules`]).
//!
//! A block is answered in the harness-native way: exit 0 with a
//! `hookSpecificOutput` JSON on stdout whose `permissionDecision` is `deny`
//! (Claude Code), or `{"decision":"deny","reason":"..."}` (Antigravity).
//! Claude Code treats exit 1 as non-blocking, and the guard must never return
//! the DEC-006 exit codes 1, 2 or 3, so a block is never an error exit.
//! An allow is exit 0 with no output.
//!
//! The guard fails open (exit 0 plus one stderr line) when it has no accepted
//! config or anything inside it goes wrong: malformed stdin, no git work tree,
//! an invalid config, unreadable or corrupt state. It never mutates state, never
//! runs the integrity check and never runs the prerequisite check, so it stays
//! fast and can never trap a session.

use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::accepted;
use crate::cli::{GuardArgs, GuardHarness};
use crate::cmd::{Ctx, Report};
use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::git::{Repo, normalize_path};
use crate::guard::parse::{HookAction, parse_hook_input};
use crate::guard::protect::{self, ProtectContext};
use crate::guard::rules;
use crate::guard::shell;
use crate::state::{CycleState, PhaseKind, StampOutcome, StateStore};

/// What the guard concluded about one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    /// Let the tool call run, silently.
    Allow,
    /// Let the tool call run, but say why the guard did not judge it.
    FailOpen(String),
    /// Refuse the tool call.
    Deny {
        reason: String,
        hint: String,
        is_shell: bool,
    },
}

/// Runs `phase guard`. Always succeeds: the answer is written here and the
/// process exits 0 (DEC-009).
pub fn run(args: &GuardArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let verdict = match read_stdin() {
        Ok(input) => judge(&input, &ctx.dir),
        Err(error) => Verdict::FailOpen(format!("cannot read the hook input ({error})")),
    };
    match &verdict {
        Verdict::Allow => {}
        Verdict::FailOpen(message) => warn(message),
        Verdict::Deny {
            reason,
            hint,
            is_shell,
        } => {
            let mut stdout = io::stdout().lock();
            // A closed stdout leaves nowhere to report to; the exit code stays 0.
            let _ = writeln!(stdout, "{}", denial(args.harness, reason, hint, *is_shell));
            let _ = stdout.flush();
        }
    }
    Ok(Report::silent())
}

fn read_stdin() -> io::Result<String> {
    let mut input = String::new();
    io::stdin().lock().read_to_string(&mut input)?;
    Ok(input)
}

/// Writes the one-line fail-open warning to stderr.
fn warn(message: &str) {
    // A closed stderr leaves nowhere to report to.
    let _ = writeln!(
        io::stderr().lock(),
        "phase guard: {}; allowing the tool call",
        one_line(message)
    );
}

/// `text` with every run of whitespace, line breaks included, folded to one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decides one tool call; any internal error becomes [`Verdict::FailOpen`].
fn judge(input: &str, fallback_dir: &Path) -> Verdict {
    match try_judge(input, fallback_dir) {
        Ok(verdict) => verdict,
        Err(error) => Verdict::FailOpen(error.to_string()),
    }
}

fn try_judge(input: &str, fallback_dir: &Path) -> Result<Verdict, PhaseError> {
    let parsed = parse_hook_input(input);
    if let HookAction::Other { tool } = &parsed.action {
        // An empty tool name means the payload was not understood. Any other
        // tool is not one the guard judges.
        return Ok(if tool.is_empty() {
            Verdict::FailOpen("cannot read the hook input as a tool call".to_owned())
        } else {
            Verdict::Allow
        });
    }

    let dir = working_dir(parsed.cwd.as_deref(), fallback_dir);
    let repo = Repo::discover(&dir)?;
    let Some(config) = accepted::load_accepted(&repo)? else {
        return Ok(Verdict::FailOpen(
            "no accepted phase.toml for this repository (the guard starts with `phase start`)"
                .to_owned(),
        ));
    };
    let state = StateStore::from_repo(&repo).read_unlocked()?;
    // Whether the payload named an absolute path, judged before a relative
    // path is resolved against `dir`: a relative path that climbs out of the
    // repository is still judged by the phase rules.
    let named_absolute = matches!(
        &parsed.action,
        HookAction::FileEdit { path, .. } if Path::new(path.trim()).is_absolute()
    );
    let action = absolute_edit_path(parsed.action, &dir);

    let is_shell = matches!(action, HookAction::ShellCommand { .. });

    let protect_ctx = ProtectContext {
        phase: state.phase,
        state: &state,
        config: &config,
        repo_root: repo.root(),
        common_dir: repo.common_dir(),
        cwd: Some(&dir),
    };
    if let protect::Decision::Block { reason, hint } =
        protect::evaluate_protect(&action, &protect_ctx)
    {
        return Ok(Verdict::Deny {
            reason,
            hint,
            is_shell,
        });
    }

    if state.phase == PhaseKind::LiveTest
        && named_absolute
        && let HookAction::FileEdit { path, .. } = &action
        && outside_every_checkout(path, &repo)
    {
        // Not a file of this repository: LIVE_TEST guards only its checkouts.
        return Ok(Verdict::Allow);
    }

    let fresh = test_stamp_is_fresh(&action, &config, &state, &repo);
    match rules::evaluate(&action, state.phase, &config, &state, fresh, repo.root()) {
        rules::Decision::Allow => Ok(Verdict::Allow),
        rules::Decision::Block { reason, hint } => Ok(Verdict::Deny {
            reason,
            hint,
            is_shell,
        }),
    }
}

/// True when the absolute `path` lies in none of the checkouts of `repo`: the
/// main checkout and every linked worktree (T-075). The current checkout is
/// tried first, so git is asked for the worktree list only for a path outside
/// it. When git cannot list the worktrees, only the current checkout counts.
fn outside_every_checkout(path: &str, repo: &Repo) -> bool {
    if rules::is_inside(path, repo.root()) {
        return false;
    }
    match repo.worktrees() {
        Ok(worktrees) => !worktrees
            .iter()
            .any(|worktree| rules::is_inside(path, &worktree.path)),
        Err(_) => true,
    }
}

/// The directory the tool call runs in: the payload `cwd`, else the `--dir`
/// value, made absolute.
fn working_dir(payload_cwd: Option<&str>, fallback: &Path) -> PathBuf {
    let dir = match payload_cwd.map(str::trim).filter(|cwd| !cwd.is_empty()) {
        Some(cwd) => PathBuf::from(cwd),
        None => fallback.to_path_buf(),
    };
    normalize_path(&dir)
}

/// Makes the path of a file edit absolute against `dir`, so a relative path in
/// a subdirectory is judged where it really points.
fn absolute_edit_path(action: HookAction, dir: &Path) -> HookAction {
    match action {
        HookAction::FileEdit { tool, path, edit } if !path.trim().is_empty() => {
            HookAction::FileEdit {
                tool,
                path: absolute_path(path.trim(), dir),
                edit,
            }
        }
        other => other,
    }
}

/// `path` joined to `dir` when relative, with `.` and `..` resolved lexically
/// and the parent directory canonicalized (symlinks, short names, drive case).
/// A parent that does not exist yet is canonicalized through its nearest
/// existing ancestor, so a new directory inside a checkout is still seen there.
fn absolute_path(path: &str, dir: &Path) -> String {
    let path = Path::new(path);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    };
    let clean = resolve_dots(&joined);
    let resolved = match (clean.parent(), clean.file_name()) {
        (Some(parent), Some(name)) => normalize_existing(parent).join(name),
        _ => clean,
    };
    resolved.to_string_lossy().into_owned()
}

/// `dir` with its nearest existing ancestor canonicalized by
/// [`normalize_path`] and the missing components below it appended unchanged.
fn normalize_existing(dir: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut base = dir;
    while !base.exists() {
        match (base.parent(), base.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                base = parent;
            }
            _ => return normalize_path(dir),
        }
    }
    let mut resolved = normalize_path(base);
    resolved.extend(missing.iter().rev());
    resolved
}

/// Removes `.` components and folds `name/..` pairs without touching the disk.
fn resolve_dots(path: &Path) -> PathBuf {
    let mut parts: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                } else if !matches!(
                    parts.last(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    parts.push(component);
                }
            }
            other => parts.push(other),
        }
    }
    parts.iter().collect()
}

/// Whether the test stamp still matches HEAD and the work tree. Git is asked
/// only in BUILD, for a build command that the phase would block, and when a
/// passing stamp exists; every other case does not need the answer.
fn test_stamp_is_fresh(
    action: &HookAction,
    config: &CompiledConfig,
    state: &CycleState,
    repo: &Repo,
) -> bool {
    if state.phase != PhaseKind::Build {
        return false;
    }
    let HookAction::ShellCommand { command, .. } = action else {
        return false;
    };
    if !blocked_in_test_at_start(config, command) {
        return false;
    }
    match &state.test_stamp {
        Some(stamp) if stamp.outcome == StampOutcome::Pass => {
            repo.is_fresh(&stamp.sha, config.clean_ignore())
        }
        _ => false,
    }
}

/// Whether a TEST pattern blocks `command` as a release or app build, judged the
/// way the BUILD rule judges it (T-054, T-059): a pattern must match at the start
/// of one of the command starts from [`shell::command_starts`], so a quoted or
/// `.exe`-qualified program name is still a build. When the command cannot be
/// split, the whole text is matched instead.
fn blocked_in_test_at_start(config: &CompiledConfig, command: &str) -> bool {
    let Some(starts) = shell::command_starts(command) else {
        return config.blocked_in_test_match(command).is_some();
    };
    starts.iter().any(|start| {
        config.blocked_in_test.iter().any(|regex| {
            regex
                .find(start.trim())
                .is_some_and(|found| found.start() == 0)
        })
    })
}

/// The refusal text the harness shows the agent: what was refused, then what to do.
/// For a refused shell command it also says that nothing in the command was run.
fn denial_text(reason: &str, hint: &str, is_shell: bool) -> String {
    let reason = reason.trim().trim_end_matches('.');
    let hint = hint.trim();
    let nothing_ran = if is_shell {
        " Nothing in this command was run."
    } else {
        ""
    };
    if hint.is_empty() {
        format!("phase guard: {reason}.{nothing_ran}")
    } else {
        format!("phase guard: {reason}.{nothing_ran} Instead: {hint}")
    }
}

/// The harness-native refusal, printed on stdout with exit 0.
///
/// Claude Code reads `hookSpecificOutput.permissionDecision`. Antigravity
/// parses hook stdout strictly and honors only
/// `{"decision": "deny", "reason": "..."}` with no extra keys.
fn denial(harness: GuardHarness, reason: &str, hint: &str, is_shell: bool) -> Value {
    let text = denial_text(reason, hint, is_shell);
    match harness {
        GuardHarness::Claude => json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": text,
            }
        }),
        GuardHarness::Antigravity => json!({
            "decision": "deny",
            "reason": text,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denial_text_joins_reason_and_hint() {
        assert_eq!(
            denial_text("CODE blocks test runs.", "run them in TEST", false),
            "phase guard: CODE blocks test runs. Instead: run them in TEST"
        );
        assert_eq!(denial_text("blocked", "", false), "phase guard: blocked.");
    }

    #[test]
    fn denial_text_adds_nothing_ran_only_for_shell_commands() {
        assert_eq!(
            denial_text("CODE blocks test runs.", "run them in TEST", true),
            "phase guard: CODE blocks test runs. Nothing in this command was run. Instead: run them in TEST"
        );
        assert_eq!(
            denial_text("blocked", "", true),
            "phase guard: blocked. Nothing in this command was run."
        );
    }

    #[test]
    fn claude_denial_has_the_hook_specific_output_only() {
        let answer = denial(GuardHarness::Claude, "no", "yes", false);
        let output = &answer["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], "PreToolUse");
        assert_eq!(output["permissionDecision"], "deny");
        assert_eq!(
            output["permissionDecisionReason"],
            "phase guard: no. Instead: yes"
        );
        assert!(answer.get("decision").is_none());
    }

    #[test]
    fn antigravity_denial_is_strict_decision_deny() {
        let answer = denial(GuardHarness::Antigravity, "no", "yes", false);
        let object = answer.as_object().expect("denial must be a JSON object");
        assert_eq!(object.len(), 2);
        assert_eq!(object.get("decision"), Some(&json!("deny")));
        assert_eq!(
            object.get("reason"),
            Some(&json!("phase guard: no. Instead: yes"))
        );
    }

    #[test]
    fn resolve_dots_folds_parent_and_current_components() {
        let base = if cfg!(windows) { "C:/repo" } else { "/repo" };
        let path = Path::new(base).join("src/./a/../b.rs");
        assert_eq!(resolve_dots(&path), Path::new(base).join("src/b.rs"));
        let escaping = Path::new(base).join("../x.rs");
        let parent = Path::new(base).parent().map(Path::to_path_buf);
        assert_eq!(
            resolve_dots(&escaping),
            parent.unwrap_or_default().join("x.rs")
        );
    }

    #[test]
    fn unknown_tool_is_allowed_without_touching_the_repository() {
        let input = r#"{"tool_name":"Read","tool_input":{"file_path":"x"},"cwd":"Z:/nowhere"}"#;
        assert_eq!(judge(input, Path::new(".")), Verdict::Allow);
    }

    #[test]
    fn unreadable_input_fails_open() {
        assert!(matches!(
            judge("not json", Path::new(".")),
            Verdict::FailOpen(_)
        ));
        assert!(matches!(judge("", Path::new(".")), Verdict::FailOpen(_)));
    }

    #[test]
    fn warning_text_is_one_line() {
        assert_eq!(one_line("a\nb  c\r\n"), "a b c");
    }
}
