//! `phase init`: detects the project stacks at the repository root and writes
//! a commented phase.toml (DEC-004). It names no worker models: they
//! are built into phase (DEC-067). `live_check_cmd` is left empty until it is set
//! (DEC-018).

use std::path::Path;

use serde_json::json;

use crate::atomic::write_atomic_str;
use crate::cli::InitArgs;
use crate::cmd::{Ctx, Report};
use crate::config::CONFIG_FILE_NAME;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::presets::StackPreset;

/// The commented phase.toml that `phase init` writes. `{presets}`,
/// `{presets_note}`, `{test_cmd_line}`, `{lint_stages}` and `{clean_cmd_line}`
/// are replaced by [`render_config`];
/// every other line is fixed.
const TEMPLATE: &str = r#"# phase.toml: repository configuration of phase (DEC-004).
# Written by `phase init`. Review it and commit it. `phase start` copies it to
# the accepted config, which freezes the rules for the cycle (DEC-017).

# Built-in stack presets whose blocked command patterns are merged in.
# Known presets: python, rust, flutter, node.
presets = [{presets}]{presets_note}

# Branch that finished work must be merged into.
target_branch = "main"

# Commands for `phase run test` and `phase run build`. Set both before TEST and BUILD.
{test_cmd_line}
# test_cmd runs before the task checks and may report the ones it covered in PHASE_COVERED_CHECKS_PATH (DEC-071).
# build_cmd = "<command that builds the project>"

# Command for `phase run live-check` in LIVE_TEST. It must run the project for real (DEC-018).
# Required: phase start refuses until live_check_cmd is set to a non-empty command.
live_check_cmd = ""

# Optional keys. Uncomment one to change its default. They stay above the [agents]
# table: a key written below a table header belongs to that table.
# block_edits_in_live_test = true
# live_edit_allowlist = ["TODO.md", "TODO-archive.md", "DOSSIER/"]
# clean_ignore = ["TODO.md", "TODO-archive.md", "DOSSIER/"]
# blocked_in_code = []
# allowed_in_code = []  # exact commands that may run in CODE although blocked, such as a generator run through a test target (DEC-048)
# blocked_in_test = []
{clean_cmd_line}
# max_build_cache_gb: phase finish runs clean_cmd only when the build cache is above this many GB; 0 cleans every time (DEC-077).
# max_build_cache_gb = 20
# open_tasks_cmd replaces the built-in todo check; unmerged_cmd replaces the built-in worktree check.
# A custom check passes when it exits 0 and prints nothing on stdout; anything on stdout is shown as the
# blocker, so write summaries to stderr. phase status runs them only with --gates (DEC-031, DEC-032).
# open_tasks_cmd = "<command>"
# unmerged_cmd = "<command>"
# land_check_cmd runs in the worker worktree after phase land rebases it, before the merge; presets: cargo check --all-targets (Rust), flutter analyze (Flutter) (DEC-037).
# land_check_cmd = "<command>"
# deferred_checks: "cycle" lets phase run test check only the tasks of this cycle; "all" checks every task (DEC-038).
# deferred_checks = "cycle"
# test_scope: "changed" makes the guard refuse whole-suite test commands in TEST; "all" does not (DEC-041).
# test_scope = "changed"
# max_test_minutes: phase run test warns when a run takes longer than this many minutes (DEC-040).
# max_test_minutes = 30
# retry_failed_alone: true lets phase run test run the failed steps of test_cmd once more, and again without
# another project beside them when they fail there too. Steps that pass then count as passed and are listed. test_cmd must print PHASE-STEP lines
# and, when PHASE_RETRY_ALONE is 1, run only the steps in PHASE_RERUN_STEPS. Accept the change with `phase config accept` (DEC-101).
# retry_failed_alone = false
# probe_minutes: time limit in minutes for each `phase run probe` in CODE or TEST; 0 switches probes off (DEC-076).
# probe_minutes = 10
# probes_per_cycle: maximum number of `phase run probe` runs in one cycle; raising either limit needs `phase config accept` (DEC-076).
# probes_per_cycle = 5

