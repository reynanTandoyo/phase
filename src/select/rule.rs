//! The rule that a cycle runs its tests through `phase test-changed` (DEC-079).
//!
//! `phase start` and `phase run test` first read the text of the configured
//! commands ([`check_start`], [`check_commands`]) and refuse what visibly does
//! not use it. After the tests passed, `phase run test` judges what really ran
//! by the marks of [`crate::select::mark`] ([`check_selection`]). Only a stack
//! with tests in the repository counts ([`found_stacks`]), and none with an
//! accepted exception that still holds ([`held_exceptions`]).
//!
//! Finding the tests can take seconds, so it happens only when the text or the
//! marks leave a question open.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use chrono::Local;

use crate::accepted::OWNER_ACCEPT_COMMAND;
use crate::config::{CompiledConfig, TestSelectException};
use crate::error::PhaseError;
use crate::guard::{shell, whole_suite};
use crate::presets::StackPreset;
use crate::select::mark::TestSelection;
use crate::select::{FileUniverse, Stack, is_ignored, is_left_out, registry};
use crate::state::TestRule;

/// The `phase.toml` line that fulfils the rule.
pub const TEST_CMD_LINE: &str = "test_cmd = \"phase test-changed\"";

/// How to get to [`TEST_CMD_LINE`], and what to do when a stack cannot.
const HINT: &str = "test_cmd holds only the tests: move lint and format commands to [[test_stages]]; for a stack that cannot use `phase test-changed`, the owner accepts a [[test_select.exception]] (stack, reason, until) with `phase config accept`";

/// The flags of `phase test-changed` that run every test, so none is chosen.
const WHOLE_FLAGS: [&str; 2] = ["--all", "--audit"];

/// Larger files that a command names are no scripts and are not read.
const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;

/// A stack with tests in the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundStack {
    /// The stack.
    pub stack: Stack,
    /// Why its tests could not be searched; it counts because it has files.
    pub search_error: Option<String>,
}

/// The stacks accepted by `wanted` that have tests in the work tree at `root`:
/// at least one test unit (from [`crate::select::StackGraph::discover_for_rule`])
/// in a project that `[test_select] ignore` does not leave out. A stack whose
/// search fails counts when it has source files.
pub fn found_stacks(
    root: &Path,
    config: &CompiledConfig,
    wanted: impl Fn(Stack) -> bool,
) -> Result<Vec<FoundStack>, PhaseError> {
    let universe = FileUniverse::from_git(root)?;
    let ignore = config.test_select_ignore();
    let mut found = Vec::new();
    for entry in registry(config) {
        let stack = entry.stack;
        if !wanted(stack) {
            continue;
        }
        let (has_tests, search_error) = match entry.graph.discover_for_rule(&universe, root) {
            Ok(projects) => {
                let has_units = projects
                    .iter()
                    .any(|project| !project.units.is_empty() && !is_left_out(project, ignore));
                (has_units, None)
            }
            Err(error) => {
                let has_files = universe
                    .iter()
                    .any(|(path, _)| is_source_of(stack, path) && !is_ignored(path, ignore));
                (has_files, Some(error.to_string()))
            }
        };
        if has_tests {
            found.push(FoundStack {
                stack,
                search_error,
            });
        }
    }
    Ok(found)
}

fn is_source_of(stack: Stack, path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        stack
            .source_extensions()
            .contains(&extension.to_ascii_lowercase().as_str())
    })
}

/// The exceptions of `config` that hold now. `cycle` is the rule of the running
/// cycle: an exception that held when it started holds until it ends.
pub fn held_exceptions<'a>(
    config: &'a CompiledConfig,
    cycle: Option<&TestRule>,
) -> Vec<&'a TestSelectException> {
    config
        .raw
        .test_select
        .exception
        .iter()
        .filter(|exception| {
            cycle.is_some_and(|rule| rule.exceptions.contains(&exception.stack))
                || !is_expired(exception)
        })
        .collect()
}

/// True when `exception` has ended for this phase version and today's date.
pub fn is_expired(exception: &TestSelectException) -> bool {
    exception.is_expired(env!("CARGO_PKG_VERSION"), Local::now().date_naive())
}

fn held_stacks(config: &CompiledConfig, cycle: Option<&TestRule>) -> Vec<Stack> {
    held_exceptions(config, cycle)
        .iter()
        .map(|exception| exception.stack)
        .collect()
}

