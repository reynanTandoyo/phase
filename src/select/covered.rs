//! The task checks that a run of `phase test-changed` covered (T-386, DEC-087).
//!
//! `phase run test` names two files (DEC-071): the list of the pending task
//! checks ([`TASK_CHECKS_PATH_VAR`]) and the one that takes the IDs of the tasks
//! whose check need not run any more ([`COVERED_CHECKS_PATH_VAR`]).
//! [`CheckFiles::report`] adds the ID of every check that [`Proof::check`]
//! accepts, and says why it did not accept each other one (T-463).
//!
//! A wrong yes skips a check, a wrong no only runs some tests twice. So a check
//! is covered only when phase understands all of it: plain calls of `cargo test`,
//! `vitest run`, `jest`, `pytest` or `flutter test` on whole targets or files,
//! joined by `&&` or `;`, after at most one `cd` at the start. Each call must
//! name units of the run, and every one of these units must have passed
//! ([`passed_units`]). How the project runs its tests is the matter of its
//! accepted `phase.toml`: a check need not repeat those settings (T-408).

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Deserialize;

use crate::error::PhaseError;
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

/// The options of pytest that change neither which tests run nor how.
const PYTEST_FLAGS: [&str; 6] = ["-q", "--quiet", "-v", "--verbose", "-x", "--exitfirst"];

/// A test in a Python file. pytest fails when it finds none, but phase counts
/// such a file as passed.
const PYTHON_TEST: &str = r"(?m)^[ \t]*(async[ \t]+)?def[ \t]+test";

/// What can make pytest skip a whole file, which it counts as no test found.
const PYTHON_FILE_SKIPS: [&str; 2] = ["importorskip", "allow_module_level"];

/// A test in a Dart file. `flutter test` fails when it finds none, but not in a
/// call with other files.
const DART_TEST: &str = r"\btest(Widgets)?\s*\(";

