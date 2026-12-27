//! JS/TS (Vitest / Jest) test runner for `phase test-changed` (T-187).
//!
//! Untraced, it runs Vitest or Jest once per project with all selected test
//! files and a JSON report at `<phase_dir>/test-select/js.json`, parses the
//! report to determine each test file's pass/fail outcome and duration, and
//! prints a `PHASE-STEP` line per unit.
//!
//! Traced (M25, T-204), every test file is one Vitest or Jest run of its own
//! with the same base command and its own JSON report
//! ([`StackRunner::unit_command`]), so the run's whole process tree belongs
//! to that one unit.
//!
//! Shared calls (DEC-084): the traced Vitest files of a project run in one call
//! ([`StackRunner::shared_commands`]). Vitest runs each file in a worker process
//! of its own, but its main process reads the sources for all of them. A
//! reporter of phase, `src/assets/vitest-reporter.mjs`, writes which modules
//! Vitest loaded and what they import, and a worker reads a copy of each module
//! it runs. From both together [`StackRunner::split_shared`] knows the sources
//! of each file, also those that a test imports by a name it computes. A file
//! about which anything is not clear runs alone, and so does every Jest file.
//!
//! Test files (DEC-081): `vitest list --filesOnly --json` or `jest --listTests
//! --json`, with the same base command, says which files the project's own
//! config makes test files ([`StackRunner::list_test_files`]).
//!
//! Without a configured `js_runner`, a file for Node's own test runner
//! ([`NODE_KIND`], T-387) runs alone with `node --test <file>` and its exit
//! code decides. Before a found runner starts, phase looks whether it is
//! installed, so a missing one is one error and not a failure of every file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{Echo, RunOptions, RunOutcome, run_shell};
use crate::select::js::NODE_KIND;
use crate::select::rust_run::format_step_line;
use crate::select::trace::{self, SplitTrace, TraceLog};
use crate::select::{
    PassedUnit, Project, SharedCommand, SharedSplit, StackRunner, TestFiles, TestUnit, UnitCommand,
    UnitResult,
};

/// Relative path under `<phase_dir>` where Vitest/Jest writes its JSON report.
const REPORT_SUBDIR: &str = "test-select";
const REPORT_FILENAME: &str = "js.json";

/// The longest shared Vitest call, in UTF-16 units. `cmd.exe` refuses a line
/// above 8,191; the rest is for what npx and the `.cmd` files that start Vitest
/// put around the arguments.
pub const MAX_COMMAND_CHARS: usize = 6_000;

/// The part of [`MAX_COMMAND_CHARS`] for the two paths that
/// [`StackRunner::shared_files`] adds to a call.
const REPORT_ARGS_CHARS: usize = 600;

/// The first major version of Vitest whose files can share a call: it writes
/// the copies of the modules that its worker processes read.
const FIRST_SHARED_VITEST: u64 = 4;

/// The reporter of phase for a shared Vitest call.
const SHARED_REPORTER: &str = include_str!("../assets/vitest-reporter.mjs");

/// The reporter's name in the folder `node_modules` of the call. Node loads a
/// `.mjs` file in such a folder as it is; any other one goes through Vitest,
/// which would keep a copy of it in its cache for each call.
const SHARED_REPORTER_FILENAME: &str = "phase-vitest-reporter.mjs";

/// What the reporter writes, next to the JSON report of the call.
const CALL_REPORT_FILENAME: &str = "vitest-files.json";

/// How long Vitest or Jest may take to list its test files. It loads the
/// project's config and runs no test.
const LIST_TIME_LIMIT: Duration = Duration::from_secs(120);

/// How long a runner may take to print its version.
const VERSION_TIME_LIMIT: Duration = Duration::from_secs(60);

/// The npm error codes of a registry that gives no package. npx asks the
/// registry only for a runner that is not installed.
const NPM_FETCH_ERRORS: [&str; 8] = [
    "e404",
    "eai_again",
    "econnrefused",
    "econnreset",
    "enotcached",
    "enotfound",
    "etarget",
    "etimedout",
];

/// The most characters of the runner's own message in a reason.
const MAX_REASON_CHARS: usize = 300;

/// Which JS/TS test runner CLI conventions to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsRunnerKind {
    /// Vitest (`run <files> --reporter=json --outputFile=...`).
    Vitest,
    /// Jest (`--runTestsByPath <files> --json --outputFile=...`).
    Jest,
}

/// Resolved JS/TS test runner command and kind for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedJsRunner {
    /// The base shell command (for example `pnpm exec vitest` or `npx jest`).
    pub command: String,
    /// Which CLI flag convention to use.
    pub kind: JsRunnerKind,
}

/// Runs selected JS/TS test units using Vitest or Jest and a JSON report.
#[derive(Debug, Clone, Default)]
pub struct JsRunner {
    /// Configured JS/TS runner from `[test_select] js_runner`.
    pub js_runner: Option<String>,
    /// The project folder and command of each found runner that is installed.
    installed: Arc<Mutex<BTreeSet<(PathBuf, String)>>>,
    /// Whether the traced Vitest files of a project share a call
    /// (`[test_select] vitest_batch`).
    share_calls: bool,
}

impl JsRunner {
    /// Creates a runner with an optional `[test_select] js_runner` override. Each
    /// file has its own call, see [`JsRunner::with_shared_calls`].
    pub fn new(js_runner: Option<String>) -> Self {
        Self {
            js_runner,
            installed: Arc::default(),
            share_calls: false,
        }
    }

    /// Sets whether the traced Vitest files of a project share a call.
    pub fn with_shared_calls(mut self, share_calls: bool) -> Self {
        self.share_calls = share_calls;
        self
    }

    /// The configured `js_runner`, `None` when it is unset or blank.
    fn configured(&self) -> Option<&str> {
        self.js_runner
            .as_deref()
            .map(str::trim)
            .filter(|command| !command.is_empty())
    }

    /// True when `unit` runs with `node --test`. A configured `js_runner` gets
    /// every file.
    fn uses_node(&self, unit: &TestUnit) -> bool {
        unit.run.kind == NODE_KIND && self.configured().is_none()
    }