/// The check of `phase start`: the rule to store in the new cycle, or `None`
/// with `enforce = false`. Refuses when a stack with tests has an expired
/// exception, or has none while the commands visibly do not use
/// `phase test-changed`.
pub fn check_start(root: &Path, config: &CompiledConfig) -> Result<Option<TestRule>, PhaseError> {
    if !config.test_select_enforced() {
        return Ok(None);
    }
    let exceptions = held_stacks(config, None);
    let expired: Vec<&TestSelectException> = config
        .raw
        .test_select
        .exception
        .iter()
        .filter(|exception| !exceptions.contains(&exception.stack))
        .collect();
    let shown = Shown::of(root, config);
    let is_used = shown == Shown::Uses;

    let mut problems: Vec<String> = Vec::new();
    let mut fixes: Vec<&str> = Vec::new();
    if !is_used || !expired.is_empty() {
        let found = found_stacks(root, config, |stack| {
            let is_open = !is_used && !exceptions.contains(&stack);
            is_open || expired.iter().any(|exception| exception.stack == stack)
        })?;
        if let Some(problem) = shown.problem(&found) {
            problems.push(problem);
            fixes.push(TEST_CMD_LINE);
        }
        let ended = expired
            .into_iter()
            .filter(|exception| found.iter().any(|found| found.stack == exception.stack));
        for exception in ended {
            problems.push(expired_text(exception));
            if !fixes.contains(&OWNER_ACCEPT_COMMAND) {
                fixes.push(OWNER_ACCEPT_COMMAND);
            }
        }
    }
    if problems.is_empty() {
        return Ok(Some(TestRule { exceptions }));
    }
    let refusal =
        PhaseError::gate_refused(format!("cannot start a cycle: {}", problems.join("; ")))
            .with_hint(HINT);
    Err(fixes
        .into_iter()
        .fold(refusal, |error, fix| error.with_fix(fix)))
}

fn expired_text(exception: &TestSelectException) -> String {
    format!(
        "the [[test_select.exception]] for {} has ended (until {}, reason: {}); remove it, or the owner accepts a later until with `{OWNER_ACCEPT_COMMAND}`",
        exception.stack, exception.until, exception.reason
    )
}

/// What is wrong when the configured commands visibly do not use
/// `phase test-changed` although a stack without an exception has tests, in
/// words for a refusal or a warning. `cycle` is the rule of the running cycle.
pub fn check_commands(
    root: &Path,
    config: &CompiledConfig,
    cycle: Option<&TestRule>,
) -> Result<Option<String>, PhaseError> {
    if !config.test_select_enforced() {
        return Ok(None);
    }
    let shown = Shown::of(root, config);
    if shown == Shown::Uses {
        return Ok(None);
    }
    let held = held_stacks(config, cycle);
    let found = found_stacks(root, config, |stack| !held.contains(&stack))?;
    Ok(shown.problem(&found))
}

/// What is missing after the tests passed: every stack with tests and without
/// an exception needs a `phase test-changed` that chose its tests, so a run
/// with `--all` or `--audit` alone does not count. When `allow_all` is true
/// (an owner-started `phase run test --all`), stacks that ran with `--all`
/// count too; stacks for which `phase test-changed` did not run at all, or
/// ran only with `--audit`, are still reported.
pub fn check_selection(
    root: &Path,
    config: &CompiledConfig,
    cycle: Option<&TestRule>,
    selection: Option<&TestSelection>,
    allow_all: bool,
) -> Result<Option<String>, PhaseError> {
    if !config.test_select_enforced() {
        return Ok(None);
    }
    let held = held_stacks(config, cycle);
    let allow_whole =
        allow_all && selection.is_some_and(|selection| selection.all && !selection.audit);
    let ran_whole = |stack: Stack| {
        !allow_whole && selection.is_some_and(|selection| selection.whole.contains(stack.name()))
    };
    let was_chosen = |stack: Stack| {
        !ran_whole(stack)
            && selection.is_some_and(|selection| selection.stacks.contains_key(stack.name()))
    };
    let found = found_stacks(root, config, |stack| {
        !held.contains(&stack) && !was_chosen(stack)
    })?;
    let (whole, missing): (Vec<FoundStack>, Vec<FoundStack>) =
        found.into_iter().partition(|found| ran_whole(found.stack));

    let mut parts: Vec<String> = Vec::new();
    if !missing.is_empty() {
        parts.push(format!(
            "`phase test-changed` did not run for {}",
            stack_list(&missing)
        ));
    }
    if !whole.is_empty() {
        parts.push(format!(
            "every test of {} ran, because `phase test-changed` ran only with --all or --audit",
            stack_list(&whole)
        ));
    }
    Ok((!parts.is_empty()).then(|| with_line(&parts.join(", and "))))
}