/// The most characters of the reason why a check is not covered.
const REASON_CHARS: usize = 160;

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

    /// Adds the ID of every listed check that `proof` covers to the report.
    /// Returns these IDs, and each other task with the reason of
    /// [`Proof::check`].
    #[allow(clippy::type_complexity)]
    pub fn report(
        &self,
        proof: &Proof<'_>,
    ) -> Result<(Vec<String>, Vec<(String, String)>), PhaseError> {
        let mut covered = Vec::new();
        let mut others = Vec::new();
        let list = fs::read_to_string(&self.list)?;
        for line in list.lines() {
            let Ok(check) = serde_json::from_str::<Check>(line) else {
                continue;
            };
            match proof.check(&check.verify) {
                Ok(()) => covered.push(check.task),
                Err(reason) => others.push((check.task, reason)),
            }
        }
        if !covered.is_empty() {
            // One write, so the lines of two calls at the same time do not mix.
            // The first line break ends a line that a script left open.
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.report)?
                .write_all(format!("\n{}\n", covered.join("\n")).as_bytes())?;
        }
        Ok((covered, others))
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
    /// The ids of the units that ran in this run and did not pass.
    pub failed: BTreeSet<&'a str>,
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
        self.check(command).is_ok()
    }

    /// Ok when every unit that the check `command` names has passed, else the
    /// first reason found why it is not covered, as one short line.
    pub fn check(&self, command: &str) -> Result<(), String> {
        let units = self.units_of(command)?;
        let Some(open) = units
            .iter()
            .find(|unit| !self.passed.contains(unit.id.as_str()))
        else {
            return Ok(());
        };
        let id = open.id.as_str();
        Err(one_line(&if self.failed.contains(id) {
            format!("{id} did not pass in this run")
        } else {
            format!("{id} never passed")
        }))
    }

    /// The units that the check `command` runs, at least one for each of its
    /// calls. The reason when a part of it is not understood or has no unit.
    pub fn units_of(&self, command: &str) -> Result<Vec<&TestUnit>, String> {
        let whole = || not_understood(command.trim());
        let parts = split_command(command).ok_or_else(whole)?;
        let (folder, calls) = match parts.split_first() {
            Some(((text, first), rest)) if first.first() == Some(&"cd") => {
                let folder = match first.as_slice() {
                    [_, folder] => folder_below("", folder),
                    _ => None,
                };
                (folder.ok_or_else(|| not_understood(text))?, rest)
            }
            _ => (String::new(), parts.as_slice()),
        };
        let mut units = Vec::new();
        for (text, words) in calls {
            let named = self.units_of_call(text, words, &folder)?;
            if named.is_empty() {
                return Err(not_understood(text));
            }
            units.extend(named);
        }
        if units.is_empty() {
            return Err(whole());
        }
        Ok(units)
    }

    fn units_of_call(
        &self,
        call: &str,
        words: &[&str],
        folder: &str,
    ) -> Result<Vec<&TestUnit>, String> {
        let other = || not_understood(call);
        if let ["cargo", "test", args @ ..] = words {
            return self.rust_units(call, args, folder);
        }
        // Only cargo knows patterns, the others take the names of files.
        if words.iter().any(|word| is_pattern(word)) {
            return Err(other());
        }
        let (words, folder) = without_launcher(words, folder).ok_or_else(other)?;
        match words {
            ["vitest", "run", args @ ..] => {
                let files = without_project(args).ok_or_else(other)?;
                self.js_units(call, "vitest", &files, &folder)
            }
            ["jest", files @ ..] => self.js_units(call, "jest", files, &folder),
            ["pytest", args @ ..] => {
                let mut files = args.to_vec();
                files.retain(|arg| !PYTEST_FLAGS.contains(arg));
                self.python_units(call, &files, &folder)
            }
            ["flutter", "test", files @ ..] => self.flutter_units(call, files, &folder),
            _ => Err(other()),
        }
    }

    /// The units of `cargo test <args>` in `folder`.
    fn rust_units(
        &self,
        text: &str,
        args: &[&str],
        folder: &str,
    ) -> Result<Vec<&TestUnit>, String> {
        let other = || not_understood(text);
        let call = CargoCall::read(args).ok_or_else(other)?;
        if !has_only_options_of(&call.options, self.rust_args) {
            return Err(other());
        }
        let folder = match call.manifest {
            Some("Cargo.toml") => folder.to_string(),
            Some("/Cargo.toml") => return Err(other()),
            Some(path) => path
                .strip_suffix("/Cargo.toml")
                .and_then(|path| folder_below(folder, path))
                .ok_or_else(other)?,
            None => folder.to_string(),
        };
        let folder = folder.as_str();
        let project = self
            .projects
            .iter()
            .filter(|project| project.stack == Stack::Rust && in_dir(folder, &project.dir))
            .max_by_key(|project| project.dir.len())
            .ok_or_else(other)?;
        let manifest = path_in(folder, "Cargo.toml");
        // A crate in the folder of a workspace need not belong to it.
        if project.dir != folder && !project.global_files.contains(&manifest) {
            return Err(other());
        }
        let known: BTreeSet<&str> = project
            .units
            .iter()
            .map(|unit| unit.run.package.as_str())
            .collect();
        // A `-p` list is never the whole workspace, not even one of all packages.
        let (packages, whole) = if call.workspace {
            (known, true)
        } else if call.packages.is_empty() {
            default_packages(&self.root.join(manifest), known).ok_or_else(other)?
        } else {
            (call.packages, false)
        };
        // phase built with the features of the whole workspace, a smaller call
        // builds such a package without them and so runs other tests.
        if !whole
            && let Some(package) = packages
                .iter()
                .find(|package| project.workspace_features.contains_key(**package))
        {
            return Err(one_line(&format!(
                "the check builds {package} without the features of the workspace"
            )));
        }
        // Built together, packages can turn on the features of each other, and
        // then cargo also runs the targets that phase left out.
        let has_left_out = project
            .left_out_targets
            .iter()
            .any(|target| packages.contains(target.package.as_str()));
        if packages.len() > 1 && has_left_out {
            return Err(other());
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
                if units.len() == count || self.takes_without_unit(project, package, target) {
                    return Err(other());
                }
            }
        }
        Ok(units)
    }

    /// True when `target` is a pattern that may also take a target of `package`
    /// without a unit, which cargo then runs too: one that phase left out, or one
    /// with `test = false`, which only the manifest tells.
    fn takes_without_unit(&self, project: &Project, package: &str, target: &Target<'_>) -> bool {
        let Target::Named { kind, name } = target else {
            return false;
        };
        if !is_pattern(name) {
            return false;
        }
        let is_left_out = project
            .left_out_targets
            .iter()
            .any(|left_out| left_out.package == package && pattern_takes(name, &left_out.target));
        if is_left_out {
            return true;
        }
        let manifests: Vec<Manifest> = project
            .global_files
            .iter()
            .filter(|path| *path == "Cargo.toml" || path.ends_with("/Cargo.toml"))
            .filter_map(|path| fs::read_to_string(self.root.join(path)).ok())
            .filter_map(|text| toml::from_str(&text).ok())
            .filter(|manifest: &Manifest| {
                manifest
                    .package
                    .as_ref()
                    .is_some_and(|found| found.name == package)
            })
            .collect();
        let has_unit = |target: &str| {
            project.units.iter().any(|unit| {
                unit.run.package == package && unit.run.kind == *kind && unit.run.target == target
            })
        };
        manifests.is_empty()
            || manifests
                .iter()
                .flat_map(|manifest| manifest.targets(kind))
                .any(|target| match &target.name {
                    Some(target) => pattern_takes(name, target) && !has_unit(target),
                    None => true,
                })
    }

    /// The units of `vitest run <files>` or `jest <files>` in `folder`.
    fn js_units(
        &self,
        call: &str,
        program: &str,
        files: &[&str],
        folder: &str,
    ) -> Result<Vec<&TestUnit>, String> {
        let other = || not_understood(call);
        let runner = JsRunner::new(self.js_runner.map(str::to_string));
        let runner = runner.resolve_runner(self.root, &self.root.join(folder));
        if !names_program(&runner.command, program) {
            return Err(other());
        }
        let mut units = self.file_units(call, Stack::Js, files, folder)?;
        // Both programs take a file as a filter, so it can name others too.
        for file in files {
            if self
                .without_unit
                .iter()
                .any(|other| filter_takes(file, other))
            {
                return Err(other());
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
            .ok_or_else(other)
    }

    /// The units of `pytest <files>` in `folder`.
    fn python_units(
        &self,
        call: &str,
        files: &[&str],
        folder: &str,
    ) -> Result<Vec<&TestUnit>, String> {
        let other = || not_understood(call);
        let runner = PythonRunner::new(self.python_runner.map(str::to_string));
        let command = runner.resolve_command(&self.root.join(folder));
        if !names_program(&command, "pytest") {
            return Err(other());
        }
        let units = self.file_units(call, Stack::Python, files, folder)?;
        let may_be_skipped = |text: &str| PYTHON_FILE_SKIPS.iter().any(|skip| text.contains(skip));
        let bad = self.first_bad_file(&units, |text| {
            finds(PYTHON_TEST, text) && !may_be_skipped(text)
        });
        match bad {
            Some(_) => Err(other()),
            None => Ok(units),
        }
    }

    /// The units of `flutter test <files>` in `folder`. phase runs the files of a
    /// package without Flutter with `dart test`.
    fn flutter_units(
        &self,
        call: &str,
        files: &[&str],
        folder: &str,
    ) -> Result<Vec<&TestUnit>, String> {
        let pubspec = self.root.join(folder).join("pubspec.yaml");
        let is_flutter =
            fs::read_to_string(pubspec).is_ok_and(|text| parse_pubspec(&text, folder).is_flutter);
        if !is_flutter {
            return Err(not_understood(call));
        }
        let units = self.file_units(call, Stack::Dart, files, folder)?;
        let bad = self.first_bad_file(&units, |text| finds(DART_TEST, text));
        // The units stand in the order of the files.
        match bad.and_then(|index| files.get(index)) {
            Some(file) => Err(one_line(&format!(
                "{file} has no test( call that phase finds"
            ))),
            None => Ok(units),
        }
    }

    /// The unit of each of `files`, all test files of the project in `folder`.
    /// The reason when there is no file, or one is an option, a folder or
    /// unknown.
    fn file_units(
        &self,
        call: &str,
        stack: Stack,
        files: &[&str],
        folder: &str,
    ) -> Result<Vec<&TestUnit>, String> {
        if files.is_empty() {
            return Err(not_understood(call));
        }
        let project = self
            .projects
            .iter()
            .find(|project| project.stack == stack && project.dir == folder);
        files
            .iter()
            .map(|file| {
                let path = path_in(folder, without_dot(file));
                project
                    .and_then(|project| {
                        project
                            .units
                            .iter()
                            .find(|unit| unit_test_file(unit).as_ref() == Some(&path))
                    })
                    .ok_or_else(|| {
                        if file.starts_with('-') {
                            not_understood(call)
                        } else {
                            one_line(&format!("{file} has no test unit"))
                        }
                    })
            })
            .collect()
    }

    /// The place in `units` of the first one whose test file `is_good` does not
    /// accept or that cannot be read.
    fn first_bad_file(&self, units: &[&TestUnit], is_good: impl Fn(&str) -> bool) -> Option<usize> {
        units.iter().position(|unit| {
            !unit_test_file(unit)
                .and_then(|path| fs::read_to_string(self.root.join(path)).ok())
                .is_some_and(|text| is_good(&text))
        })
    }
}

/// `text` as one line of at most [`REASON_CHARS`] characters.
fn one_line(text: &str) -> String {
    let line = text.replace(char::is_control, " ");
    if line.chars().count() <= REASON_CHARS {
        return line;
    }
    let start: String = line.chars().take(REASON_CHARS - 3).collect();
    format!("{start}...")
}

/// The reason for `call` when no more exact one is known. A long call is cut, so
/// that the end of the line stays.
fn not_understood(call: &str) -> String {
    let room = REASON_CHARS - "'' is not understood".len();
    let call = if call.chars().count() <= room {
        call.to_string()
    } else {
        let start: String = call.chars().take(room - 3).collect();
        format!("{start}...")
    };
    one_line(&format!("'{call}' is not understood"))
}

/// `path` in the repository-relative `folder`; empty is the root.
fn path_in(folder: &str, path: &str) -> String {
    if folder.is_empty() {
        path.to_string()
    } else {
        format!("{folder}/{path}")
    }
}

/// The repository-relative folder that `path` names in the folder `current`.
/// `None` for an absolute path and one with `..`, which may leave the repository.
fn folder_below(current: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.split('/').any(|part| part == "..") || is_pattern(path) {
        return None;
    }
    let folder = normalize_dir(path);
    Some(if folder.is_empty() {
        current.to_string()
    } else {
        path_in(current, &folder)
    })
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

/// `words` without the launchers in front of the program, and the folder in
/// which it then runs when the call starts in `folder`. `None` when a launcher
/// names a folder that is not understood.
fn without_launcher<'w, 't>(
    mut words: &'w [&'t str],
    folder: &str,
) -> Option<(&'w [&'t str], String)> {
    let mut folder = folder.to_string();
    loop {
        if let Some((path, rest)) = pnpm_folder(words) {
            folder = folder_below(&folder, path)?;
            words = rest;
            continue;
        }
        let Some((launcher, rest)) = LAUNCHERS
            .iter()
            .find_map(|launcher| Some((*launcher, words.strip_prefix(*launcher)?)))
        else {
            return Some((words, folder));
        };
        words = rest;
        if launcher == ["uv", "run"] {
            while let ["--extra", name, rest @ ..] = words
                && !name.starts_with('-')
            {
                words = rest;
            }
        }
    }
}

