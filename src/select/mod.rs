//! Deterministic test selection for `phase test-changed` (M23).
//!
//! A test unit runs exactly when the content of one of its inputs differs
//! from the last time it passed. Content means git blob ids, never history,
//! so the answer is the same after a rebase, a revert or a fresh clone.
//!
//! This module holds the interface every stack implements:
//!
//! - [`FileUniverse`]: every file of the checkout with its blob id
//!   (built by [`files::FileUniverse::from_git`]).
//! - [`StackGraph`]: finds the projects of one stack and the test units of
//!   each project with their file dependencies ([`Deps`]).
//! - [`StackRunner`]: runs selected units of one project and reports a
//!   [`UnitResult`] per unit, or gives the command that runs one unit alone
//!   ([`UnitCommand`]) so `phase test-changed` can trace it (M25), or several
//!   units in one call ([`SharedCommand`], DEC-078). Where only the runner knows
//!   which process ran which unit, it splits the trace of the call itself
//!   ([`StackRunner::split_shared`], DEC-084).
//!
//! Test files that only the project's own runner knows (DEC-081): the graph
//! names the projects to ask ([`StackGraph::list_requests`]), the runner answers
//! ([`StackRunner::list_test_files`]) and `phase test-changed` keeps the answer
//! in the pass store ([`store::TestList`]). [`StackGraph::discover`] reads it
//! there ([`store::listed_files`]), so everything that looks for tests finds the
//! same units, and only `phase test-changed` starts a runner.
//!
//! [`engine`] turns units into inputs, digests and a [`engine::Selection`];
//! [`store`] keeps the record of every unit's last pass; [`mark`] tells
//! `phase run test` what was picked, and [`rule`] judges by it whether a cycle
//! gets its test stamp. [`covered`] tells it which task checks need not run any
//! more. [`estimate`] says how long the selected units will take, and [`watch`]
//! names one that runs far longer than usual.

pub mod covered;
pub mod engine;
pub mod estimate;
pub mod files;
pub mod mark;
pub mod rule;
pub mod store;
pub mod trace;
#[cfg(windows)]
pub mod trace_windows;
pub mod watch;

// Stack modules. Each stack task replaces only its own `// stack:` line with
// its `pub mod` lines; the blank lines between them keep the edits apart, so
// tasks landing in any order do not conflict.
pub mod rust;
pub mod rust_doc_call;
pub mod rust_run;

pub mod python;
pub mod python_run;

pub mod js;
pub mod js_run;
pub mod jsonc;

pub mod dart;
pub mod dart_run;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::runner::{Echo, RunOutcome};

pub use engine::{Choice, Reason, Selection, digest, select, unit_inputs};
pub use files::{FileUniverse, default_ignore, is_ignored};
pub use store::{PassRecord, PassStore, TestList};

/// A language stack whose tests `phase test-changed` can select.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stack {
    /// Cargo packages and workspaces.
    Rust,
    /// Python projects run with pytest.
    Python,
    /// JavaScript and TypeScript projects.
    Js,
    /// Dart and Flutter packages.
    Dart,
}

impl Stack {
    /// Every stack, in a fixed order.
    pub const ALL: [Stack; 4] = [Stack::Rust, Stack::Python, Stack::Js, Stack::Dart];

    /// The stack's short name, as used in unit ids and reports.
    pub fn name(self) -> &'static str {
        match self {
            Stack::Rust => "rust",
            Stack::Python => "python",
            Stack::Js => "js",
            Stack::Dart => "dart",
        }
    }

    /// File extensions (lower case, without the dot) of this stack's source
    /// files. The import graph of the stack resolves these exactly; every
    /// other file is of a kind the stack does not know.
    pub fn source_extensions(self) -> &'static [&'static str] {
        match self {
            Stack::Rust => &["rs"],
            Stack::Python => &["py", "pyi"],
            Stack::Js => &["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"],
            Stack::Dart => &["dart"],
        }
    }
}