# Test selection for `phase test-changed` (M23). Uncomment the header and the keys you need.
# [test_select]
# enforce = true  # a cycle gets no test stamp unless phase test-changed ran for every stack with tests; false needs `phase config accept` (DEC-079)
# ignore = ["docs/**"]  # extra paths that never trigger tests, added to the built-in list
# shared_files = ["debug.log"]  # files that tests may write at the same time; also absolute, such as "%LOCALAPPDATA%/cache/**"
# ignore_env = ["MY_TOOL_*"]  # extra environment variables (or PREFIX_*) left out of the digest and stripped from every test and test build (DEC-102)
# global = ["schema/**"]  # paths whose change triggers every test of the project
# python_runner = "pytest -q"  # Python test command (default: uv run pytest with uv.lock, else python -m pytest)
# rust_args = ["--all-features"]  # options for every cargo call, one argument per entry; none may pick packages or targets
# js_runner = "npm test"  # JS/TS test command (default: detected from the project)
# dart_integration_tests = false  # also select the tests under integration_test/
# dart_batch = true  # run the selected files of a Flutter package in one traced call; false: one call per file
# vitest_batch = true  # run the selected Vitest files of a project in one traced call; false: one call per file; unset: true, but false with js_runner
# python_roots = ["src"]  # extra Python import roots, as repository-relative folders
# separate = ["mobile/"]  # folders kept apart: files on one side are not inputs of projects on the other
# tracer = "auto"  # "auto" traces each run where the system has a tracer (Windows); "off" runs every unit
# jobs = 1  # units run at the same time, at least 1; default: the number of logical CPUs
# An exception lets one stack run its tests without phase test-changed for a while. All three keys are required,
# one block per stack; accept a new or a longer one with `phase config accept`, and an expired one stops the next phase start (DEC-079).
# [[test_select.exception]]
# stack = "js"  # rust, python, js or dart
# reason = "<why phase test-changed cannot run these tests>"
# until = "2027-01-31"  # a date or a phase version such as "1.9.0"; the exception ends when that day or version is reached

# Test stages for `phase run test` (DEC-064). The stages run one after another, in the order written,
# before test_cmd and the deferred task checks, with test_cmd's environment plus PHASE_STAGE=<name>.
# The first failing stage stops the run, so quick checks fail fast before the long suites in test_cmd.
# Names use letters, digits, '-' and '_'. Uncomment a block per stage; a change needs `phase config accept`.
{lint_stages}

# Workers per todo difficulty level. The models are built into phase, so a phase update changes
# them in every repository (DEC-067); `phase status` lists them. Level 5 tasks must be split.
[agents]
# When true, finishing a task without a matching dispatch record refuses advance.
enforce = true

# Only to use other models in this repository: list every worker of the level.
# It replaces the built-in list of that level. Accept the change with `phase config accept`.
# [[agents.levels.2]]
# runner = "claude"
# model = "<model id>"
# effort = "high"

# Launch templates default to the Orca worker-start command (DEC-016).
# Override one per runner with [runners.<name>] and launch = "...".
"#;

/// Marker files of each preset, relative to the repository root. A preset is
/// detected when any of its markers exists.
fn markers(preset: StackPreset) -> &'static [&'static str] {
    match preset {
        StackPreset::Python => &["pyproject.toml"],
        StackPreset::Rust => &["Cargo.toml"],
        StackPreset::Flutter => &["flutter_app/pubspec.yaml", "pubspec.yaml"],
        StackPreset::Node => &["package.json"],
    }
}

/// The presets whose marker files exist directly under `root`, in phase.toml order.
pub fn detect_presets(root: &Path) -> Vec<StackPreset> {
    StackPreset::ALL
        .into_iter()
        .filter(|preset| {
            markers(*preset)
                .iter()
                .any(|marker| root.join(marker).is_file())
        })
        .collect()
}

