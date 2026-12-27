//! The task checks that a run of `phase test-changed` covered (T-386, DEC-087).
//!
//! `phase run test` names two files (DEC-071): the list of the pending task
//! checks ([`TASK_CHECKS_PATH_VAR`]) and the one that takes the IDs of the tasks
//! whose check need not run any more ([`COVERED_CHECKS_PATH_VAR`]).
//! [`CheckFiles::report`] adds the ID of every check that [`Proof::covers`].
//!
//! A wrong yes skips a check, a wrong no only runs some tests twice. So a check
//! is covered only when phase understands all of it: plain calls of `cargo test`,
//! `vitest run`, `jest`, `pytest` or `flutter test` on whole targets or files,
//! joined by `&&` or `;`, after at most one `cd` at the start. Each call must
//! name units of the run, and every one of these units must have passed
//! ([`passed_units`]).

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Deserialize;

use crate::error::PhaseError;
use crate::guard::shell::program_name;
use crate::select::dart::parse_pubspec;
use crate::select::engine::unit_test_file;
use crate::select::js::NODE_KIND;
use crate::select::js_run::JsRunner;
use crate::select::python_run::PythonRunner;
use crate::select::rust::cargo_options;
use crate::select::{Project, Reason, RunSpec, Selection, Stack, TestUnit, UnitResult};
use crate::select::{in_dir, normalize_dir};

/// Variable with the path of the file that lists the pending task checks, one
/// JSON object with `task` and `verify` per line. `phase run test` sets it.
pub const TASK_CHECKS_PATH_VAR: &str = "PHASE_TASK_CHECKS_PATH";

/// Variable with the path of the file that takes the IDs of the covered tasks,
/// one per line. `phase run test` sets it.
pub const COVERED_CHECKS_PATH_VAR: &str = "PHASE_COVERED_CHECKS_PATH";

/// What may stand before a test program and only starts it.
const LAUNCHERS: [&[&str]; 14] = [
    &["npx"],
    &["pnpx"],
    &["bunx"],
    &["yarn"],
    &["pnpm", "exec"],
    &["uv", "run"],
    &["poetry", "run"],
    &["pdm", "run"],
    &["pipenv", "run"],
    &["hatch", "run"],
    &["rye", "run"],
    &["python", "-m"],
    &["python3", "-m"],
    &["py", "-m"],
];

/// A test in a Python file. pytest fails when it finds none, but phase counts
/// such a file as passed.
const PYTHON_TEST: &str = r"(?m)^[ \t]*(async[ \t]+)?def[ \t]+test";

/// What can make pytest skip a whole file, which it counts as no test found.
const PYTHON_FILE_SKIPS: [&str; 2] = ["importorskip", "allow_module_level"];

/// A test in a Dart file. `flutter test` fails when it finds none, but not in a
/// call with other files.
const DART_TEST: &str = r"\btest(Widgets)?\s*\(";

// ------------------------------------------------- the files of phase run test

/// The two files that `phase run test` named for its commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFiles {
    list: PathBuf,
    report: PathBuf,
}

/// One line of the list.
#[derive(Deserialize)]
struct Check {
    task: String,
    verify: String,
}

impl CheckFiles {
    /// The files named in the environment, see [`CheckFiles::new`].
    pub fn from_env(phase_dir: &Path) -> Option<Self> {
        let path = |name| std::env::var_os(name).filter(|path| !path.is_empty());
        let (list, report) = (path(TASK_CHECKS_PATH_VAR)?, path(COVERED_CHECKS_PATH_VAR)?);
        Self::new(list.into(), report.into(), phase_dir)
    }

    /// `None` when `list` does not lie in `phase_dir`, the phase folder of this
    /// repository. A script or a test may call phase in another repository, whose
    /// units say nothing about these checks.
    pub fn new(list: PathBuf, report: PathBuf, phase_dir: &Path) -> Option<Self> {
        let phase_dir = fs::canonicalize(phase_dir).ok()?;
        fs::canonicalize(&list)
            .is_ok_and(|list| list.starts_with(phase_dir))
            .then_some(Self { list, report })
    }