impl fmt::Display for Stack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// True when `path` is a source file of any stack (judged by its extension,
/// case-insensitively).
pub fn is_source_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    let ext = ext.to_ascii_lowercase();
    Stack::ALL
        .iter()
        .any(|stack| stack.source_extensions().contains(&ext.as_str()))
}

/// The files a test unit depends on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deps {
    /// Exactly these repository-relative paths (`/` separated).
    Files(BTreeSet<String>),
    /// Every file of the unit's project: the stack could not resolve the
    /// unit's dependencies exactly, so any change in the project selects it.
    Global,
}

/// How a stack runner starts one unit. The meaning of the fields belongs to
/// the stack: a Rust unit uses `package`, `kind` (`test`, `bin`, `example`,
/// `bench`, `doc`, `lib`) and `target`; a file-based stack sets `kind = "file"`
/// and the test file in `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSpec {
    /// The kind of target, as the stack defines it.
    pub kind: String,
    /// The package or sub-project selector, empty when the stack has none.
    pub package: String,
    /// The target: a target name, a module path or a test file.
    pub target: String,
    /// Extra arguments the runner passes on, such as test-name filters.
    pub args: Vec<String>,
}

/// One independently runnable group of tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestUnit {
    /// Unique, stable id without whitespace, such as
    /// `rust:phase:test:git_tests`. Paths inside it go through
    /// [`id_path`], so a space is written `%20`.
    pub id: String,
    /// The unit's stack.
    pub stack: Stack,
    /// The unit's project directory, repository-relative with `/` and
    /// without a trailing slash; empty for the repository root.
    pub project_dir: String,
    /// How the stack's runner starts the unit.
    pub run: RunSpec,
    /// The files the unit depends on.
    pub deps: Deps,
}

/// One project of one stack: a Cargo workspace, a Python project, a
/// `package.json` or a `pubspec.yaml` with its tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// The project directory, repository-relative with `/` and without a
    /// trailing slash; empty for the repository root.
    pub dir: String,
    /// The project's stack.
    pub stack: Stack,
    /// The project's test units.
    pub units: Vec<TestUnit>,
    /// Files that every unit of the project depends on, such as
    /// `Cargo.toml`, `Cargo.lock` or `package.json`.
    pub global_files: BTreeSet<String>,
    /// One line naming the toolchain that runs the tests, such as the output
    /// of `rustc -V`. A different line selects every unit of the project.
    pub toolchain: String,
    /// The targets with `test = true` that get no unit because a required
    /// feature is off. Only Rust fills it.
    pub left_out_targets: Vec<LeftOutTarget>,
    /// Package name -> its features that `cargo test --workspace` turns on and
    /// that the package has not on by itself, sorted. Packages without one are
    /// left out. Only Rust fills it.
    pub workspace_features: BTreeMap<String, Vec<String>>,
    /// Why `workspace_features` are not known; `None` when they are known or
    /// when no member of the workspace depends on another one.
    pub workspace_features_unknown: Option<String>,
}

/// A test target that gets no unit because a required feature is off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOutTarget {
    /// The package of the target.
    pub package: String,
    /// The target's name.
    pub target: String,
    /// The required features that are off.
    pub features: Vec<String>,
}

/// A project whose own runner can say which files it runs as tests (DEC-081).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRequest {
    /// The project directory, as in [`Project::dir`].
    pub dir: String,
    /// Everything in the repository the answer depends on: path -> blob id for
    /// a file whose content counts (configs, lock files), and path -> an empty
    /// string for a file of which only the name counts. The runner is asked
    /// again when this or `toolchain` changes.
    pub inputs: BTreeMap<String, String>,
    /// File name patterns (as in `[test_select] ignore`) of documents that may
    /// hold tests, such as `*.md`. The content of a matching file in the project
    /// counts too, also when the file is ignored and so not in `inputs`.
    pub document_patterns: Vec<String>,
    /// The toolchain and the configured runner.
    pub toolchain: String,
}