    /// Refuses when the runner that phase found for the project is not
    /// installed. A configured `js_runner` is not checked.
    fn check_installed(
        &self,
        root: &Path,
        project_dir: &str,
        runner: &ResolvedJsRunner,
    ) -> Result<(), PhaseError> {
        if self.configured().is_some() {
            return Ok(());
        }
        let cwd = join_dir(root, project_dir);
        let (name, bin) = match runner.kind {
            JsRunnerKind::Vitest => ("Vitest", "vitest"),
            JsRunnerKind::Jest => ("Jest", "jest"),
        };
        let key = (cwd, runner.command.clone());
        // Held during the check, so a project is looked at once.
        let mut installed = self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if installed.contains(&key) {
            return Ok(());
        }
        let cwd = &key.0;
        let manager = runner.command.split_whitespace().next().unwrap_or_default();
        let has_files = has_local_bin(root, cwd, bin) && is_on_path(manager);
        if !has_files {
            let command = build_version_command(&runner.command);
            let options = RunOptions::new()
                .cwd(cwd)
                .time_limit(VERSION_TIME_LIMIT)
                .env("NO_COLOR", "1")
                .env("npm_config_yes", "false");
            let outcome = run_shell(&command, &trace::strip_session_env_options(options))?;
            if says_not_installed(bin, &outcome) {
                let project = if project_dir.is_empty() {
                    "in the repository root".to_string()
                } else {
                    format!("`{project_dir}`")
                };
                return Err(PhaseError::prereq_missing(format!(
                    "{name}, the test runner found for the JS/TS project {project}, is not installed: `{}` does not start",
                    runner.command
                ))
                .with_hint(format!(
                    "install the packages of the project with {name}, or set js_runner under [test_select] in phase.toml to the command that runs its tests"
                )));
            }
        }
        installed.insert(key);
        Ok(())
    }

    /// Resolves the base command and runner kind for `project_cwd` (walking up
    /// to `root` for workspace `package.json` and lock files).
    pub fn resolve_runner(&self, root: &Path, project_cwd: &Path) -> ResolvedJsRunner {
        if let Some(cmd) = self.configured() {
            let lower = cmd.to_ascii_lowercase();
            let kind = if lower.contains("vitest") {
                JsRunnerKind::Vitest
            } else if lower.contains("jest") {
                JsRunnerKind::Jest
            } else if has_vitest_dependency(root, project_cwd) {
                JsRunnerKind::Vitest
            } else {
                JsRunnerKind::Jest
            };
            return ResolvedJsRunner {
                command: cmd.to_string(),
                kind,
            };
        }

        let kind = if has_vitest_dependency(root, project_cwd) {
            JsRunnerKind::Vitest
        } else {
            JsRunnerKind::Jest
        };
        let pm = detect_package_manager_exec(root, project_cwd);
        let bin = match kind {
            JsRunnerKind::Vitest => "vitest",
            JsRunnerKind::Jest => "jest",
        };
        ResolvedJsRunner {
            command: format!("{pm} {bin}"),
            kind,
        }
    }
}

impl StackRunner for JsRunner {
    fn run(
        &self,
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        echo: Echo,
    ) -> Result<Vec<UnitResult>, PhaseError> {
        if units.is_empty() {
            return Ok(Vec::new());
        }

        let (node_units, units): (Vec<&TestUnit>, Vec<&TestUnit>) =
            units.iter().partition(|unit| self.uses_node(unit));
        let units = units.as_slice();
        let cwd = project_cwd(root, project);
        let resolved = self.resolve_runner(root, &cwd);
        if !units.is_empty() {
            self.check_installed(root, &project.dir, &resolved)?;
        }
        let mut node_results = run_node_units(&cwd, project, &node_units, echo)?;
        if units.is_empty() {
            return Ok(node_results);
        }

        let report_path = json_report_path(root);
        if let Some(parent) = report_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Remove any stale report from an earlier run so a failed invocation
        // cannot accidentally reuse old results.
        let _ = fs::remove_file(&report_path);

        let command = build_js_command(
            &resolved.command,
            resolved.kind,
            &report_path,
            &project.dir,
            units,
        );
        let options = trace::strip_session_env_options(RunOptions::new().cwd(&cwd).echo(echo));
        let outcome = run_shell(&command, &options)?;
        let results = report_results(&project.dir, &cwd, units, &report_path, &outcome, echo);

        for result in &results {
            emit_step(result, echo);
        }

        node_results.extend(results);
        Ok(node_results)
    }

    /// Asks Vitest or Jest. npx must not download a runner that is not
    /// installed only to ask it, so it may not say yes to that.
    fn list_test_files(&self, root: &Path, project_dir: &str) -> Result<TestFiles, PhaseError> {
        let cwd = join_dir(root, project_dir);
        let resolved = self.resolve_runner(root, &cwd);
        let command = build_list_command(&resolved.command, resolved.kind);
        let options = RunOptions::new()
            .cwd(&cwd)
            .time_limit(LIST_TIME_LIMIT)
            .unset("FORCE_COLOR")
            .env("NO_COLOR", "1")
            .env("npm_config_yes", "false");
        let outcome = run_shell(&command, &trace::strip_session_env_options(options))?;
        if !outcome.success() {
            let reason = list_failure(&command, &outcome);
            return Ok(TestFiles::Failed(reason));
        }
        Ok(match parse_file_list(&outcome.stdout) {
            Some(files) => {
                let paths = RepoPaths::new(root, &cwd);
                TestFiles::Listed(files.iter().map(|file| paths.relative(file)).collect())
            }
            None => TestFiles::Failed(format!("`{command}` printed no list of files")),
        })
    }

    /// One Vitest or Jest run for `unit` alone: the same base command as
    /// [`StackRunner::run`], with its own JSON report in `report_dir`. A file
    /// for Node's own runner gets `node --test` and no report.
    fn unit_command(
        &self,
        root: &Path,
        project: &Project,
        unit: &TestUnit,
        report_dir: &Path,
    ) -> Result<Option<UnitCommand>, PhaseError> {
        let cwd = project_cwd(root, project);
        if self.uses_node(unit) {
            return Ok(Some(UnitCommand {
                command: build_node_command(&project.dir, unit),
                cwd,
                report: None,
                env: Vec::new(),
            }));
        }
        let report = report_dir.join(REPORT_FILENAME);
        let resolved = self.resolve_runner(root, &cwd);
        self.check_installed(root, &project.dir, &resolved)?;
        let command = build_js_command(
            &resolved.command,
            resolved.kind,
            &report,
            &project.dir,
            &[unit],
        );
        Ok(Some(UnitCommand {
            command,
            cwd,
            report: Some(report),
            env: Vec::new(),
        }))
    }

    /// The unit's result from its own JSON report, judged as in
    /// [`StackRunner::run`]; a missing or unreadable report fails the unit. The
    /// exit code decides for a file that ran with `node --test`.
    fn unit_result(
        &self,
        unit: &TestUnit,
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> UnitResult {
        if self.uses_node(unit) {
            return node_result(unit, outcome);
        }
        let report = command
            .report
            .clone()
            .unwrap_or_else(|| command.cwd.join(REPORT_FILENAME));
        let mut results = report_results(
            &unit.project_dir,
            &command.cwd,
            &[unit],
            &report,
            outcome,
            echo,
        );
        results.pop().unwrap_or_else(|| UnitResult {
            id: unit.id.clone(),
            passed: false,
            seconds: outcome.duration_ms as f64 / 1000.0,
        })
    }

    /// Vitest calls for the files of a project, unless `[test_select]
    /// vitest_batch` is off or the installed Vitest is too old. A file for Node's
    /// own runner stays alone.
    fn shared_commands<'a>(
        &self,
        root: &Path,
        project: &Project,
        units: &[&'a TestUnit],
    ) -> Result<Vec<SharedCommand<'a>>, PhaseError> {
        let cwd = project_cwd(root, project);
        let resolved = self.resolve_runner(root, &cwd);
        let units: Vec<&TestUnit> = units
            .iter()
            .copied()
            .filter(|unit| !self.uses_node(unit) && unit.run.args.is_empty())
            .collect();
        if !self.share_calls
            || units.len() < 2
            || resolved.kind != JsRunnerKind::Vitest
            || installed_vitest_major(root, &cwd).is_some_and(|major| major < FIRST_SHARED_VITEST)
        {
            return Ok(Vec::new());
        }
        self.check_installed(root, &project.dir, &resolved)?;
        Ok(split_calls(&resolved.command, &project.dir, &units)
            .into_iter()
            .filter(|call| call.len() > 1)
            .map(|call| SharedCommand {
                command: UnitCommand {
                    command: build_shared_command(&resolved.command, &project.dir, &call),
                    cwd: cwd.clone(),
                    report: None,
                    env: Vec::new(),
                },
                units: call,
            })
            .collect())
    }