    /// Adds the ID of every listed check that `proof` covers to the report and
    /// returns these IDs.
    pub fn report(&self, proof: &Proof<'_>) -> Result<Vec<String>, PhaseError> {
        let covered: Vec<String> = fs::read_to_string(&self.list)?
            .lines()
            .filter_map(|line| serde_json::from_str::<Check>(line).ok())
            .filter(|check| proof.covers(&check.verify))
            .map(|check| check.task)
            .collect();
        if !covered.is_empty() {
            // One write, so the lines of two calls at the same time do not mix.
            // The first line break ends a line that a script left open.
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.report)?
                .write_all(format!("\n{}\n", covered.join("\n")).as_bytes())?;
        }
        Ok(covered)
    }
}

// ----------------------------------------------------------- what a run proved

/// The ids of the units that count as passed after a run of `selection` that
/// gave `results`: those that passed, and those that were skipped because nothing
/// changed since their last pass (DEC-087). A unit that was skipped without ever
/// having passed is not one of them.
pub fn passed_units<'a>(selection: &'a Selection, results: &'a [UnitResult]) -> BTreeSet<&'a str> {
    let ran = results
        .iter()
        .filter(|result| result.passed)
        .map(|result| result.id.as_str());
    let skipped = selection
        .skipped
        .iter()
        .filter(|choice| matches!(choice.reason, Reason::Unchanged { .. }))
        .map(|choice| choice.id.as_str());
    ran.chain(skipped).collect()
}

/// What one run of `phase test-changed` knows about the tests.
#[derive(Debug, Clone)]
pub struct Proof<'a> {
    /// The root of the work tree, where every check starts.
    pub root: &'a Path,
    /// The projects of the run with their units.
    pub projects: &'a [Project],
    /// See [`passed_units`].
    pub passed: BTreeSet<&'a str>,
    /// The test files that a project's own runner runs, but that have no unit.
    pub without_unit: BTreeSet<&'a str>,
    /// The `[test_select] rust_args`.
    pub rust_args: &'a [String],
    /// The `[test_select] python_runner`.
    pub python_runner: Option<&'a str>,
    /// The `[test_select] js_runner`.
    pub js_runner: Option<&'a str>,
}