/// The answer to [`StackRunner::list_test_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestFiles {
    /// Every test file the runner sees, repository-relative with `/`; a file
    /// outside the repository keeps its absolute path.
    Listed(BTreeSet<String>),
    /// The runner cannot list its test files, for this reason.
    Failed(String),
    /// phase does not ask the runners of this stack.
    NotSupported,
}

/// Finds the projects and test units of one stack.
pub trait StackGraph {
    /// Every project of this stack in `universe`, with its units and their
    /// dependencies. `root` is the work tree root that `universe` is relative to.
    fn discover(&self, universe: &FileUniverse, root: &Path) -> Result<Vec<Project>, PhaseError>;

    /// Every project of this stack in `universe` with only the test units that
    /// count for the test-selection rule ([`rule::found_stacks`]). Defaults to
    /// [`StackGraph::discover`]; Rust omits libraries and bin targets
    /// without a visible test, so a crate without tests does not become a stack
    /// with tests.
    fn discover_for_rule(
        &self,
        universe: &FileUniverse,
        root: &Path,
    ) -> Result<Vec<Project>, PhaseError> {
        self.discover(universe, root)
    }

    /// The projects whose runner is asked for its test files, sorted by
    /// directory, also those in which [`StackGraph::discover`] finds no test
    /// yet. `universe` holds no ignored file, so a new document does not count
    /// as a new file name (see [`ListRequest::document_patterns`]). Starts no runner. The default asks none.
    fn list_requests(
        &self,
        _universe: &FileUniverse,
        _root: &Path,
    ) -> Result<Vec<ListRequest>, PhaseError> {
        Ok(Vec::new())
    }

    /// The shortest import path from `unit` to `target` (repository-relative
    /// paths with `/`), or `None` when this stack does not compute import paths
    /// or `target` is not reached through `unit`'s import graph.
    fn import_path(
        &self,
        _universe: &FileUniverse,
        _root: &Path,
        _unit: &TestUnit,
        _target: &str,
    ) -> Option<Vec<String>> {
        None
    }
}

/// How to run one unit alone, in its own process tree (M25, T-204).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitCommand {
    /// The shell command line (run through `cmd /D /S /C` or `sh -c`).
    pub command: String,
    /// The folder the command runs in.
    pub cwd: PathBuf,
    /// The report file the command writes, read by
    /// [`StackRunner::unit_result`]; `None` when the stack reads none.
    pub report: Option<PathBuf>,
    /// Environment variables the command gets on top of the inherited ones.
    pub env: Vec<(OsString, OsString)>,
}

/// How to run several units of one project in one call (DEC-078).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedCommand<'a> {
    /// The units the command runs, at least two.
    pub units: Vec<&'a TestUnit>,
    /// The command.
    pub command: UnitCommand,
}

/// A shared call as its runner splits it (DEC-084). Each unit of the call is in
/// one of `passed`, `failed` and `alone`. Paths are absolute OS paths, with
/// either separator.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SharedSplit {
    /// Unit id -> the pass of the unit and what it observed.
    pub passed: BTreeMap<String, PassedUnit>,
    /// Unit id -> what the own processes of a unit that failed observed; empty
    /// when that is not known.
    pub failed: BTreeMap<String, trace::TraceLog>,
    /// Unit id -> why the unit has to run alone: the call does not say what it
    /// observed, or did not run it.
    pub alone: BTreeMap<String, String>,
    /// What the processes observed that belong to no unit. It belongs to every
    /// unit, except the files in `divided`.
    pub shared: trace::TraceLog,
    /// Files that belong only to the units that used them: the sources that the
    /// runner loaded for a test, and the test files.
    pub divided: BTreeSet<String>,
}

impl SharedSplit {
    /// Says that each of `units` has to run alone because of `reason`.
    pub fn run_alone(&mut self, units: &[&TestUnit], reason: &str) {
        let units = units.iter();
        self.alone
            .extend(units.map(|unit| (unit.id.clone(), reason.to_string())));
    }
}