/// The folder and the rest of `pnpm [--config.KEY=VALUE] --dir <folder> exec`.
fn pnpm_folder<'w, 't>(words: &'w [&'t str]) -> Option<(&'t str, &'w [&'t str])> {
    let mut rest = words.strip_prefix(&["pnpm"])?;
    while let [first, others @ ..] = rest
        && let Some(setting) = first.strip_prefix("--config.")
    {
        let (key, value) = setting.split_once('=')?;
        if key.is_empty() || value.is_empty() {
            return None;
        }
        rest = others;
    }
    match rest {
        ["--dir" | "-C", folder, "exec", rest @ ..] if !folder.starts_with('-') => {
            Some((*folder, rest))
        }
        _ => None,
    }
}

/// The arguments of `vitest run` without `--project NAME`, which only narrows
/// what runs. `None` when the name is missing.
fn without_project<'t>(args: &[&'t str]) -> Option<Vec<&'t str>> {
    let mut files = Vec::new();
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        let name = if arg == "--project" {
            args.next()?
        } else if let Some(name) = arg.strip_prefix("--project=") {
            name
        } else {
            files.push(arg);
            continue;
        };
        if name.is_empty() || name.starts_with('-') {
            return None;
        }
    }
    Some(files)
}

/// True when `program` is a word of `command`, with which phase runs the test
/// files of a project. The accepted `phase.toml` says how a project runs its
/// tests, so options or a script around the program do not matter.
fn names_program(command: &str, program: &str) -> bool {
    command.split_whitespace().any(|word| word == program)
}

