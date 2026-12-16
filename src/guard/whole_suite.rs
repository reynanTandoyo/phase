//! Whole-suite test command detection for the TEST phase guard (T-170, DEC-041).
//!
//! Under `test_scope = "changed"`, the guard refuses commands that run an
//! entire test suite instead of targeting the changed files or tests.
//! [`whole_suite_reason`] inspects one command start (as produced by
//! [`crate::guard::shell::command_starts_in`]) word by word against the active
//! [`StackPreset`]s.

use crate::guard::shell;
use crate::presets::StackPreset;

/// Returns a short explanation when `start` is a whole-suite test command for
/// one of `presets`, or `None` when it is targeted or not a test command.
#[must_use]
pub fn whole_suite_reason(start: &str, presets: &[StackPreset]) -> Option<String> {
    let words: Vec<&str> = start
        .split_whitespace()
        .map(|word| word.trim_matches(['"', '\'']))
        .filter(|word| !word.is_empty())
        .collect();
    let (program, args) = words.split_first()?;
    let program = shell::program_name(program).to_ascii_lowercase();

    for &preset in presets {
        let reason = match preset {
            StackPreset::Rust => rust_reason(&program, args),
            StackPreset::Node => node_reason(&program, args),
            StackPreset::Python => python_reason(&program, args),
            StackPreset::Flutter => flutter_reason(&program, args),
        };
        if reason.is_some() {
            return reason;
        }
    }
    None
}

/// Rust: `cargo test` or `cargo nextest run` with `--workspace` or `--all`, or
/// with none of `-p`, `--package`, `--test`, `--lib`, `--bin`, `--bins`,
/// `--example`, `--bench`, `--doc` and no test-name filter before `--`.
fn rust_reason(program: &str, args: &[&str]) -> Option<String> {
    if program != "cargo" {
        return None;
    }
    let args = match args.first() {
        Some(first) if first.starts_with('+') => args.get(1..)?,
        _ => args,
    };
    let (runner, rest) = match args {
        ["test", rest @ ..] => ("cargo test", rest),
        ["nextest", "run", rest @ ..] => ("cargo nextest run", rest),
        _ => return None,
    };

    let before_dd = rest.split(|word| *word == "--").next().unwrap_or(rest);
    if before_dd
        .iter()
        .any(|word| matches!(*word, "-h" | "--help" | "-V" | "--version"))
    {
        return None;
    }

    if let Some(flag) = before_dd
        .iter()
        .find(|word| matches!(**word, "--workspace" | "--all"))
    {
        return Some(format!("`{runner}` with `{flag}` runs the whole workspace"));
    }

    if has_rust_target(before_dd) {
        return None;
    }

    Some(format!(
        "`{runner}` has no target flag (-p/--package/--test/--lib/--bin/--example/--bench/--doc) and no test-name filter"
    ))
}

/// True when `args` (before `--`) names a specific Cargo target or a test-name filter.
fn has_rust_target(args: &[&str]) -> bool {
    let mut index = 0;
    while let Some(&word) = args.get(index) {
        if is_rust_target_flag(word) {
            return true;
        }
        if is_rust_value_flag(word) {
            index += 2;
            continue;
        }
        if !word.starts_with('-') {
            return true;
        }
        index += 1;
    }
    false
}

fn is_rust_target_flag(word: &str) -> bool {
    matches!(
        word,
        "-p" | "--package"
            | "--test"
            | "--lib"
            | "--bin"
            | "--bins"
            | "--example"
            | "--bench"
            | "--doc"
    ) || word.starts_with("-p=")
        || word.starts_with("--package=")
        || word.starts_with("--test=")
        || word.starts_with("--bin=")
        || word.starts_with("--example=")
        || word.starts_with("--bench=")
}

fn is_rust_value_flag(word: &str) -> bool {
    matches!(
        word,
        "-F" | "--features"
            | "--manifest-path"
            | "--target"
            | "--target-dir"
            | "--profile"
            | "--color"
            | "-j"
            | "--jobs"
            | "--message-format"
            | "--config"
            | "-Z"
            | "--timings"
            | "--lockfile-path"
            | "--artifact-dir"
            | "--config-file"
            | "--user-config-file"
            | "--archive-file"
            | "--status-level"
            | "--final-status-level"
            | "--failure-output"
            | "--success-output"
            | "--retries"
            | "--test-threads"
            | "--max-fail"
    )
}