    /// Adds the JSON report and the reporter of phase to a shared Vitest call.
    fn shared_files(&self, command: &mut UnitCommand, dir: &Path) -> Vec<(PathBuf, &'static str)> {
        let report = dir.join(REPORT_FILENAME);
        let reporter = dir.join("node_modules").join(SHARED_REPORTER_FILENAME);
        for (option, path) in [("--outputFile", &report), ("--reporter", &reporter)] {
            let argument = format!("{option}={}", normalize_path(&path.to_string_lossy()));
            command.command.push(' ');
            command.command.push_str(&shell_quote(&argument));
        }
        command.report = Some(report);
        vec![(reporter, SHARED_REPORTER)]
    }

    /// The results of `units` from the JSON report of their shared call. `None`
    /// when the report cannot be read, a file that is none of them failed, or
    /// Vitest ended with an error that no file has.
    fn shared_results(
        &self,
        units: &[&TestUnit],
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> Option<Vec<UnitResult>> {
        let project_dir = &units.first()?.project_dir;
        let report = command.report.as_ref()?;
        let suites = match read_suites(report) {
            Ok(suites) => suites,
            Err(reason) => {
                emit_report_error(echo, report, &reason);
                return None;
            }
        };
        let (results, call_failed) =
            file_results(project_dir, &command.cwd, units, &suites, outcome.exit_code);
        (!call_failed).then_some(results)
    }

    /// Splits a shared Vitest call with what the reporter of phase wrote.
    fn split_shared(
        &self,
        units: &[&TestUnit],
        command: &UnitCommand,
        outcome: &RunOutcome,
        trace: SplitTrace,
        echo: Echo,
    ) -> SharedSplit {
        let mut split = SharedSplit::default();
        let call = match CallReport::read(command) {
            Ok(call) => call,
            Err(reason) => {
                split.run_alone(units, &reason);
                return split;
            }
        };
        let paths = UnitPaths::new(units, &command.cwd);
        for (file, reason) in &call.alone {
            if let Some(unit) = paths.unit(file) {
                split.run_alone(&[unit], reason);
            }
        }
        let ran: Vec<&TestUnit> = units
            .iter()
            .copied()
            .filter(|unit| !split.alone.contains_key(&unit.id))
            .collect();
        if ran.is_empty() {
            return split;
        }
        if let Some(reason) = call.failure(outcome) {
            split.run_alone(&ran, &reason);
            return split;
        }
        let Some(results) = self.shared_results(&ran, command, outcome, echo) else {
            split.run_alone(&ran, "the shared call failed as a whole");
            return split;
        };
        let (mut tests, unknown) = match call.split(trace, &paths) {
            Ok(call) => {
                split.shared = call.shared;
                split.divided = call.divided;
                let unknown = "no worker process is known that loaded the file";
                (call.tests, unknown.to_string())
            }
            Err(reason) => (BTreeMap::new(), reason),
        };
        for result in results {
            let id = result.id.clone();
            match tests.remove(&id) {
                Some((own, used)) if result.passed => {
                    split.passed.insert(id, PassedUnit { result, own, used });
                }
                known if !result.passed => {
                    split.failed.insert(id, known.unwrap_or_default().0);
                }
                _ => {
                    split.alone.insert(id, unknown.clone());
                }
            }
        }
        split
    }
}

/// What the reporter of phase wrote about a shared Vitest call.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CallReport {
    /// Why the reporter could not say anything.
    error: Option<String>,
    /// How the run ended: `passed`, `failed` or `interrupted`.
    end: Option<String>,
    /// How many errors no test has, such as an unhandled rejection.
    errors: usize,
    /// Each file that Vitest runs in a way phase cannot split, with the reason.
    alone: Vec<(String, String)>,
    /// Every file that ran, once for each Vitest project that has it.
    tests: Vec<RanTest>,
    /// Every module that Vitest loaded.
    modules: Vec<VitestModule>,
    /// The Vitest config and what it imports.
    config: Vec<String>,
}

/// A test file that ran in a shared Vitest call.
#[derive(Debug, Deserialize)]
struct RanTest {
    file: String,
    /// The number of its worker process; Vitest 4 does not say it.
    worker: Option<u64>,
    /// The numbers of the modules that are the file itself.
    modules: Vec<usize>,
}

/// A module that Vitest loaded: its file, the copy that the worker processes
/// read, and the numbers of the modules it imports. A module that a plugin made
/// has no file.
#[derive(Debug, Deserialize)]
struct VitestModule(Option<String>, Option<String>, Vec<usize>);

/// The trace of a shared Vitest call, see [`SharedSplit`].
struct CallSplit {
    /// Unit id -> what the file's own processes observed, and the files that
    /// Vitest loaded for it.
    tests: BTreeMap<String, (TraceLog, BTreeSet<String>)>,
    shared: TraceLog,
    divided: BTreeSet<String>,
}

impl CallReport {
    /// Reads the report of the call that ran `command`.
    fn read(command: &UnitCommand) -> Result<Self, String> {
        let missing = |why: String| format!("the reporter of phase left no report ({why})");
        let folder = command.report.as_deref().and_then(Path::parent);
        let path = folder
            .ok_or_else(|| missing("the call has no folder".to_string()))?
            .join(CALL_REPORT_FILENAME);
        let text = fs::read_to_string(path).map_err(|error| missing(error.to_string()))?;
        serde_json::from_str(&text).map_err(|error| missing(error.to_string()))
    }