/// True for a pattern of cargo. Only a quoted word can hold one, see
/// [`split_command`].
fn is_pattern(word: &str) -> bool {
    word.contains(['*', '?'])
}

/// True when cargo's `pattern` takes the target `name`. `**` is an error there.
fn pattern_takes(pattern: &str, name: &str) -> bool {
    let regex = regex::escape(pattern)
        .replace(r"\*", ".*")
        .replace(r"\?", ".");
    !pattern.contains("**") && finds(&format!("^{regex}$"), name)
}

// --------------------------------------------------------------- cargo test

/// The arguments of one `cargo test`.
struct CargoCall<'a> {
    workspace: bool,
    /// The packages named with `-p`.
    packages: BTreeSet<&'a str>,
    /// The targets to run, [`Target::Every`] when none is named.
    targets: Vec<Target<'a>>,
    /// The value of `--manifest-path`.
    manifest: Option<&'a str>,
    /// Everything else.
    options: Vec<String>,
}

enum Target<'a> {
    /// Everything `cargo test` runs in a package, with its doc tests.
    Every,
    /// The unit tests of the library.
    Lib,
    /// The test or bin target (`kind`) of this name, or all that it takes as a
    /// pattern.
    Named { kind: &'static str, name: &'a str },
}

impl Target<'_> {
    fn holds(&self, run: &RunSpec) -> bool {
        match self {
            Target::Every => true,
            Target::Lib => run.kind == "lib",
            Target::Named { kind, name } if is_pattern(name) => {
                run.kind == *kind && pattern_takes(name, &run.target)
            }
            Target::Named { kind, name } => run.kind == *kind && run.target == *name,
        }
    }
}