/// Node: `vitest`, `vitest run`, `jest`, `npx vitest [run]`, `npx jest`,
/// `npm test`, `npm run test`, `pnpm test`, `pnpm vitest [run]`, `yarn test`
/// with no file or folder argument after the runner word.
fn node_reason(program: &str, args: &[&str]) -> Option<String> {
    let (runner, rest): (&str, &[&str]) = match (program, args) {
        ("vitest", ["run", rest @ ..]) => ("vitest run", rest),
        ("vitest", rest) => ("vitest", rest),
        ("jest", rest) => ("jest", rest),
        ("npx", ["vitest", "run", rest @ ..]) => ("npx vitest run", rest),
        ("npx", ["vitest", rest @ ..]) => ("npx vitest", rest),
        ("npx", ["jest", rest @ ..]) => ("npx jest", rest),
        ("npm", ["test", rest @ ..]) => ("npm test", rest),
        ("npm", ["run", "test", rest @ ..]) => ("npm run test", rest),
        ("pnpm", ["test", rest @ ..]) => ("pnpm test", rest),
        ("pnpm", ["vitest", "run", rest @ ..]) => ("pnpm vitest run", rest),
        ("pnpm", ["vitest", rest @ ..]) => ("pnpm vitest", rest),
        ("yarn", ["test", rest @ ..]) => ("yarn test", rest),
        _ => return None,
    };

    if rest
        .iter()
        .any(|word| matches!(*word, "-h" | "--help" | "-v" | "--version"))
    {
        return None;
    }

    if has_positional_arg(rest, is_node_value_flag) {
        return None;
    }

    Some(format!(
        "`{runner}` has no file or folder argument to limit the test run"
    ))
}

fn is_node_value_flag(word: &str) -> bool {
    matches!(
        word,
        "-c" | "--config"
            | "--reporter"
            | "--reporters"
            | "--env"
            | "--environment"
            | "--pool"
            | "--root"
            | "--dir"
            | "--mode"
            | "--maxWorkers"
            | "-w"
            | "--outputFile"
    )
}

/// Python: `pytest`, `python -m pytest`, `uv run pytest` with no path or node
/// ID and no `-k`.
fn python_reason(program: &str, args: &[&str]) -> Option<String> {
    let (runner, rest): (&str, &[&str]) = match (program, args) {
        ("pytest", rest) => ("pytest", rest),
        ("python" | "python3", ["-m", "pytest", rest @ ..]) => ("python -m pytest", rest),
        ("uv", ["run", "pytest", rest @ ..]) => ("uv run pytest", rest),
        _ => return None,
    };

    if rest
        .iter()
        .any(|word| matches!(*word, "-h" | "--help" | "-V" | "--version"))
    {
        return None;
    }

    if rest
        .iter()
        .any(|word| *word == "-k" || word.starts_with("-k"))
    {
        return None;
    }

    if has_positional_arg(rest, is_python_value_flag) {
        return None;
    }

    Some(format!("`{runner}` has no path, node ID, or -k filter"))
}

fn is_python_value_flag(word: &str) -> bool {
    matches!(
        word,
        "-m" | "-c"
            | "--rootdir"
            | "--confcutdir"
            | "--ignore"
            | "--ignore-glob"
            | "--deselect"
            | "-o"
            | "--override-ini"
            | "--tb"
            | "--maxfail"
            | "-n"
            | "--numprocesses"
            | "--junitxml"
            | "--cov"
            | "--cov-report"
            | "--log-level"
            | "--log-cli-level"
            | "-p"
            | "--basetemp"
            | "--durations"
            | "--durations-min"
            | "-W"
            | "--pythonwarnings"
    )
}

/// Flutter: `flutter test` with no path.
fn flutter_reason(program: &str, args: &[&str]) -> Option<String> {
    let rest = match (program, args) {
        ("flutter", ["test", rest @ ..]) => rest,
        _ => return None,
    };

    if rest.iter().any(|word| matches!(*word, "-h" | "--help")) {
        return None;
    }

    if has_positional_arg(rest, is_flutter_value_flag) {
        return None;
    }

    Some("`flutter test` has no path argument to limit the test run".to_string())
}

fn is_flutter_value_flag(word: &str) -> bool {
    matches!(
        word,
        "-r" | "--reporter"
            | "--file-reporter"
            | "-j"
            | "--concurrency"
            | "--timeout"
            | "--flavor"
            | "-d"
            | "--device-id"
            | "--platform"
            | "--dart-define"
            | "--dart-define-from-file"
            | "--coverage-path"
            | "--test-randomize-ordering-seed"
    )
}

/// True when `args` contains at least one positional word (not starting with
/// `-`) after skipping the values of flags matched by `takes_value`.
fn has_positional_arg(args: &[&str], takes_value: fn(&str) -> bool) -> bool {
    let mut index = 0;
    while let Some(&word) = args.get(index) {
        if word == "--" {
            index += 1;
            continue;
        }
        if takes_value(word) {
            index += 2;
            continue;
        }
        if !word.starts_with('-') {
            return true;
        }
        index += 1;
    }
    false
}