    /// Why nothing in this report counts for a single file, if so. An error that
    /// no test has can come from any file of the call.
    fn failure(&self, outcome: &RunOutcome) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(format!("the reporter of phase failed: {error}"));
        }
        if self.end.as_deref() == Some("interrupted") {
            return Some("the shared call was interrupted".to_string());
        }
        (self.errors > 0 && !outcome.success())
            .then(|| "the shared call had an error that belongs to no test".to_string())
    }

    /// Splits `trace`, which is split by worker number, by test file.
    ///
    /// The worker of a file is the one that read the copy of that file; the
    /// number that Vitest names must be the same. A file without such a worker
    /// is left out, and the worker processes that are left over count for these
    /// files. An error says why nothing can be split.
    ///
    /// A file used the modules that its worker read, itself, and everything they
    /// import. What is neither of any file nor imported by one of them was loaded
    /// for all: the modules of `globalSetup`, for example.
    fn split(&self, trace: SplitTrace, paths: &UnitPaths<'_>) -> Result<CallSplit, String> {
        if let Some(why) = trace.unusable {
            return Err(why.reason);
        }
        let copies = self.copies();
        let mut loaded: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
        for (number, log) in &trace.files {
            let read = log.opened.iter();
            let modules = read.filter_map(|path| copies.get(&copy_key(path)));
            loaded.insert(number, modules.flatten().copied().collect());
        }

        let mut workers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut used: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
        let mut unknown = BTreeSet::new();
        for test in &self.tests {
            let named = test.worker.map(|number| number.to_string());
            let numbers: BTreeSet<&str> = loaded
                .iter()
                .filter(|(_, modules)| test.modules.iter().any(|own| modules.contains(own)))
                .map(|(number, _)| *number)
                .filter(|number| named.as_deref().is_none_or(|named| named == *number))
                .collect();
            if numbers.is_empty() {
                unknown.insert(test.file.as_str());
            } else {
                let of_file = workers.entry(test.file.clone()).or_default();
                of_file.extend(numbers.iter().map(ToString::to_string));
            }
            let of_workers = numbers.iter().filter_map(|number| loaded.get(number));
            let start = of_workers.flatten().chain(&test.modules).copied();
            let modules = self.reach(start);
            used.entry(&test.file).or_default().extend(modules);
        }
        let known: BTreeSet<&String> = workers.values().flatten().collect();
        let rest: BTreeSet<String> = trace
            .files
            .keys()
            .filter(|number| !known.contains(number))
            .cloned()
            .collect();
        if rest.len() > unknown.len() {
            return Err(format!(
                "{} worker processes ran no known test file",
                rest.len() - unknown.len()
            ));
        }
        let of_rest = rest.iter().filter_map(|number| loaded.get(number.as_str()));
        let mut of_tests = self.reach(of_rest.flatten().copied());
        of_tests.extend(used.values().flatten());
        if !rest.is_empty() {
            workers.insert("a file without a known worker process".to_string(), rest);
        }
        let trace = trace.by_test_file(&workers);
        if let Some(why) = trace.unusable {
            return Err(why.reason);
        }

        let of_all =
            self.reach((0..self.modules.len()).filter(|module| !of_tests.contains(module)));
        let for_all: BTreeSet<&str> = self
            .files(&of_all)
            .chain(self.config.iter().map(String::as_str))
            .collect();
        let test_files = self.tests.iter().map(|test| test.file.as_str());
        let left_out = self.alone.iter().map(|(file, _)| file.as_str());
        let sources = self.files(&of_tests).filter(|file| !is_package_file(file));
        let divided = sources
            .chain(test_files)
            .chain(left_out)
            .filter(|file| !for_all.contains(file))
            .chain(self.modules.iter().filter_map(|module| module.1.as_deref()))
            .map(str::to_string)
            .collect();

        let mut files = trace.files;
        let mut tests = BTreeMap::new();
        for (file, modules) in used {
            // In no call is a file both known and unknown, unless two Vitest
            // projects have it. What is unknown about one of them counts.
            if unknown.contains(file) {
                continue;
            }
            if let (Some(unit), Some(own)) = (paths.unit(file), files.remove(file)) {
                let used = self.files(&modules).map(str::to_string).collect();
                tests.insert(unit.id.clone(), (own, used));
            }
        }
        Ok(CallSplit {
            tests,
            shared: trace.shared,
            divided,
        })
    }

    /// The numbers of the modules by the [`copy_key`] of their copy.
    fn copies(&self) -> BTreeMap<String, Vec<usize>> {
        let mut copies: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (number, module) in self.modules.iter().enumerate() {
            if let Some(copy) = &module.1 {
                copies.entry(copy_key(copy)).or_default().push(number);
            }
        }
        copies
    }

    /// The modules of `start` and everything they import.
    fn reach(&self, start: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let mut open: Vec<usize> = start.into_iter().collect();
        let mut found = BTreeSet::new();
        while let Some(number) = open.pop() {
            if let Some(module) = self.modules.get(number)
                && found.insert(number)
            {
                open.extend(&module.2);
            }
        }
        found
    }

    /// The files of `modules`.
    fn files<'r>(&'r self, modules: &BTreeSet<usize>) -> impl Iterator<Item = &'r str> {
        let files = modules
            .iter()
            .filter_map(|number| self.modules.get(*number));
        let files: Vec<&str> = files.filter_map(|module| module.0.as_deref()).collect();
        files.into_iter()
    }
}

/// The last three names of the path of a module copy, which are the same however
/// the folders above are written (such as `C:\Users\RUNNER~1`): the folder of the
/// run, that of the environment and the name, which is a hash.
fn copy_key(path: &str) -> String {
    let path = path.replace('\\', "/").to_lowercase();
    let start = path.rmatch_indices('/').nth(2).map_or(0, |(at, _)| at + 1);
    path.get(start..).unwrap_or_default().to_string()
}

/// True for a file of an installed package.
fn is_package_file(file: &str) -> bool {
    file.split(['/', '\\']).any(|name| name == "node_modules")
}

/// Finds the unit of a test file that Vitest names.
struct UnitPaths<'a> {
    paths: RepoPaths,
    /// The repository-relative path of each unit's file, see [`UnitPaths::key`].
    units: BTreeMap<String, &'a TestUnit>,
}

impl<'a> UnitPaths<'a> {
    /// `units` are of one project, whose folder is `cwd`.
    fn new(units: &[&'a TestUnit], cwd: &Path) -> Self {
        let project_dir = units.first().map_or("", |unit| unit.project_dir.as_str());
        let depth = project_dir.split('/').filter(|name| !name.is_empty());
        let root = cwd.ancestors().nth(depth.count()).unwrap_or(cwd);
        let key_of =
            |unit: &TestUnit| Self::key(&UnitMatcher::new(project_dir, cwd, unit).repo_rel);
        Self {
            paths: RepoPaths::new(root, cwd),
            units: units.iter().map(|&unit| (key_of(unit), unit)).collect(),
        }
    }

    fn key(path: &str) -> String {
        if cfg!(windows) {
            path.to_lowercase()
        } else {
            path.to_string()
        }
    }

    fn unit(&self, file: &str) -> Option<&'a TestUnit> {
        let path = Self::key(&self.paths.relative(file));
        self.units.get(&path).copied()
    }
}