/// What the next `phase start` would refuse, for `phase status` with no cycle
/// running. It reads only text: the presets stand for the stacks, so nothing is
/// searched and the refusal depends on the tests `phase start` finds.
pub fn waiting_refusals(root: &Path, config: &CompiledConfig) -> Vec<String> {
    if !config.test_select_enforced() {
        return Vec::new();
    }
    let held = held_stacks(config, None);
    let stacks: BTreeSet<Stack> = config
        .raw
        .presets
        .iter()
        .filter_map(|name| StackPreset::from_name(name))
        .map(stack_of)
        .filter(|stack| !held.contains(stack))
        .collect();
    let likely: Vec<FoundStack> = stacks
        .into_iter()
        .map(|stack| FoundStack {
            stack,
            search_error: None,
        })
        .collect();
    let commands = if likely.is_empty() {
        None
    } else {
        Shown::of(root, config).problem(&likely)
    };
    let exceptions = &config.raw.test_select.exception;
    let expired = exceptions
        .iter()
        .filter(|exception| !held.contains(&exception.stack));
    commands
        .into_iter()
        .chain(expired.map(expired_text))
        .map(|problem| {
            format!("the next `phase start` refuses when it finds these tests: {problem}")
        })
        .collect()
}

fn stack_of(preset: StackPreset) -> Stack {
    match preset {
        StackPreset::Python => Stack::Python,
        StackPreset::Rust => Stack::Rust,
        StackPreset::Flutter => Stack::Dart,
        StackPreset::Node => Stack::Js,
    }
}

/// The refusal of `phase run test` in a cycle under the rule.
pub fn run_refusal(problem: &str) -> PhaseError {
    with_cycle_fixes(PhaseError::gate_refused(format!(
        "cannot run `phase run test`: {problem}"
    )))
}

/// Adds what to do about a problem in a running cycle, after the hint and the
/// fixes that `error` has already.
pub fn with_cycle_fixes(error: PhaseError) -> PhaseError {
    let own = format!(
        "a script can be changed at once; phase.toml is frozen in a cycle, so the owner changes it and runs `{OWNER_ACCEPT_COMMAND}`; {HINT}"
    );
    let hint = match error.hint() {
        Some(hint) => format!("{hint}; {own}"),
        None => own,
    };
    error
        .with_hint(hint)
        .with_fix(TEST_CMD_LINE)
        .with_fix(OWNER_ACCEPT_COMMAND)
}

/// The line of `phase test-changed` about the stacks it leaves out, `None` when
/// there are none.
pub fn left_out_line(exceptions: &[TestSelectException]) -> Option<String> {
    let stacks: Vec<String> = exceptions
        .iter()
        .map(|exception| {
            format!(
                "{} (until {}: {})",
                exception.stack, exception.until, exception.reason
            )
        })
        .collect();
    (!stacks.is_empty()).then(|| {
        format!(
            "Left out by an accepted exception, the project runs these tests itself: {}",
            stacks.join(", ")
        )
    })
}

/// `rust, js and dart`, then why a search failed.
fn stack_list(stacks: &[FoundStack]) -> String {
    let names: Vec<&str> = stacks.iter().map(|found| found.stack.name()).collect();
    let mut text = match names.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    };
    for found in stacks {
        if let Some(error) = &found.search_error {
            text.push_str(&format!(
                " (the tests of {} could not be searched, so its files count: {error})",
                found.stack
            ));
        }
    }
    text
}

/// `problem` with the line that solves it.
fn with_line(problem: &str) -> String {
    format!("{problem} (DEC-079); write {TEST_CMD_LINE} in phase.toml")
}

// ------------------------------------------------------- the text of commands

/// What the text of the test stages and of `test_cmd` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shown {
    /// One of them starts `phase test-changed`, itself or in a script it names.
    Uses,
    /// `place` starts it with `flag`, one of [`WHOLE_FLAGS`].
    Whole { place: String, flag: &'static str },
    /// None starts it. `scripts` are the files that were read too.
    Missing { scripts: Vec<String> },
}