impl<'a> CargoCall<'a> {
    /// `None` when an option lacks its value, both the workspace and a package
    /// are named, or two manifests are.
    fn read(args: &[&'a str]) -> Option<Self> {
        let mut call = Self {
            workspace: false,
            packages: BTreeSet::new(),
            targets: Vec::new(),
            manifest: None,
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
                "--manifest-path" => {
                    if call.manifest.replace(value()?).is_some() {
                        return None;
                    }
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

/// True when each option `given` in a check is one of the `rust_args` with which
/// the units ran, with the same value. The check need not repeat the others. A
/// test name filter and everything after `--` is no option, so it is refused here.
fn has_only_options_of(given: &[String], rust_args: &[String]) -> bool {
    let (Ok(given), Ok(configured)) = (cargo_options(given), cargo_options(rust_args)) else {
        return false;
    };
    given.iter().all(|option| {
        configured
            .iter()
            .any(|other| (other.name, other.value) == (option.name, option.value))
    })
}

#[derive(Deserialize)]
struct Manifest {
    package: Option<ManifestPackage>,
    workspace: Option<ManifestWorkspace>,
    #[serde(default)]
    test: Vec<ManifestTarget>,
    #[serde(default)]
    bin: Vec<ManifestTarget>,
}

impl Manifest {
    /// The targets of `kind` (test or bin) that the manifest lists.
    fn targets(&self, kind: &str) -> &[ManifestTarget] {
        if kind == "bin" { &self.bin } else { &self.test }
    }
}

#[derive(Deserialize)]
struct ManifestTarget {
    name: Option<String>,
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
/// only a workspace, and then true for the whole workspace. `None` when
/// `default-members` decides, or without a unit.
fn default_packages<'a>(
    manifest: &Path,
    known: BTreeSet<&'a str>,
) -> Option<(BTreeSet<&'a str>, bool)> {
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
            .map(|name| (BTreeSet::from([*name]), false)),
        None => manifest.workspace.is_some().then_some((known, true)),
    }
}

// ------------------------------------------------------- the text of a check

/// The calls in `command`, which `&&` or `;` separate, each as its text
/// and its words. `None`
/// when a character stands in it that a shell may give a meaning: todo runs a
/// check with PowerShell on Windows and with `sh` elsewhere, and what is left
/// means the same in both. `*` and `?` stand only in a quoted word, because `sh`
/// may expand them in another one.
fn split_command(command: &str) -> Option<Vec<(&str, Vec<&str>)>> {
    let command = command.trim();
    let mut calls = Vec::new();
    let mut words = Vec::new();
    let mut start = command;
    let mut rest = command;
    while !rest.is_empty() {
        if let Some(next) = rest.strip_prefix("&&").or_else(|| rest.strip_prefix(';')) {
            let call = start.get(..start.len() - rest.len())?.trim_end();
            calls.push((call, std::mem::take(&mut words)));
            rest = next.trim_start();
            start = rest;
            continue;
        }
        // PowerShell prints a quoted word at the start instead of running it.
        let quote = rest
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'') && !words.is_empty());
        let (word, next) = match quote {
            Some(quote) => rest.get(1..)?.split_once(quote)?,
            None => rest.split_at(rest.find(|c: char| !is_plain(c)).unwrap_or(rest.len())),
        };
        let is_known = |c: char| is_plain(c) || (quote.is_some() && matches!(c, ' ' | '*' | '?'));
        let is_whole =
            next.is_empty() || next.starts_with([' ', '\t', ';']) || next.starts_with("&&");
        if word.is_empty() || !word.chars().all(is_known) || !is_whole {
            return None;
        }
        words.push(word);
        rest = next.trim_start_matches([' ', '\t']);
    }
    calls.push((start, words));
    calls
        .iter()
        .all(|(_, words)| !words.is_empty())
        .then_some(calls)
}

/// True for a character that means only itself in a word of any shell.
fn is_plain(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '=' | ',')
}