/// A unit that passed in a shared call ([`SharedSplit`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PassedUnit {
    /// The unit's result.
    pub result: UnitResult,
    /// What the unit's own processes observed.
    pub own: trace::TraceLog,
    /// The files that the runner loaded for the unit, also when the trace does
    /// not show that they were read.
    pub used: BTreeSet<String>,
}

/// Runs selected units of one stack.
pub trait StackRunner {
    /// Runs `units` (all from `project`) and reports one result per unit.
    /// Used when the units are not traced (`tracer = "off"` or no working
    /// tracer) and for a stack without [`StackRunner::unit_command`].
    fn run(
        &self,
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        echo: Echo,
    ) -> Result<Vec<UnitResult>, PhaseError>;

    /// Asks the runner of the project in `project_dir` (from
    /// [`StackGraph::list_requests`]) which files it runs as tests. It runs no
    /// test.
    fn list_test_files(&self, _root: &Path, _project_dir: &str) -> Result<TestFiles, PhaseError> {
        Ok(TestFiles::NotSupported)
    }

    /// The command that runs `unit` (of `project`) alone, so its whole
    /// process tree belongs to that one unit and can be traced. `report_dir`
    /// is an empty folder of this unit run for the command's report file.
    ///
    /// `Ok(None)` (the default) means the stack cannot run one unit alone
    /// yet: its units run through [`StackRunner::run`] untraced and always
    /// run (DEC-044).
    fn unit_command(
        &self,
        _root: &Path,
        _project: &Project,
        _unit: &TestUnit,
        _report_dir: &Path,
    ) -> Result<Option<UnitCommand>, PhaseError> {
        Ok(None)
    }

    /// The result of `unit` after `command` (from
    /// [`StackRunner::unit_command`]) ran with `outcome`. The default passes
    /// the unit exactly when the command exited with 0. A report that cannot
    /// be read fails the unit; the reason is printed as `echo` says.
    fn unit_result(
        &self,
        unit: &TestUnit,
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> UnitResult {
        let _ = (command, echo);
        UnitResult {
            id: unit.id.clone(),
            passed: outcome.success(),
            seconds: outcome.duration_ms as f64 / 1000.0,
        }
    }

    /// The commands that run several of `units` (all of `project`) in one
    /// traced call each (DEC-078). A unit that is in none of them runs alone
    /// ([`StackRunner::unit_command`]); the default has no such command.
    fn shared_commands<'a>(
        &self,
        _root: &Path,
        _project: &Project,
        _units: &[&'a TestUnit],
    ) -> Result<Vec<SharedCommand<'a>>, PhaseError> {
        Ok(Vec::new())
    }

    /// The result of each of `units` after their shared `command` (from
    /// [`StackRunner::shared_commands`]) ran with `outcome`. `None` when the
    /// call failed as a whole (it died, or a failure belongs to no unit), so
    /// it says nothing about a single unit.
    fn shared_results(
        &self,
        units: &[&TestUnit],
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> Option<Vec<UnitResult>> {
        let _ = (units, command, outcome, echo);
        None
    }

    /// Makes the shared `command` write its reports into `dir`, the folder of
    /// this one call, and returns the files it needs there, each with its text.
    /// They are written right before the call starts, because `dir` is emptied
    /// first. The default changes nothing.
    fn shared_files(
        &self,
        _command: &mut UnitCommand,
        _dir: &Path,
    ) -> Vec<(PathBuf, &'static str)> {
        Vec::new()
    }

    /// Splits the shared `command` for `units`, which ran with `outcome`, by
    /// unit, for a runner whose tests run in numbered worker processes: `trace`
    /// is split by worker number ([`trace::Tracer::run_split_by_worker`]). A unit
    /// runs alone when anything about it is not clear, so the default says that
    /// of each.
    fn split_shared(
        &self,
        units: &[&TestUnit],
        _command: &UnitCommand,
        _outcome: &RunOutcome,
        _trace: trace::SplitTrace,
        _echo: Echo,
    ) -> SharedSplit {
        let mut split = SharedSplit::default();
        split.run_alone(units, "this runner does not name its worker processes");
        split
    }
}

/// The outcome of one unit run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitResult {
    /// The unit's id.
    pub id: String,
    /// True when every test of the unit passed.
    pub passed: bool,
    /// How long the unit took, in seconds.
    pub seconds: f64,
}