/// The major version of the Vitest that is installed for the project, `None`
/// when `node_modules` does not say it.
fn installed_vitest_major(root: &Path, project_cwd: &Path) -> Option<u64> {
    ancestor_dirs(root, project_cwd).iter().find_map(|dir| {
        let package = dir.join("node_modules").join("vitest").join("package.json");
        let package: Value = serde_json::from_str(&fs::read_to_string(package).ok()?).ok()?;
        let version = package.get("version")?.as_str()?;
        version.split('.').next()?.parse().ok()
    })
}

/// Builds the Vitest command that runs `units` in one call, without the paths
/// that [`StackRunner::shared_files`] adds. With a `bail` of the config, Vitest
/// would report the files that it cancels after a failure as passed.
fn build_shared_command(base_cmd: &str, project_dir: &str, units: &[&TestUnit]) -> String {
    let mut parts = vec![base_cmd.trim().to_string(), "run".to_string()];
    push_unit_files(&mut parts, project_dir, units);
    parts.push("--bail=0".to_string());
    parts.push("--reporter=json".to_string());
    parts.join(" ")
}

/// Splits `units` into calls of at most [`MAX_COMMAND_CHARS`]. A file whose
/// command is too long on its own is one call.
fn split_calls<'a>(
    base_cmd: &str,
    project_dir: &str,
    units: &[&'a TestUnit],
) -> Vec<Vec<&'a TestUnit>> {
    let mut calls = Vec::new();
    let mut call: Vec<&TestUnit> = Vec::new();
    for &unit in units {
        call.push(unit);
        let command = build_shared_command(base_cmd, project_dir, &call);
        if call.len() > 1 && command_chars(&command) + REPORT_ARGS_CHARS > MAX_COMMAND_CHARS {
            call.pop();
            calls.push(std::mem::replace(&mut call, vec![unit]));
        }
    }
    calls.push(call);
    calls
}

/// The length of `command` as `cmd.exe` gets it from npx, in UTF-16 units: npx
/// puts up to three `^` before each character that means something to `cmd.exe`.
fn command_chars(command: &str) -> usize {
    let is_special = |ch: &char| " !%^&()<>|\"".contains(*ch);
    command.encode_utf16().count() + 3 * command.chars().filter(is_special).count()
}

/// Runs each of `units` alone with `node --test`.
fn run_node_units(
    cwd: &Path,
    project: &Project,
    units: &[&TestUnit],
    echo: Echo,
) -> Result<Vec<UnitResult>, PhaseError> {
    let mut results = Vec::with_capacity(units.len());
    for unit in units {
        let options = trace::strip_session_env_options(RunOptions::new().cwd(cwd).echo(echo));
        let outcome = run_shell(&build_node_command(&project.dir, unit), &options)?;
        let result = node_result(unit, &outcome);
        emit_step(&result, echo);
        results.push(result);
    }
    Ok(results)
}

/// The result of a `node --test` run of `unit`, by its exit code.
fn node_result(unit: &TestUnit, outcome: &RunOutcome) -> UnitResult {
    UnitResult {
        id: unit.id.clone(),
        passed: outcome.success(),
        seconds: outcome.duration_ms as f64 / 1000.0,
    }
}

/// Builds the command that runs the test file of `unit` with Node's own runner.
///
/// `node --test` reads its file arguments as patterns, and `[ ] { } ( ) ! + @ * ?`
/// are pattern syntax there. A file such as `tests/[id].test.mjs` matches
/// nothing: Node 24 then runs 0 tests and exits 0, so phase counted the file as
/// passed (T-406). For such a path `--test` is left out and the command is
/// `node <file>`: Node runs the tests of the file itself and exits 1 when one
/// of them fails.
pub fn build_node_command(project_dir: &str, unit: &TestUnit) -> String {
    let rel = project_relative_path(project_dir, &unit.run.target);
    let mut parts = vec!["node".to_string()];
    if !rel.contains(['[', ']', '{', '}', '(', ')', '!', '+', '@', '*', '?']) {
        parts.push("--test".to_string());
    }
    push_unit_files(&mut parts, project_dir, &[unit]);
    parts.join(" ")
}

/// Builds the command that prints the version of a found runner. bunx must be
/// told not to download it; for npx an environment variable says so.
fn build_version_command(base_cmd: &str) -> String {
    match base_cmd.strip_prefix("bunx ") {
        Some(rest) => format!("bunx --no-install {rest} --version"),
        None => format!("{base_cmd} --version"),
    }
}

/// True when the output of a runner's version command means that `bin` or its
/// package manager is not installed. Any other failure does not say so.
pub fn says_not_installed(bin: &str, outcome: &RunOutcome) -> bool {
    if outcome.success() || outcome.timed_out {
        return false;
    }
    if outcome.command_not_found() {
        return true;
    }
    let output = format!("{}\n{}", outcome.stdout, outcome.stderr).to_ascii_lowercase();
    let messages = [
        // npx, which may not download it
        "npx canceled".to_string(),
        format!("command not found: {bin}"),
        // pnpm and Yarn 1
        format!("command \"{bin}\" not found"),
        // Yarn 2 and later
        format!("couldn't find a script named \"{bin}\""),
        // bunx
        "--no-install was passed".to_string(),
    ];
    let no_package = output.lines().any(|line| {
        ["npm error code ", "npm err! code "]
            .iter()
            .find_map(|start| line.trim().strip_prefix(start))
            .is_some_and(|code| NPM_FETCH_ERRORS.contains(&code.trim()))
    });
    no_package || messages.iter().any(|message| output.contains(message))
}

/// True when `node_modules/.bin` of the project or a folder above it, up to
/// `root`, has the program `bin`.
fn has_local_bin(root: &Path, project_cwd: &Path, bin: &str) -> bool {
    ancestor_dirs(root, project_cwd)
        .iter()
        .any(|dir| has_program(&dir.join("node_modules").join(".bin"), bin))
}

/// True when a folder of `PATH` has the program `name`.
fn is_on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| has_program(&dir, name)))
}

fn has_program(dir: &Path, name: &str) -> bool {
    let endings: &[&str] = if cfg!(windows) {
        &[".cmd", ".exe", ".bat"]
    } else {
        &[""]
    };
    endings
        .iter()
        .any(|ending| dir.join(format!("{name}{ending}")).is_file())
}

/// Builds the command that makes Vitest or Jest print its test files as JSON.
pub fn build_list_command(base_cmd: &str, kind: JsRunnerKind) -> String {
    let args = match kind {
        JsRunnerKind::Vitest => "list --filesOnly --json",
        JsRunnerKind::Jest => "--listTests --json",
    };
    format!("{} {args}", base_cmd.trim())
}

/// The files of a list that Vitest (`[{"file": "<path>"}]`) or Jest
/// (`["<path>"]`) printed, `None` when there is none. A package manager or the
/// config may print lines of its own around it, so the last list counts.
pub fn parse_file_list(stdout: &str) -> Option<Vec<String>> {
    let mut found = None;
    let mut rest = stdout;
    while !rest.is_empty() {
        let line_end = rest.find('\n').map_or(rest.len(), |at| at + 1);
        let mut next = line_end;
        if rest.trim_start_matches([' ', '\t']).starts_with('[') {
            let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
            if let Some(Ok(Value::Array(entries))) = values.next()
                && let Some(files) = entries.iter().map(listed_file).collect()
            {
                found = Some(files);
                next = next.max(values.byte_offset());
            }
        }
        rest = rest.get(next..).unwrap_or_default();
    }
    found
}