impl Shown {
    fn of(root: &Path, config: &CompiledConfig) -> Self {
        let stages = config
            .test_stages()
            .iter()
            .map(|stage| (format!("test stage `{}`", stage.name), stage.cmd.as_str()));
        let test_cmd = config.raw.test_cmd.as_deref();
        let test_cmd = test_cmd.map(|cmd| ("test_cmd".to_owned(), cmd));

        let mut uses = false;
        // Which branch of a script runs is unknown, so `--all` in one counts
        // only when no other call is there; the marks of the run decide.
        let mut whole: Option<Self> = None;
        let mut scripts: Vec<String> = Vec::new();
        for (place, command) in stages.chain(test_cmd) {
            let Some(starts) = shell::command_starts(command) else {
                // A text that cannot be split is read like a script.
                for flag in calls_in(command) {
                    match flag {
                        Some(flag) => {
                            let place = place.clone();
                            whole = Some(Self::Whole { place, flag });
                        }
                        None => uses = true,
                    }
                }
                continue;
            };
            for start in &starts {
                if let Some(args) = whole_suite::test_changed_args(start) {
                    if !whole_suite::test_changed_runs(&args) {
                        continue;
                    }
                    if let Some(flag) = whole_flag(&args) {
                        return Self::Whole { place, flag };
                    }
                    uses = true;
                    continue;
                }
                for (script, text) in named_scripts(root, start) {
                    if scripts.contains(&script) {
                        continue;
                    }
                    for flag in calls_in(&text) {
                        match flag {
                            Some(flag) => {
                                let place = format!("{script} (named by {place})");
                                whole = Some(Self::Whole { place, flag });
                            }
                            None => uses = true,
                        }
                    }
                    scripts.push(script);
                }
            }
        }
        if uses {
            Self::Uses
        } else {
            whole.unwrap_or(Self::Missing { scripts })
        }
    }

    /// What is wrong for `stacks`, which need their tests chosen; `None` without
    /// a stack or when nothing is wrong.
    fn problem(&self, stacks: &[FoundStack]) -> Option<String> {
        if stacks.is_empty() {
            return None;
        }
        let stacks = stack_list(stacks);
        let problem = match self {
            Self::Uses => return None,
            Self::Whole { place, flag } => format!(
                "{place} starts `phase test-changed {flag}`, which runs every test instead of choosing the tests of {stacks}"
            ),
            Self::Missing { scripts } => {
                let read = if scripts.is_empty() {
                    String::new()
                } else {
                    format!(" (also read: {})", scripts.join(", "))
                };
                format!(
                    "neither test_cmd nor a test stage starts `phase test-changed`{read}, which must choose the tests of {stacks} in a cycle"
                )
            }
        };
        Some(with_line(&problem))
    }
}

fn whole_flag(args: &[&str]) -> Option<&'static str> {
    WHOLE_FLAGS.into_iter().find(|flag| args.contains(flag))
}

/// The files of the repository that the command `start` names, each with its
/// repository-relative path and its text.
fn named_scripts(root: &Path, start: &str) -> Vec<(String, String)> {
    let Ok(real_root) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let mut scripts = Vec::new();
    for (index, word) in words(start).iter().enumerate() {
        // `cmd` and PowerShell find the script of a command without its ending.
        let endings: &[&str] = if index == 0 {
            &["", ".cmd", ".bat", ".ps1"]
        } else {
            &[""]
        };
        let script = endings.iter().find_map(|ending| {
            let path = fs::canonicalize(root.join(format!("{word}{ending}"))).ok()?;
            let name = path.strip_prefix(&real_root).ok()?.to_string_lossy();
            Some((name.replace('\\', "/"), script_text(&path)?))
        });
        scripts.extend(script);
    }
    scripts
}

/// The words of a command, without their quotes; `--file=x` gives two.
fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() || c == '=' => words.push(std::mem::take(&mut word)),
            _ => word.push(c),
        }
    }
    words.push(word);
    words.retain(|word| !word.is_empty());
    words
}