impl Proof<'_> {
    /// True when every unit that the check `command` names has passed.
    pub fn covers(&self, command: &str) -> bool {
        self.units_of(command).is_some_and(|units| {
            units
                .iter()
                .all(|unit| self.passed.contains(unit.id.as_str()))
        })
    }

    /// The units that the check `command` runs, at least one for each of its
    /// calls. `None` when a part of it is not understood or has no unit.
    pub fn units_of(&self, command: &str) -> Option<Vec<&TestUnit>> {
        let parts = split_command(command)?;
        let (folder, calls) = match parts.split_first() {
            Some((first, rest)) if first.first() == Some(&"cd") => match first.as_slice() {
                [_, folder] if !folder.starts_with('/') => (normalize_dir(folder), rest),
                _ => return None,
            },
            _ => (String::new(), parts.as_slice()),
        };
        let mut units = Vec::new();
        for call in calls {
            let named = self.units_of_call(call, &folder)?;
            if named.is_empty() {
                return None;
            }
            units.extend(named);
        }
        (!units.is_empty()).then_some(units)
    }

    fn units_of_call(&self, words: &[&str], folder: &str) -> Option<Vec<&TestUnit>> {
        if let ["cargo", "test", args @ ..] = words {
            return self.rust_units(args, folder);
        }
        match without_launcher(words) {
            ["vitest", "run", files @ ..] => self.js_units("vitest", files, folder),
            ["jest", files @ ..] => self.js_units("jest", files, folder),
            ["pytest", files @ ..] => self.python_units(files, folder),
            ["flutter", "test", files @ ..] => self.flutter_units(files, folder),
            _ => None,
        }
    }

    /// The units of `cargo test <args>` in `folder`.
    fn rust_units(&self, args: &[&str], folder: &str) -> Option<Vec<&TestUnit>> {
        let call = CargoCall::read(args)?;
        if !has_same_options(&call.options, self.rust_args) {
            return None;
        }
        let project = self
            .projects
            .iter()
            .filter(|project| project.stack == Stack::Rust && in_dir(folder, &project.dir))
            .max_by_key(|project| project.dir.len())?;
        let manifest = path_in(folder, "Cargo.toml");
        // A crate in the folder of a workspace need not belong to it.
        if project.dir != folder && !project.global_files.contains(&manifest) {
            return None;
        }
        let known: BTreeSet<&str> = project
            .units
            .iter()
            .map(|unit| unit.run.package.as_str())
            .collect();
        let packages = if call.workspace {
            known
        } else if call.packages.is_empty() {
            default_packages(&self.root.join(manifest), known)?
        } else {
            call.packages
        };
        // Built together, packages can turn on the features of each other, and
        // then cargo also runs the targets that phase left out.
        let has_left_out = project
            .left_out_targets
            .iter()
            .any(|target| packages.contains(target.package.as_str()));
        if packages.len() > 1 && has_left_out {
            return None;
        }
        let mut units = Vec::new();
        for package in packages {
            for target in &call.targets {
                // Every package needs a unit for each named target: cargo also
                // runs one with `test = false` when it is named, phase never does.
                let count = units.len();
                units.extend(
                    project
                        .units
                        .iter()
                        .filter(|unit| unit.run.package == package && target.holds(&unit.run)),
                );
                if units.len() == count {
                    return None;
                }
            }
        }
        Some(units)
    }

    /// The units of `vitest run <files>` or `jest <files>` in `folder`.
    fn js_units(&self, program: &str, files: &[&str], folder: &str) -> Option<Vec<&TestUnit>> {
        let runner = JsRunner::new(self.js_runner.map(str::to_string));
        let runner = runner.resolve_runner(self.root, &self.root.join(folder));
        if !is_plain_runner(&runner.command, program) {
            return None;
        }
        let mut units = self.file_units(Stack::Js, files, folder)?;
        // Both programs take a file as a filter, so it can name others too.
        for file in files {
            if self
                .without_unit
                .iter()
                .any(|other| filter_takes(file, other))
            {
                return None;
            }
            units.extend(
                self.projects
                    .iter()
                    .filter(|project| project.stack == Stack::Js)
                    .flat_map(|project| &project.units)
                    .filter(|unit| {
                        unit_test_file(unit).is_some_and(|path| filter_takes(file, &path))
                    }),
            );
        }
        // A file for Node's own runner did not run with this program.
        units
            .iter()
            .all(|unit| unit.run.kind != NODE_KIND)
            .then_some(units)
    }

    /// The units of `pytest <files>` in `folder`.
    fn python_units(&self, files: &[&str], folder: &str) -> Option<Vec<&TestUnit>> {
        let runner = PythonRunner::new(self.python_runner.map(str::to_string));
        let command = runner.resolve_command(&self.root.join(folder));
        if !is_plain_runner(&command, "pytest") {
            return None;
        }
        let units = self.file_units(Stack::Python, files, folder)?;
        let may_be_skipped = |text: &str| PYTHON_FILE_SKIPS.iter().any(|skip| text.contains(skip));
        self.each_file(&units, |text| {
            finds(PYTHON_TEST, text) && !may_be_skipped(text)
        })
        .then_some(units)
    }

    /// The units of `flutter test <files>` in `folder`. phase runs the files of a
    /// package without Flutter with `dart test`.
    fn flutter_units(&self, files: &[&str], folder: &str) -> Option<Vec<&TestUnit>> {
        let pubspec = self.root.join(folder).join("pubspec.yaml");
        if !parse_pubspec(&fs::read_to_string(pubspec).ok()?, folder).is_flutter {
            return None;
        }
        let units = self.file_units(Stack::Dart, files, folder)?;
        self.each_file(&units, |text| finds(DART_TEST, text))
            .then_some(units)
    }

    /// The unit of each of `files`, all test files of the project in `folder`.
    /// `None` when there is no file, or one is an option, a folder or unknown.
    fn file_units(&self, stack: Stack, files: &[&str], folder: &str) -> Option<Vec<&TestUnit>> {
        let project = self
            .projects
            .iter()
            .find(|project| project.stack == stack && project.dir == folder)?;
        if files.is_empty() {
            return None;
        }
        files
            .iter()
            .map(|file| {
                let path = path_in(folder, without_dot(file));
                project
                    .units
                    .iter()
                    .find(|unit| unit_test_file(unit).as_ref() == Some(&path))
            })
            .collect()
    }

    /// True when `is_good` accepts the text of the test file of each of `units`.
    fn each_file(&self, units: &[&TestUnit], is_good: impl Fn(&str) -> bool) -> bool {
        units.iter().all(|unit| {
            unit_test_file(unit)
                .and_then(|path| fs::read_to_string(self.root.join(path)).ok())
                .is_some_and(|text| is_good(&text))
        })
    }
}