/// The lint command shown for `preset` in the commented `[[test_stages]]` example.
fn lint_cmd(preset: StackPreset) -> &'static str {
    match preset {
        StackPreset::Python => "ruff check .",
        StackPreset::Rust => "cargo fmt --check && cargo clippy --all-targets -- -D warnings",
        StackPreset::Flutter => "flutter analyze",
        StackPreset::Node => "npm run lint",
    }
}

/// One commented `[[test_stages]]` block.
fn stage_example(name: &str, cmd: &str) -> String {
    format!("# [[test_stages]]\n# name = \"{name}\"\n# cmd = \"{cmd}\"")
}

/// The text of a new phase.toml for `presets`. It parses with
/// `PhaseConfig::from_toml` once `live_check_cmd` is set to a command.
pub fn render_config(presets: &[StackPreset]) -> String {
    let names = presets
        .iter()
        .map(|preset| format!("\"{}\"", preset.name()))
        .collect::<Vec<_>>()
        .join(", ");
    let presets_note = if presets.is_empty() {
        "\n# No stack was detected at the repository root: add the presets your project uses."
    } else {
        ""
    };
    // The effective clean command: the first preset's default (DEC-035, DEC-077).
    let clean_cmd_line = match presets.iter().find_map(|preset| preset.default_clean_cmd()) {
        Some(cmd) => format!("# clean_cmd = \"{cmd}\"  # preset default (DEC-077)"),
        None => "# clean_cmd = \"<command>\"".to_string(),
    };
    // `phase test-changed` supports the stack of every preset (DEC-079).
    let (test_cmd_line, lint_stages) = if presets.is_empty() {
        (
            "# test_cmd = \"<command that runs the tests>\"".to_string(),
            stage_example("quick", "<quick checks: fmt, lint, typecheck>"),
        )
    } else {
        (
            "# phase test-changed runs only the tests a change can reach; lint and format belong in [[test_stages]] below (DEC-079).\ntest_cmd = \"phase test-changed\"".to_string(),
            presets
                .iter()
                .map(|preset| stage_example(&format!("lint-{}", preset.name()), lint_cmd(*preset)))
                .collect::<Vec<_>>()
                .join("\n"),
        )
    };
    TEMPLATE
        .replace("{test_cmd_line}", &test_cmd_line)
        .replace("{lint_stages}", &lint_stages)
        .replace("{presets}", &names)
        .replace("{presets_note}", presets_note)
        .replace("{clean_cmd_line}", &clean_cmd_line)
}

/// Runs `phase init`.
///
/// The file goes to the root of the git checkout that contains `ctx.dir`, which
/// is where config discovery looks. An existing phase.toml is left alone unless
/// `--force` is given.
pub fn run(args: &InitArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let path = repo.root().join(CONFIG_FILE_NAME);
    let existed = path.exists();
    if existed && !args.force {
        return Err(PhaseError::invalid_args(format!(
            "{} already exists and was left unchanged",
            path.display()
        ))
        .with_hint("keep the file, or pass --force to overwrite it with the defaults")
        .with_fix("phase init --force"));
    }

    let presets = detect_presets(repo.root());
    write_atomic_str(&path, &render_config(&presets))?;

    let names: Vec<&str> = presets.iter().map(|preset| preset.name()).collect();
    let found = if names.is_empty() {
        "none".to_string()
    } else {
        names.join(", ")
    };
    let verb = if existed { "overwrote" } else { "wrote" };
    let human = format!(
        "{verb} {} with stack presets: {found}\nset live_check_cmd in phase.toml before phase start; it is empty",
        path.display()
    );
    let data = json!({
        "path": path.display().to_string(),
        "presets": names,
        "overwritten": existed,
    });
    Ok(Report::new("init", data, human).with_next(vec!["phase status".to_string()]))
}