/// The text of a file that is small enough for a script. Windows PowerShell 5.1
/// writes UTF-16; without its zero bytes the ASCII part is readable.
fn script_text(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SCRIPT_BYTES {
        return None;
    }
    let mut bytes = fs::read(path).ok()?;
    bytes.retain(|byte| *byte != 0);
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Every call of `phase test-changed` that runs tests in the text of a script,
/// with its [`WHOLE_FLAGS`] flag. A script can be in any language, so this looks
/// for the words and not for commands: `["phase", "test-changed"]` and
/// `& $phase test-changed` count too. A call that never runs is no problem,
/// because the marks of the run decide.
fn calls_in(text: &str) -> Vec<Option<&'static str>> {
    let code: Vec<&str> = text.lines().map(without_comment).collect();
    let code = code.join("\n");
    let words: Vec<&str> = code
        .split(|c: char| !(c.is_alphanumeric() || "_-./\\:$".contains(c)))
        .filter(|word| !word.is_empty())
        .collect();
    let mut calls = Vec::new();
    for (index, word) in words.iter().enumerate() {
        let (before, after) = words.split_at(index);
        if *word != "test-changed" || !ends_with_phase(before) {
            continue;
        }
        let args: Vec<&str> = after
            .iter()
            .skip(1)
            .copied()
            .take_while(|word| word.starts_with('-'))
            .collect();
        if whole_suite::test_changed_runs(&args) {
            calls.push(whole_flag(&args));
        }
    }
    calls
}

/// True when the last of `words`, not counting the global options of `phase`,
/// names the program: `phase.exe`, `$phase` or `PHASE_BIN`.
fn ends_with_phase(words: &[&str]) -> bool {
    match words {
        [rest @ .., "--dir", _] => ends_with_phase(rest),
        [rest @ .., option] if option.starts_with('-') => ends_with_phase(rest),
        [.., program] => program.to_ascii_lowercase().contains("phase"),
        [] => false,
    }
}

/// `line` without its comment, as shells, `cmd`, Python and JavaScript write one.
fn without_comment(line: &str) -> &str {
    let code = line.trim_start();
    let first = code.split_whitespace().next().unwrap_or_default();
    if ["#", "//", "::"].iter().any(|mark| code.starts_with(mark))
        || first.trim_start_matches('@').eq_ignore_ascii_case("rem")
    {
        return "";
    }
    let end = [" #", "\t#", " //"]
        .iter()
        .filter_map(|mark| line.find(mark))
        .min()
        .unwrap_or(line.len());
    line.get(..end).unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_found_in_scripts_of_any_language() {
        for text in [
            "phase test-changed",
            "@echo off\r\ncall phase.exe --json test-changed\r\n",
            "& $phase --dir $root test-changed; exit $LASTEXITCODE",
            "subprocess.run(\n    [\n        PHASE_BIN,\n        \"test-changed\",\n    ]\n)",
            "\"C:/tools/phase.exe\" test-changed --no-wait || exit 1",
        ] {
            assert_eq!(calls_in(text), [None], "{text}");
        }
        for (text, flag) in [
            ("phase test-changed --all", "--all"),
            ("run([\"phase\", \"test-changed\", \"--audit\"])", "--audit"),
            ("phase test-changed --no-wait --all && echo ok", "--all"),
        ] {
            assert_eq!(calls_in(text), [Some(flag)], "{text}");
        }
    }

    #[test]
    fn other_words_and_comments_are_no_call() {
        for text in [
            "cargo test",
            "# phase test-changed is too slow",
            "REM phase test-changed",
            ":: phase test-changed",
            "cargo test  # instead of phase test-changed",
            "pnpm run test-changed",
            "echo $PHASE_CHANGED_FILES\npnpm test-changed",
            "phase test-changed --dry-run",
            "phase test-changed --explain src/a.rs",
            "phase latest-changed",
        ] {
            assert!(calls_in(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn words_keep_quoted_spaces_and_split_an_attached_value() {
        assert_eq!(
            words("pwsh -File \"my tools/test.ps1\" --out='a b' x"),
            ["pwsh", "-File", "my tools/test.ps1", "--out", "a b", "x"]
        );
    }

    #[test]
    fn stacks_are_listed_with_the_reason_of_a_failed_search() {
        let found = |stack, error: Option<&str>| FoundStack {
            stack,
            search_error: error.map(str::to_owned),
        };
        assert_eq!(stack_list(&[found(Stack::Rust, None)]), "rust");
        assert_eq!(
            stack_list(&[
                found(Stack::Rust, Some("bad manifest")),
                found(Stack::Js, None),
                found(Stack::Dart, None),
            ]),
            "rust, js and dart (the tests of rust could not be searched, so its files count: bad manifest)"
        );
    }
}