/// `path` in the repository-relative `folder`; empty is the root.
fn path_in(folder: &str, path: &str) -> String {
    if folder.is_empty() {
        path.to_string()
    } else {
        format!("{folder}/{path}")
    }
}

fn without_dot(file: &str) -> &str {
    file.strip_prefix("./").unwrap_or(file)
}

/// True when the test file `path` may be one that `filter` names: Vitest looks
/// for the text anywhere in the path, Jest for the pattern, in which `.` is any
/// character, and both ignore the case.
fn filter_takes(filter: &str, path: &str) -> bool {
    let filter: Vec<char> = without_dot(filter).to_lowercase().chars().collect();
    let path: Vec<char> = path.to_lowercase().chars().collect();
    path.windows(filter.len().max(1)).any(|part| {
        part.iter()
            .zip(&filter)
            .all(|(c, wanted)| *wanted == '.' || c == wanted)
    })
}

fn finds(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).is_ok_and(|regex| regex.is_match(text))
}

/// `words` without the launchers in front of the program.
fn without_launcher<'w, 't>(mut words: &'w [&'t str]) -> &'w [&'t str] {
    while let Some(rest) = LAUNCHERS
        .iter()
        .find_map(|launcher| words.strip_prefix(*launcher))
    {
        words = rest;
    }
    words
}

/// True when `command`, with which phase runs the test files of a project, only
/// starts `program`. Options or a script around it may run other tests than the
/// same files do in a check.
fn is_plain_runner(command: &str, program: &str) -> bool {
    let mut words: Vec<&str> = command.split_whitespace().collect();
    // The Python of a virtual environment is named by its path.
    if words.get(1) == Some(&"-m")
        && let Some(python) = words.first_mut()
    {
        *python = program_name(python);
    }
    without_launcher(&words) == [program]
}

// --------------------------------------------------------------- cargo test

/// The arguments of one `cargo test`.
struct CargoCall<'a> {
    workspace: bool,
    /// The packages named with `-p`.
    packages: BTreeSet<&'a str>,
    /// The targets to run, [`Target::Every`] when none is named.
    targets: Vec<Target<'a>>,
    /// Everything else.
    options: Vec<String>,
}

enum Target<'a> {
    /// Everything `cargo test` runs in a package, with its doc tests.
    Every,
    /// The unit tests of the library.
    Lib,
    /// The test or bin target (`kind`) of this name.
    Named { kind: &'static str, name: &'a str },
}

impl Target<'_> {
    fn holds(&self, run: &RunSpec) -> bool {
        match self {
            Target::Every => true,
            Target::Lib => run.kind == "lib",
            Target::Named { kind, name } => run.kind == *kind && run.target == *name,
        }
    }
}