fn listed_file(entry: &Value) -> Option<String> {
    let path = entry.as_str().or_else(|| entry.get("file")?.as_str())?;
    Some(path.to_string())
}

/// Why `command` could not list the test files: the exit code and the line of
/// its output that names the error, else the last line.
fn list_failure(command: &str, outcome: &RunOutcome) -> String {
    if outcome.timed_out {
        return format!(
            "`{command}` did not end within {} seconds",
            LIST_TIME_LIMIT.as_secs()
        );
    }
    if outcome.command_not_found() {
        return format!("the command of `{command}` was not found");
    }
    let lines = |text: &str| -> Vec<String> {
        text.lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    };
    let (errors, output) = (lines(&outcome.stderr), lines(&outcome.stdout));
    let message = [&errors, &output]
        .into_iter()
        .find_map(|lines| lines.iter().find(|line| names_error(line)))
        .or_else(|| errors.last())
        .or_else(|| output.last());
    let mut reason = format!("`{command}` ended with exit code {}", outcome.exit_code);
    if let Some(message) = message {
        reason.push_str(": ");
        reason.extend(message.chars().take(MAX_REASON_CHARS));
    }
    reason
}

/// True for a line such as `CACError: Unknown option` or `npm error npx
/// canceled`, not for the source line that threw the error.
fn names_error(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or_default();
    let lower = first.to_ascii_lowercase();
    lower.ends_with("error:") || line.starts_with("npm error") || line.starts_with("npm ERR!")
}

/// Turns the paths a runner prints into repository-relative ones.
pub(crate) struct RepoPaths {
    cwd: PathBuf,
    /// The repository root as phase knows it and as the file system does; a
    /// runner may print either.
    roots: Vec<String>,
}

impl RepoPaths {
    pub(crate) fn new(root: &Path, cwd: &Path) -> Self {
        let real_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        Self {
            cwd: cwd.to_path_buf(),
            roots: vec![absolute_text(root), absolute_text(&real_root)],
        }
    }

    /// `file` relative to the repository, with `/`; a file outside of it keeps
    /// its absolute path.
    pub(crate) fn relative(&self, file: &str) -> String {
        let path = self.cwd.join(file);
        let text = absolute_text(&path);
        self.below_root(&text)
            .or_else(|| self.below_root(&absolute_text(&fs::canonicalize(&path).ok()?)))
            .unwrap_or(text)
    }

    fn below_root(&self, path: &str) -> Option<String> {
        self.roots.iter().find_map(|root| {
            let (start, rest) = path.split_at_checked(root.len())?;
            let rest = rest.strip_prefix('/')?;
            path_eq(start, root).then(|| rest.to_string())
        })
    }
}

/// `path` with `/`, without `.` and `..` parts and without the `\\?\` prefix
/// that Windows gives a real path.
fn absolute_text(path: &Path) -> String {
    let text = normalize_path(&path.to_string_lossy());
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    resolve_dots(text.trim_end_matches('/'))
}