/// Writes a path for use inside a unit id: `%` becomes `%25` and every
/// whitespace character becomes its `%XX` code (a space is `%20`), so the
/// id stays one word and can be decoded again.
pub fn id_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        if ch == '%' {
            out.push_str("%25");
        } else if ch.is_whitespace() {
            let mut buf = [0u8; 4];
            for byte in ch.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Normalizes a project directory: `/` separators, no `./` prefix and no
/// trailing slash; `.` and the empty string both mean the repository root.
pub fn normalize_dir(dir: &str) -> String {
    let dir = dir.replace('\\', "/");
    let mut dir = dir.as_str();
    while let Some(rest) = dir.strip_prefix("./") {
        dir = rest;
    }
    let dir = dir.trim_end_matches('/');
    if dir == "." {
        String::new()
    } else {
        dir.to_string()
    }
}

/// True when the repository-relative `path` lies inside the project
/// directory `dir` (normalized as by [`normalize_dir`]; empty is the root).
pub fn in_dir(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// True when the owner's `[test_select] ignore` entries leave `project` out, so
/// none of its units is a test of the repository (DEC-053). A project in the
/// repository root is never left out.
pub fn is_left_out(project: &Project, ignore: &[String]) -> bool {
    !project.dir.is_empty() && is_ignored(&project.dir, ignore)
}

/// One registered stack: how to find its test units and how to run them.
pub struct StackEntry {
    /// The stack.
    pub stack: Stack,
    /// Finds the stack's projects and test units.
    pub graph: Box<dyn StackGraph>,
    /// Runs selected units of the stack.
    pub runner: Box<dyn StackRunner>,
}

impl StackEntry {
    /// An entry for `stack` from its graph and runner.
    pub fn new<G, R>(stack: Stack, graph: G, runner: R) -> Self
    where
        G: StackGraph + 'static,
        R: StackRunner + 'static,
    {
        Self {
            stack,
            graph: Box::new(graph),
            runner: Box::new(runner),
        }
    }
}

/// Every stack `phase test-changed` supports, in a fixed order. Each stack
/// task adds its own `entries.push(...)` below its marker comment; the blank
/// lines keep the edits apart, so tasks landing in any order do not conflict.
#[allow(clippy::vec_init_then_push)]
pub fn registry(config: &CompiledConfig) -> Vec<StackEntry> {
    let mut entries: Vec<StackEntry> = Vec::new();
    entries.push(StackEntry::new(
        Stack::Rust,
        rust::RustGraph::new(config.rust_args().to_vec()),
        rust_run::RustRunner::new(config.rust_args().to_vec()),
    ));

    entries.push(StackEntry::new(
        Stack::Python,
        python::PythonGraph::new(
            config.python_roots().to_vec(),
            config.raw.test_select.python_runner.clone(),
        ),
        python_run::PythonRunner::new(config.raw.test_select.python_runner.clone()),
    ));

    entries.push(StackEntry::new(
        Stack::Js,
        js::JsGraph::new().with_runner(config.raw.test_select.js_runner.clone()),
        js_run::JsRunner::new(config.raw.test_select.js_runner.clone())
            .with_shared_calls(config.vitest_batch()),
    ));

    entries.push(StackEntry::new(
        Stack::Dart,
        dart::DartGraph::new(config.dart_integration_tests()),
        dart_run::DartRunner::new(config.dart_batch()),
    ));

    entries
}