impl<'a> CargoCall<'a> {
    /// `None` when an option lacks its value, or both the workspace and a
    /// package are named.
    fn read(args: &[&'a str]) -> Option<Self> {
        let mut call = Self {
            workspace: false,
            packages: BTreeSet::new(),
            targets: Vec::new(),
            options: Vec::new(),
        };
        let mut args = args.iter().copied();
        while let Some(arg) = args.next() {
            let (option, attached) = match arg.split_once('=') {
                Some((option, value)) => (option, Some(value)),
                None => (arg, None),
            };
            let mut value = || {
                attached
                    .or_else(|| args.next())
                    .filter(|value| !value.is_empty() && !value.starts_with('-'))
            };
            match option {
                "--package" | "-p" => {
                    call.packages.insert(value()?);
                }
                "--test" => call.targets.push(Target::Named {
                    kind: "test",
                    name: value()?,
                }),
                "--bin" => call.targets.push(Target::Named {
                    kind: "bin",
                    name: value()?,
                }),
                "--lib" if attached.is_none() => call.targets.push(Target::Lib),
                "--workspace" if attached.is_none() => call.workspace = true,
                _ => call.options.push(arg.to_string()),
            }
        }
        if call.workspace && !call.packages.is_empty() {
            return None;
        }
        if call.targets.is_empty() {
            call.targets.push(Target::Every);
        }
        Some(call)
    }
}

/// True when the options `given` in a check are the `rust_args` with which the
/// units ran, in any order. A test name filter and everything after `--` is no
/// option, so it is refused here.
fn has_same_options(given: &[String], rust_args: &[String]) -> bool {
    let (Ok(given), Ok(configured)) = (cargo_options(given), cargo_options(rust_args)) else {
        return false;
    };
    let given: BTreeSet<_> = given
        .iter()
        .map(|option| (option.name, option.value))
        .collect();
    let configured: BTreeSet<_> = configured
        .iter()
        .map(|option| (option.name, option.value))
        .collect();
    given == configured
}

#[derive(Deserialize)]
struct Manifest {
    package: Option<ManifestPackage>,
    workspace: Option<ManifestWorkspace>,
}

#[derive(Deserialize)]
struct ManifestPackage {
    name: String,
}

#[derive(Deserialize)]
struct ManifestWorkspace {
    #[serde(rename = "default-members")]
    default_members: Option<Vec<String>>,
}

/// The packages that `cargo test` takes when it is started beside `manifest` and
/// no package is named: the one of the manifest, or all `known` ones when it is
/// only a workspace. `None` when `default-members` decides, or without a unit.
fn default_packages<'a>(manifest: &Path, known: BTreeSet<&'a str>) -> Option<BTreeSet<&'a str>> {
    let manifest: Manifest = toml::from_str(&fs::read_to_string(manifest).ok()?).ok()?;
    let has_default_members = manifest
        .workspace
        .as_ref()
        .is_some_and(|workspace| workspace.default_members.is_some());
    if has_default_members {
        return None;
    }
    match manifest.package {
        Some(package) => known
            .get(package.name.as_str())
            .map(|name| BTreeSet::from([*name])),
        None => manifest.workspace.is_some().then_some(known),
    }
}

// ------------------------------------------------------- the text of a check

/// The calls in `command`, which `&&` or `;` separate, each as its words. `None`
/// when a character stands in it that a shell may give a meaning: todo runs a
/// check with PowerShell on Windows and with `sh` elsewhere, and what is left
/// means the same in both.
fn split_command(command: &str) -> Option<Vec<Vec<&str>>> {
    let mut calls = vec![Vec::new()];
    let mut rest = command.trim();
    while !rest.is_empty() {
        if let Some(next) = rest.strip_prefix("&&").or_else(|| rest.strip_prefix(';')) {
            calls.push(Vec::new());
            rest = next.trim_start();
            continue;
        }
        let call = calls.last_mut()?;
        // PowerShell prints a quoted word at the start instead of running it.
        let quote = rest
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'') && !call.is_empty());
        let (word, next) = match quote {
            Some(quote) => rest.get(1..)?.split_once(quote)?,
            None => rest.split_at(rest.find(|c: char| !is_plain(c)).unwrap_or(rest.len())),
        };
        let is_known = |c: char| is_plain(c) || (quote.is_some() && c == ' ');
        let is_whole =
            next.is_empty() || next.starts_with([' ', '\t', ';']) || next.starts_with("&&");
        if word.is_empty() || !word.chars().all(is_known) || !is_whole {
            return None;
        }
        call.push(word);
        rest = next.trim_start_matches([' ', '\t']);
    }
    calls.iter().all(|call| !call.is_empty()).then_some(calls)
}

/// True for a character that means only itself in a word of any shell.
fn is_plain(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '=' | ',')
}