/// `path` (with `/`) without its `.` and `..` parts.
pub(crate) fn resolve_dots(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        let is_below = parts.last().is_some_and(|last| !matches!(*last, "" | ".."));
        match part {
            "." => {}
            ".." if is_below => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

/// The results of `units` from the JSON report at `report_path` after a run
/// that ended with `outcome`; a missing or unreadable report fails every unit
/// and says why.
fn report_results(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    report_path: &Path,
    outcome: &RunOutcome,
    echo: Echo,
) -> Vec<UnitResult> {
    match read_suites(report_path) {
        Ok(suites) => evaluate_units(project_dir, project_cwd, units, &suites, outcome.exit_code),
        Err(reason) => {
            emit_report_error(echo, report_path, &reason);
            fail_all_units(units, outcome.duration_ms as f64 / 1000.0)
        }
    }
}

/// The suites of the JSON report at `path`, or why it cannot be read.
fn read_suites(path: &Path) -> Result<Vec<JsSuiteResult>, String> {
    parse_js_report(&fs::read_to_string(path).map_err(|error| error.to_string())?)
}

/// One test file suite parsed from a Vitest or Jest JSON report.
#[derive(Debug, Clone, PartialEq)]
pub struct JsSuiteResult {
    /// Suite file path as reported by Vitest/Jest.
    pub name: String,
    /// True when the suite's status is `"passed"`.
    pub passed: bool,
    /// Execution duration in seconds.
    pub seconds: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawJsReport {
    #[serde(default)]
    test_results: Option<Vec<RawJsSuite>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawJsSuite {
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    start_time: Option<f64>,
    #[serde(default)]
    end_time: Option<f64>,
    #[serde(default)]
    assertion_results: Vec<RawJsAssertion>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawJsAssertion {
    #[serde(default)]
    duration: Option<f64>,
}

/// Builds the full Vitest or Jest shell command for one project run.
pub fn build_js_command(
    base_cmd: &str,
    kind: JsRunnerKind,
    report_path: &Path,
    project_dir: &str,
    units: &[&TestUnit],
) -> String {
    let mut parts = Vec::with_capacity(units.len() + 5);
    parts.push(base_cmd.trim().to_string());

    let output_arg = format!("--outputFile={}", report_path.to_string_lossy());
    match kind {
        JsRunnerKind::Vitest => {
            parts.push("run".to_string());
            push_unit_files(&mut parts, project_dir, units);
            parts.push("--reporter=json".to_string());
            parts.push(shell_quote(&output_arg));
        }
        JsRunnerKind::Jest => {
            parts.push("--runTestsByPath".to_string());
            push_unit_files(&mut parts, project_dir, units);
            parts.push("--json".to_string());
            parts.push(shell_quote(&output_arg));
        }
    }

    parts.join(" ")
}

fn push_unit_files(parts: &mut Vec<String>, project_dir: &str, units: &[&TestUnit]) {
    for unit in units {
        let rel = project_relative_path(project_dir, &unit.run.target);
        parts.push(shell_quote(rel));
        for arg in &unit.run.args {
            parts.push(shell_quote(arg));
        }
    }
}

/// Parses a Vitest or Jest JSON report into per-file [`JsSuiteResult`] entries.
pub fn parse_js_report(json: &str) -> Result<Vec<JsSuiteResult>, String> {
    let trimmed = json.trim();
    if trimmed.is_empty() {
        return Err("JS/TS JSON report is empty".to_string());
    }
    let raw: RawJsReport =
        serde_json::from_str(trimmed).map_err(|err| format!("invalid JS/TS JSON report: {err}"))?;
    let Some(test_results) = raw.test_results else {
        return Err("JS/TS JSON report is missing `testResults`".to_string());
    };

    let suites = test_results
        .into_iter()
        .map(|suite| {
            let seconds = suite_duration_seconds(&suite);
            let passed = suite.status.eq_ignore_ascii_case("passed");
            JsSuiteResult {
                name: suite.name,
                passed,
                seconds,
            }
        })
        .collect();
    Ok(suites)
}

fn suite_duration_seconds(suite: &RawJsSuite) -> f64 {
    if let (Some(start), Some(end)) = (suite.start_time, suite.end_time) {
        let delta_ms = end - start;
        if delta_ms.is_finite() && delta_ms >= 0.0 {
            return delta_ms / 1000.0;
        }
    }
    let summed_ms: f64 = suite
        .assertion_results
        .iter()
        .filter_map(|a| a.duration)
        .filter(|d| d.is_finite() && *d >= 0.0)
        .sum();
    if summed_ms > 0.0 {
        summed_ms / 1000.0
    } else {
        0.0
    }
}

/// Evaluates each selected unit against the parsed Vitest/Jest suites and
/// process exit code.
pub fn evaluate_units(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    suites: &[JsSuiteResult],
    exit_code: i32,
) -> Vec<UnitResult> {
    file_results(project_dir, project_cwd, units, suites, exit_code).0
}

/// The results of [`evaluate_units`], and whether every unit failed only because
/// of a failure that belongs to none of them.
fn file_results(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    suites: &[JsSuiteResult],
    exit_code: i32,
) -> (Vec<UnitResult>, bool) {
    let matchers: Vec<UnitMatcher> = units
        .iter()
        .map(|unit| UnitMatcher::new(project_dir, project_cwd, unit))
        .collect();

    let mut seen = vec![false; units.len()];
    let mut passed_flags = vec![false; units.len()];
    let mut seconds = vec![0.0_f64; units.len()];
    let mut unmatched_failure = false;

    for suite in suites {
        if let Some(idx) = match_suite_to_unit(&suite.name, &matchers) {
            if !seen[idx] {
                seen[idx] = true;
                passed_flags[idx] = suite.passed;
            } else if !suite.passed {
                passed_flags[idx] = false;
            }
            seconds[idx] += suite.seconds;
        } else if !suite.passed {
            unmatched_failure = true;
        }
    }

    // If the runner exited non-zero and either an unmatched suite failed or no
    // selected unit was marked failed, fail every selected unit so a real
    // failure (such as a global setup error) is never silently ignored.
    let any_unit_failed = passed_flags.iter().any(|&p| !p);
    let call_failed = unmatched_failure || (exit_code != 0 && !any_unit_failed);
    if call_failed {
        passed_flags.fill(false);
    }

    let results = units
        .iter()
        .enumerate()
        .map(|(idx, unit)| UnitResult {
            id: unit.id.clone(),
            passed: passed_flags[idx],
            seconds: seconds[idx],
        })
        .collect();
    (results, call_failed)
}

struct UnitMatcher {
    abs_norm: String,
    repo_rel: String,
    proj_rel: String,
    slash_proj_rel: String,
    slash_repo_rel: String,
}

impl UnitMatcher {
    fn new(project_dir: &str, project_cwd: &Path, unit: &TestUnit) -> Self {
        let proj_rel = normalize_rel_path(project_relative_path(project_dir, &unit.run.target));
        let repo_rel = if project_dir.is_empty() {
            proj_rel.clone()
        } else if unit.run.target.starts_with(&format!("{project_dir}/")) {
            normalize_rel_path(&unit.run.target)
        } else {
            // A file outside the project directory starts with `../`.
            resolve_dots(&format!("{project_dir}/{proj_rel}"))
        };
        let abs_norm = resolve_dots(&normalize_path(
            &project_cwd.join(&proj_rel).to_string_lossy(),
        ));
        let slash_proj_rel = format!("/{proj_rel}");
        let slash_repo_rel = format!("/{repo_rel}");
        Self {
            abs_norm,
            repo_rel,
            proj_rel,
            slash_proj_rel,
            slash_repo_rel,
        }
    }
}

fn match_suite_to_unit(suite_name: &str, matchers: &[UnitMatcher]) -> Option<usize> {
    let norm = normalize_path(suite_name);
    if norm.is_empty() {
        return None;
    }

    // 1. Exact match against absolute, repo-relative or project-relative path.
    if let Some(idx) = matchers.iter().position(|m| {
        path_eq(&norm, &m.abs_norm) || path_eq(&norm, &m.repo_rel) || path_eq(&norm, &m.proj_rel)
    }) {
        return Some(idx);
    }

    // 2. Suffix match (`/<repo_rel>` or `/<proj_rel>`), preferring the longest
    //    matching suffix so nested paths with identical basenames stay distinct.
    let mut best: Option<(usize, usize)> = None;
    for (idx, m) in matchers.iter().enumerate() {
        let mut matched_len = 0;
        if path_ends_with(&norm, &m.slash_repo_rel) {
            matched_len = matched_len.max(m.slash_repo_rel.len());
        }
        if path_ends_with(&norm, &m.slash_proj_rel) {
            matched_len = matched_len.max(m.slash_proj_rel.len());
        }
        if matched_len > 0 && best.is_none_or(|(_, best_len)| matched_len > best_len) {
            best = Some((idx, matched_len));
        }
    }
    best.map(|(idx, _)| idx)
}

pub(crate) fn path_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn path_ends_with(haystack: &str, suffix: &str) -> bool {
    if cfg!(windows) {
        haystack
            .to_ascii_lowercase()
            .ends_with(&suffix.to_ascii_lowercase())
    } else {
        haystack.ends_with(suffix)
    }
}

/// Detects the package manager exec prefix from lock files in `project_cwd`
/// (walking up to `root`): `pnpm exec`, `yarn`, `bunx`, else `npx`.
pub fn detect_package_manager_exec(root: &Path, project_cwd: &Path) -> &'static str {
    for dir in ancestor_dirs(root, project_cwd) {
        if dir.join("pnpm-lock.yaml").is_file() {
            return "pnpm exec";
        }
        if dir.join("yarn.lock").is_file() {
            return "yarn";
        }
        if dir.join("bun.lockb").is_file() || dir.join("bun.lock").is_file() {
            return "bunx";
        }
    }
    "npx"
}

/// True when `vitest` appears in `dependencies` or `devDependencies` of
/// `package.json` in `project_cwd` or an enclosing directory up to `root`.
pub fn has_vitest_dependency(root: &Path, project_cwd: &Path) -> bool {
    for dir in ancestor_dirs(root, project_cwd) {
        let pkg_path = dir.join("package.json");
        let Ok(text) = fs::read_to_string(&pkg_path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let in_deps = val
            .get("dependencies")
            .and_then(Value::as_object)
            .is_some_and(|map| map.contains_key("vitest"));
        let in_dev_deps = val
            .get("devDependencies")
            .and_then(Value::as_object)
            .is_some_and(|map| map.contains_key("vitest"));
        if in_deps || in_dev_deps {
            return true;
        }
    }
    false
}

/// Directories from `project_cwd` up to `root` (inclusive).
fn ancestor_dirs(root: &Path, project_cwd: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut cur = Some(project_cwd);
    while let Some(dir) = cur {
        dirs.push(dir.to_path_buf());
        if dir == root {
            break;
        }
        cur = dir.parent();
        if cur.is_some_and(|p| !p.starts_with(root)) {
            break;
        }
    }
    dirs
}

fn normalize_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_string()
}

fn normalize_rel_path(path: &str) -> String {
    normalize_path(path)
}

fn project_relative_path<'a>(project_dir: &str, path: &'a str) -> &'a str {
    if project_dir.is_empty() {
        path
    } else {
        path.strip_prefix(project_dir)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(path)
    }
}

fn project_cwd(root: &Path, project: &Project) -> PathBuf {
    join_dir(root, &project.dir)
}

fn join_dir(root: &Path, project_dir: &str) -> PathBuf {
    if project_dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(project_dir)
    }
}

fn json_report_path(root: &Path) -> PathBuf {
    let phase_dir = Repo::discover(root)
        .map(|repo| repo.phase_dir())
        .unwrap_or_else(|_| root.join(".phase"));
    phase_dir.join(REPORT_SUBDIR).join(REPORT_FILENAME)
}

fn fail_all_units(units: &[&TestUnit], wall_seconds: f64) -> Vec<UnitResult> {
    units
        .iter()
        .map(|unit| UnitResult {
            id: unit.id.clone(),
            passed: false,
            seconds: wall_seconds,
        })
        .collect()
}

fn emit_report_error(echo: Echo, report_path: &Path, reason: &str) {
    if echo == Echo::Silent {
        return;
    }
    let mut err = io::stderr().lock();
    let _ = writeln!(
        err,
        "JS/TS JSON report {} could not be read: {reason}",
        report_path.display()
    );
    let _ = err.flush();
}

fn emit_step(result: &UnitResult, echo: Echo) {
    let line = format_step_line(result);
    match echo {
        Echo::Silent => {}
        Echo::Split => {
            let mut out = io::stdout().lock();
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        }
        Echo::Stderr => {
            let mut err = io::stderr().lock();
            let _ = writeln!(err, "{line}");
            let _ = err.flush();
        }
    }
}

/// Quotes one command argument for the platform shell (`cmd /D /S /C` on
/// Windows, `/bin/sh -c` on Unix).
fn shell_quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b':' | b'=')
        });
    if safe {
        return arg.to_string();
    }
    if cfg!(windows) {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    /// Runs the reporter in Node with a Vitest that has only what it needs.
    const DRIVER: &str = r#"
import Reporter from "./node_modules/phase-vitest-reporter.mjs";
const root = process.platform === "win32" ? "C:/repo/" : "/repo/";
const node = (file, copy) => ({
  file, transformResult: copy && { __vitestTmp: copy }, importedModules: new Set(), importers: new Set(),
});
const test = node(root + "a.test.js", "t/ssr/1");
const source = node(root + "a.js", "t/ssr/2");
const made = node("\0made", null);
test.importedModules.add(source);
// Only the imported module knows of this import.
made.importers.add(source);
const graph = (nodes) => ({
  fileToModulesMap: new Map(nodes.map((one) => [one.file, new Set([one])])),
  getModulesByFile: (file) => new Set(nodes.filter((one) => one.file === file)),
});
const moduleGraph = graph([test, source, made]);
const vite = { environments: { ssr: { moduleGraph } }, config: { configFileDependencies: [root + "vitest.config.js"] } };
const project = (config, files) => ({
  config, vite, globTestFiles: async () => ({ testFiles: files, typecheckTestFiles: [root + "types.test.ts"] }),
});
const forks = project({ pool: "forks" }, [root + "a.test.js"]);
const threads = project({ pool: "threads" }, [root + "t.test.js"]);
const browser = project({ pool: "forks", browser: { enabled: true } }, [root + "b.test.js"]);
const shared = project({ pool: "forks", isolate: false }, [root + "i.test.js"]);
const projects = [forks, threads, browser, shared];
const reporter = new Reporter();
if (process.argv[2] === "broken") {
  reporter.onInit({});
} else {
  reporter.onInit({ vite, projects });
  const found = [];
  for (const one of projects) found.push(...(await one.globTestFiles()).testFiles);
  if (found.join() !== root + "a.test.js") throw new Error(found.join());
}
const ran = {
  moduleId: root + "a.test.js", project: forks, task: { pool: "forks" },
  viteEnvironment: { moduleGraph }, diagnostic: () => ({ workerId: 7 }),
};
reporter.onTestRunEnd([ran], [], "passed");
"#;

    #[test]
    fn the_reporter_writes_what_the_split_needs_and_never_fails_the_run() {
        let options = RunOptions::new();
        if !run_shell("node --version", &options).is_ok_and(|node| node.success()) {
            eprintln!("skipped: node is not installed");
            return;
        }
        let tmp = TempDir::new().unwrap();
        let mut command = UnitCommand {
            command: String::new(),
            cwd: tmp.path().to_path_buf(),
            report: None,
            env: Vec::new(),
        };
        for (path, text) in JsRunner::new(None).shared_files(&mut command, tmp.path()) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fs::write(tmp.path().join("driver.mjs"), DRIVER).unwrap();
        let run = |argument: &str| -> Value {
            let options = RunOptions::new().cwd(tmp.path());
            let done = run_shell(&format!("node driver.mjs {argument}"), &options).unwrap();
            assert!(done.success(), "{}{}", done.stdout, done.stderr);
            assert_eq!(format!("{}{}", done.stdout, done.stderr), "");
            let report = fs::read_to_string(tmp.path().join("vitest-files.json")).unwrap();
            serde_json::from_str(&report).unwrap()
        };

        let root = if cfg!(windows) { "C:/repo/" } else { "/repo/" };
        let path = |name: &str| format!("{root}{name}");
        let report = run("");
        let mut alone = report["alone"].as_array().unwrap().clone();
        alone.sort_by_key(ToString::to_string);
        let expected = json!([
            [path("b.test.js"), "browser mode"],
            [path("i.test.js"), "isolate is false"],
            [path("t.test.js"), "the pool is threads, not forks"],
            [path("types.test.ts"), "type tests"],
        ]);
        assert_eq!(json!(alone), expected);
        let test = json!([{ "file": path("a.test.js"), "worker": 7, "modules": [0] }]);
        assert_eq!(report["tests"], test);
        let modules = json!([
            [path("a.test.js"), "t/ssr/1", [1]],
            [path("a.js"), "t/ssr/2", [2]],
            [null, null, []],
        ]);
        assert_eq!(report["modules"], modules);
        assert_eq!(report["config"], json!([path("vitest.config.js")]));
        assert_eq!(report["end"], "passed");

        assert!(run("broken")["error"].is_string());
    }
}
