//! Rust test runner for `phase test-changed` (T-181, T-205).
//!
//! Untraced ([`StackRunner::run`]): builds the selected Cargo targets once
//! with `cargo test --no-run`, then runs each selected [`TestUnit`]
//! individually through `cargo test` and prints a `PHASE-STEP` line (T-162
//! format) after each unit.
//!
//! Traced (M25, T-205): [`RustBuild::build`] builds the selected targets once,
//! untraced, with `cargo test --no-run --message-format=json-render-diagnostics`
//! and reads every test executable from the `compiler-artifact` messages.
//! [`RustBuild::unit_command`] runs one unit's executable directly from its
//! package folder (a lib unit with its module filter), so the tracer sees
//! only the test run, with the variables `cargo test` sets at run time in its
//! environment (T-286). A compiled test binary reads no source files when it
//! runs, so [`RustBuild::unit_inputs`] adds the unit's compile-time inputs:
//! every file rustc's dep-info (`<target>/deps/<name>-<hash>.d`) lists for
//! the executable (`include_str!` files too), the files the dep-info of the
//! local (path) crates built with it lists (its library, path dependencies,
//! build scripts), their `Cargo.toml` files and the workspace's `Cargo.toml`
//! and `Cargo.lock`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use serde_json::Value;

use crate::error::PhaseError;
use crate::runner::Echo;
use crate::select::rust::metadata_args;
use crate::select::trace;
use crate::select::{Project, StackRunner, TestUnit, UnitCommand, UnitResult};

/// The longest list of exact lib test names (in bytes, with separators) a
/// lib unit passes on its command line; [`LibTests::filter_args`] replaces a
/// longer list, so the command stays below the 8191-character limit of
/// `cmd.exe`.
pub const MAX_EXACT_FILTER_LEN: usize = 6000;

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs selected Rust test units using `cargo test`.
#[derive(Debug, Default, Clone)]
pub struct RustRunner {
    /// The cargo options of `[test_select] rust_args`.
    rust_args: Vec<String>,
}

impl RustRunner {
    /// A runner that passes `rust_args` to every cargo call.
    pub fn new(rust_args: Vec<String>) -> Self {
        Self { rust_args }
    }
}

impl StackRunner for RustRunner {
    fn run(
        &self,
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        echo: Echo,
    ) -> Result<Vec<UnitResult>, PhaseError> {
        self.run_with_findings(root, project, units, echo)
            .map(|(results, _)| results)
    }

    /// Builds `unit`'s target (untraced) and returns the command that runs
    /// its test executable directly; `Ok(None)` for a doc unit, a failed
    /// build or an executable that was not found. `phase test-changed`
    /// builds all selected units of a project at once with
    /// [`RustBuild::build`] instead.
    fn unit_command(
        &self,
        root: &Path,
        project: &Project,
        unit: &TestUnit,
        _report_dir: &Path,
    ) -> Result<Option<UnitCommand>, PhaseError> {
        if unit_key(unit).is_none() {
            return Ok(None);
        }
        let build = RustBuild::build(root, project, &[unit], &self.rust_args, Echo::Silent)?;
        Ok(build.unit_command(unit))
    }
}

impl RustRunner {
    /// [`StackRunner::run`], with what the run learned about its lib units.
    pub fn run_with_findings(
        &self,
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        echo: Echo,
    ) -> Result<(Vec<UnitResult>, LibFindings), PhaseError> {
        let mut findings = LibFindings::default();
        if units.is_empty() {
            return Ok((Vec::new(), findings));
        }

        let cwd = project_cwd(root, project);

        // Step 1: Build selected non-doc targets once per package with `--no-run`.
        let failed_packages = build_selected_targets(&cwd, units, &self.rust_args, echo)?;

        // Cache `--lib -- --list --format terse` output per package so multiple
        // lib module units in the same package only list tests once.
        let mut lib_test_cache: BTreeMap<String, LibTests> = BTreeMap::new();

        // Step 2: Run each selected unit and report its result.
        let mut results = Vec::with_capacity(units.len());
        for unit in units {
            if let Some(&build_seconds) = failed_packages.get(&unit.run.package) {
                let result = UnitResult {
                    id: unit.id.clone(),
                    passed: false,
                    seconds: build_seconds,
                };
                emit_step(&result, echo);
                results.push(result);
                continue;
            }

            let result = run_unit(
                &cwd,
                project,
                unit,
                &self.rust_args,
                &mut lib_test_cache,
                echo,
            )?;
            if unit.run.kind == "lib"
                && let Some(tests) = lib_test_cache.get(&unit.run.package)
            {
                findings.add(unit, tests);
            }
            emit_step(&result, echo);
            results.push(result);
        }

        Ok((results, findings))
    }
}

/// The compile-time inputs of one traced unit (M25, T-205): what its test
/// executable was built from. The paths are absolute OS paths, made
/// repository-relative by [`crate::select::trace::Normalizer`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitInputs {
    /// The test executable the unit runs.
    pub executable: Option<PathBuf>,
    /// Every source and manifest file the executable was compiled from.
    pub files: BTreeSet<PathBuf>,
    /// Why the inputs are incomplete (a dep-info file that could not be
    /// found or read); `None` when they are complete.
    pub untraceable: Option<String>,
}

impl UnitInputs {
    /// True when there is no executable, no file and no untraceable reason.
    pub fn is_empty(&self) -> bool {
        self.executable.is_none() && self.files.is_empty() && self.untraceable.is_none()
    }
}

/// One test executable from the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestBinary {
    /// The test executable (`<target>/deps/<name>-<hash>[.exe]`).
    pub executable: PathBuf,
    /// The package folder the executable runs in (as `cargo test` does).
    pub package_dir: PathBuf,
    /// The package's `Cargo.toml`.
    pub manifest: PathBuf,
    /// The executable's dep-info file, when it could be read.
    pub dep_info: Option<PathBuf>,
    /// Every file the dep-info lists, as absolute paths.
    pub sources: BTreeSet<PathBuf>,
    /// Why `sources` is incomplete; `None` when it is complete.
    pub untraceable: Option<String>,
}

/// One package's part of a [`RustBuild`].
#[derive(Debug, Clone, Default)]
struct PackageBuild {
    /// How long the build took when it failed; `None` when it succeeded.
    failed: Option<f64>,
    /// The test executables by (`test` | `bin` | `example` | `bench` | `lib`,
    /// target name; empty for `lib`).
    binaries: BTreeMap<(String, String), TestBinary>,
    /// The inputs every test executable of the package shares: the files of
    /// the local non-test crates built with them and the manifests.
    shared: BTreeSet<PathBuf>,
    /// Why `shared` is incomplete; `None` when it is complete.
    untraceable: Option<String>,
    /// The tests of the lib executable by unit, or why listing them failed;
    /// `None` when no lib unit was built.
    lib_tests: Option<Result<LibTests, String>>,
    /// The programs built with the tests, by package `Cargo.toml` and target
    /// name (as in `Cargo.toml`).
    programs: BTreeMap<PathBuf, BTreeMap<String, PathBuf>>,
}

/// The test executables of the selected units of one project, built once,
/// untraced (M25, T-205).
#[derive(Debug, Clone, Default)]
pub struct RustBuild {
    packages: BTreeMap<String, PackageBuild>,
    /// The run-time variables of every package, by its `Cargo.toml`.
    env: BTreeMap<PathBuf, Vec<(OsString, OsString)>>,
}

impl RustBuild {
    /// Builds the selected non-doc targets of `units` (all from `project`)
    /// once per package with `cargo test --no-run
    /// --message-format=json-render-diagnostics` (the package and target
    /// flags of [`StackRunner::run`]) and reads every test executable and
    /// dep-info file. Compiler errors are printed to stderr as `echo` says;
    /// a failed build fails every selected unit of its package
    /// ([`RustBuild::failed`]). `rust_args` are the cargo options of
    /// `[test_select] rust_args`.
    pub fn build(
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        rust_args: &[String],
        echo: Echo,
    ) -> Result<Self, PhaseError> {
        let cwd = project_cwd(root, project);
        let err_sink = match echo {
            Echo::Silent => Sink::None,
            Echo::Split | Echo::Stderr => Sink::Stderr,
        };
        let mut packages = BTreeMap::new();
        for (pkg, targets) in group_targets(units) {
            let mut args = cargo_test(rust_args);
            args.push("--no-run".to_string());
            args.push("--message-format=json-render-diagnostics".to_string());
            args.extend(targets.args(&pkg));
            let started = Instant::now();
            let outcome = run_test_program(Path::new("cargo"), &cwd, &args, Sink::None, err_sink)?;
            let mut build = PackageBuild::default();
            if !outcome.success {
                build.failed = Some(started.elapsed().as_secs_f64());
                packages.insert(pkg, build);
                continue;
            }
            build.collect(&cwd, &read_artifacts(&outcome.stdout));
            if targets.lib {
                let listed = build.list_lib_tests()?;
                build.lib_tests = Some(listed.map(|all| LibTests::of_package(all, project, &pkg)));
            }
            packages.insert(pkg, build);
        }
        let env = if packages.values().any(|build| !build.binaries.is_empty()) {
            package_env(&cwd, rust_args)?
        } else {
            BTreeMap::new()
        };
        Ok(Self { packages, env })
    }

    /// How long the failed build of `unit`'s package took; `None` when it
    /// did not fail (or was not built).
    pub fn failed(&self, unit: &TestUnit) -> Option<f64> {
        self.packages.get(&unit.run.package)?.failed
    }

    /// The test executable of `unit`; `None` for a doc unit or when the
    /// build did not report one.
    pub fn binary(&self, unit: &TestUnit) -> Option<&TestBinary> {
        let key = unit_key(unit)?;
        self.packages.get(&unit.run.package)?.binaries.get(&key)
    }

    /// The command that runs `unit`'s test executable directly from its
    /// package folder. Its environment holds `CARGO`, `CARGO_MANIFEST_DIR`,
    /// `CARGO_MANIFEST_PATH` and the `CARGO_PKG_*` variables as `cargo test`
    /// sets them, and for an integration test or bench `CARGO_BIN_EXE_<name>`
    /// of every program of the package. A lib unit runs only its own tests
    /// (see [`LibTests::filter_args`]); the unit's own `args` follow. `None`
    /// for a doc unit, a failed build, a missing executable or a lib
    /// executable whose tests could not be listed: such a unit runs through
    /// [`StackRunner::run`].
    pub fn unit_command(&self, unit: &TestUnit) -> Option<UnitCommand> {
        let package = self.packages.get(&unit.run.package)?;
        if package.failed.is_some() {
            return None;
        }
        let binary = package.binaries.get(&unit_key(unit)?)?;
        let mut args = Vec::new();
        if unit.run.kind == "lib" {
            let Some(Ok(tests)) = &package.lib_tests else {
                return None;
            };
            args = tests.filter_args(&unit.run.target);
        }
        args.extend(unit.run.args.iter().cloned());
        let mut env = self.env.get(&binary.manifest).cloned().unwrap_or_default();
        env.push((
            "CARGO_MANIFEST_DIR".into(),
            binary.package_dir.clone().into_os_string(),
        ));
        if matches!(unit.run.kind.as_str(), "test" | "bench") {
            for (name, program) in package.programs.get(&binary.manifest).into_iter().flatten() {
                env.push((
                    format!("CARGO_BIN_EXE_{name}").into(),
                    program.clone().into_os_string(),
                ));
            }
        }
        Some(UnitCommand {
            command: direct_command(binary, &args),
            cwd: binary.package_dir.clone(),
            report: None,
            env,
        })
    }

    /// What the build shows about the lib units among `units`; nothing about a
    /// unit whose library failed to build or to list its tests.
    pub fn lib_findings(&self, units: &[&TestUnit]) -> LibFindings {
        let mut findings = LibFindings::default();
        for unit in units.iter().filter(|unit| unit.run.kind == "lib") {
            if let Some(package) = self.packages.get(&unit.run.package)
                && let Some(Ok(tests)) = &package.lib_tests
            {
                findings.add(unit, tests);
            }
        }
        findings
    }

    /// The compile-time inputs of `unit`: its executable, every file its
    /// dep-info lists, the inputs its package's test executables share and
    /// its package's `Cargo.toml`. Untraceable when the unit has no
    /// executable or a dep-info file could not be read.
    pub fn unit_inputs(&self, unit: &TestUnit) -> UnitInputs {
        let Some(package) = self.packages.get(&unit.run.package) else {
            return UnitInputs {
                untraceable: Some(format!("`{}` was not built", unit.id)),
                ..UnitInputs::default()
            };
        };
        let Some(binary) = unit_key(unit).and_then(|key| package.binaries.get(&key)) else {
            return UnitInputs {
                untraceable: Some(format!(
                    "the build reported no test executable for `{}`",
                    unit.id
                )),
                ..UnitInputs::default()
            };
        };
        let mut files = binary.sources.clone();
        files.extend(package.shared.iter().cloned());
        files.insert(binary.manifest.clone());
        UnitInputs {
            executable: Some(binary.executable.clone()),
            files,
            untraceable: join_reasons(binary.untraceable.clone(), package.untraceable.clone()),
        }
    }
}

impl PackageBuild {
    /// Takes the test executables and the shared inputs from `artifacts`.
    /// Relative dep-info paths are relative to the workspace folder `cwd`
    /// (where rustc ran).
    fn collect(&mut self, cwd: &Path, artifacts: &[Artifact]) {
        self.shared.insert(cwd.join("Cargo.toml"));
        self.shared.insert(cwd.join("Cargo.lock"));
        for artifact in artifacts {
            let package_dir = artifact
                .manifest_path
                .parent()
                .map_or_else(|| cwd.to_path_buf(), Path::to_path_buf);
            if artifact.test {
                let (Some(executable), Some(key)) = (&artifact.executable, artifact.test_key())
                else {
                    continue;
                };
                let candidate = executable.with_extension("d");
                let (dep_info, sources, untraceable) = match read_dep_info(
                    &candidate,
                    &[cwd, &package_dir],
                ) {
                    Ok(sources) => (Some(candidate), sources, None),
                    Err(error) => {
                        let reason = format!(
                            "the dep-info file {} of a test executable could not be read: {error}",
                            candidate.display()
                        );
                        (None, BTreeSet::new(), Some(reason))
                    }
                };
                self.binaries.entry(key).or_insert(TestBinary {
                    executable: executable.clone(),
                    package_dir,
                    manifest: artifact.manifest_path.clone(),
                    dep_info,
                    sources,
                    untraceable,
                });
            } else if artifact.is_local() {
                if artifact.kinds.iter().any(|kind| kind == "bin")
                    && let Some(executable) = &artifact.executable
                {
                    self.programs
                        .entry(artifact.manifest_path.clone())
                        .or_default()
                        .insert(artifact.name.clone(), executable.clone());
                }
                self.shared.insert(artifact.manifest_path.clone());
                let found = find_dep_info(artifact)
                    .ok_or_else(|| "no dep-info file was found".to_string())
                    .and_then(|path| {
                        read_dep_info(&path, &[cwd, &package_dir]).map_err(|e| e.to_string())
                    });
                match found {
                    Ok(sources) => self.shared.extend(sources),
                    Err(error) => {
                        let reason = format!(
                            "the compile inputs of `{}` ({}) are unknown: {error}",
                            artifact.name,
                            artifact.manifest_path.display()
                        );
                        self.untraceable = join_reasons(self.untraceable.take(), Some(reason));
                    }
                }
            }
        }
    }

    /// The test names of the lib executable (`--list --format terse`), or
    /// why they could not be listed.
    fn list_lib_tests(&self) -> Result<Result<Vec<String>, String>, PhaseError> {
        let Some(binary) = self.binaries.get(&("lib".to_string(), String::new())) else {
            return Ok(Err("the build reported no lib test executable".to_string()));
        };
        let args = ["--list", "--format", "terse"].map(str::to_string);
        let outcome = run_test_program(
            &binary.executable,
            &binary.package_dir,
            &args,
            Sink::None,
            Sink::None,
        )?;
        if !outcome.success {
            return Ok(Err(format!(
                "listing the tests of {} failed: {}",
                binary.executable.display(),
                outcome.stderr.trim()
            )));
        }
        Ok(Ok(parse_test_list(&outcome.stdout)))
    }
}

/// The key of `unit`'s test executable in a [`PackageBuild`]; `None` for a
/// doc unit (or an unknown kind).
fn unit_key(unit: &TestUnit) -> Option<(String, String)> {
    match unit.run.kind.as_str() {
        "test" | "bin" | "example" | "bench" => {
            Some((unit.run.kind.clone(), unit.run.target.clone()))
        }
        "lib" => Some(("lib".to_string(), String::new())),
        _ => None,
    }
}

/// Joins two optional reasons with `; `.
fn join_reasons(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (None, second) => second,
        (first, None) => first,
        (Some(first), Some(second)) => Some(format!("{first}; {second}")),
    }
}

/// The tests of one library, each assigned to exactly one unit (T-352).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibTests {
    /// Every test name on the list of the built test program.
    all: Vec<String>,
    /// The test names of each module unit by its module path, and those of
    /// the rest unit under the empty path.
    by_module: BTreeMap<String, Vec<String>>,
}

impl LibTests {
    /// Assigns every name in `all` to the unit with the longest path in
    /// `modules` that the test lies in, else to the rest unit. `modules` must
    /// hold the module paths of all units of the library, not only of the
    /// selected ones, or the rest unit runs the tests of the others too.
    pub fn assign(all: Vec<String>, modules: &BTreeSet<String>) -> Self {
        let mut by_module: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in &all {
            let mut path = name.as_str();
            let mut owner = "";
            while let Some((parent, _)) = path.rsplit_once("::") {
                if modules.contains(parent) {
                    owner = parent;
                    break;
                }
                path = parent;
            }
            by_module
                .entry(owner.to_string())
                .or_default()
                .push(name.clone());
        }
        Self { all, by_module }
    }

    /// [`LibTests::assign`] with the module paths of every lib unit that
    /// `project` has for `package`.
    fn of_package(all: Vec<String>, project: &Project, package: &str) -> Self {
        let modules = project
            .units
            .iter()
            .filter(|unit| {
                unit.run.kind == "lib" && unit.run.package == package && !unit.run.target.is_empty()
            })
            .map(|unit| unit.run.target.clone())
            .collect();
        Self::assign(all, &modules)
    }

    /// The tests of the unit with module path `mod_path` (empty for the rest
    /// unit).
    pub fn of(&self, mod_path: &str) -> &[String] {
        self.by_module.get(mod_path).map_or(&[], Vec::as_slice)
    }

    /// The libtest arguments that run the tests of the unit with module path
    /// `mod_path` (empty for the rest unit):
    ///
    /// - `--exact` and every name, while they fit in [`MAX_EXACT_FILTER_LEN`];
    /// - else, for the rest unit, no filter: the whole test program runs;
    /// - else the filter `<mod_path>::` with a `--skip` for the tests of other
    ///   units that contain it, as many as fit and only where the `--skip`
    ///   leaves out no test of this unit;
    /// - with no test, `--exact <mod_path>::`, which matches no test name, so
    ///   the run passes with 0 tests.
    ///
    /// A long list may so run a test of another unit twice, but never leaves
    /// one out.
    pub fn filter_args(&self, mod_path: &str) -> Vec<String> {
        let own = self.of(mod_path);
        let prefix = format!("{mod_path}::");
        if own.is_empty() {
            return vec!["--exact".to_string(), prefix];
        }
        let len: usize = own.iter().map(|name| name.len() + 3).sum();
        if len <= MAX_EXACT_FILTER_LEN {
            let mut args = vec!["--exact".to_string()];
            args.extend(own.iter().cloned());
            return args;
        }
        if mod_path.is_empty() {
            return Vec::new();
        }
        let own_names: BTreeSet<&str> = own.iter().map(String::as_str).collect();
        let mut len = prefix.len() + 3;
        let mut args = vec![prefix.clone()];
        for name in &self.all {
            if !name.contains(prefix.as_str())
                || own_names.contains(name.as_str())
                || own.iter().any(|own| own.contains(name.as_str()))
            {
                continue;
            }
            len += "--skip ".len() + name.len() + 3;
            if len > MAX_EXACT_FILTER_LEN {
                break;
            }
            args.push("--skip".to_string());
            args.push(name.clone());
        }
        args
    }
}

/// What a run learned about the lib units it ran (T-352).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibFindings {
    /// The rest units that ran tests which lie in a module, with the names of
    /// those tests.
    pub rest: Vec<(String, Vec<String>)>,
    /// The ids of the module units that no test belongs to.
    pub unmatched: Vec<String>,
}

impl LibFindings {
    /// Adds what `tests`, the tests of `unit`'s library, say about `unit`.
    fn add(&mut self, unit: &TestUnit, tests: &LibTests) {
        let own = tests.of(&unit.run.target);
        if !unit.run.target.is_empty() {
            if own.is_empty() {
                self.unmatched.push(unit.id.clone());
            }
            return;
        }
        let in_modules: Vec<String> = own
            .iter()
            .filter(|name| name.contains("::"))
            .cloned()
            .collect();
        if !in_modules.is_empty() {
            self.rest.push((unit.id.clone(), in_modules));
        }
    }

    /// Adds the findings of `other`.
    pub fn extend(&mut self, other: LibFindings) {
        self.rest.extend(other.rest);
        self.unmatched.extend(other.unmatched);
    }
}

/// The test names in the output of `--list --format terse`. A benchmark counts
/// as a test, because `cargo test` runs it once.
pub fn parse_test_list(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_suffix(": test")
                .or_else(|| line.strip_suffix(": benchmark"))
        })
        .map(str::to_string)
        .collect()
}

/// The shell command that runs `binary` with `args`.
fn direct_command(binary: &TestBinary, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(shell_quote(&binary.executable.to_string_lossy()));
    parts.extend(args.iter().map(|arg| shell_quote(arg)));
    parts.join(" ")
}

/// The variables `cargo test` sets for the test programs of every workspace
/// package of `cwd`, by its `Cargo.toml`: `CARGO`, `CARGO_MANIFEST_PATH` and
/// `CARGO_PKG_*`.
fn package_env(
    cwd: &Path,
    rust_args: &[String],
) -> Result<BTreeMap<PathBuf, Vec<(OsString, OsString)>>, PhaseError> {
    let mut args = ["metadata", "--format-version", "1", "--no-deps"]
        .map(str::to_string)
        .to_vec();
    args.extend(metadata_args(rust_args));
    let outcome = run_program(Path::new("cargo"), cwd, &args, Sink::None, Sink::None)?;
    if !outcome.success {
        return Err(PhaseError::command_failed(format!(
            "`cargo metadata` failed: {}",
            outcome.stderr.trim()
        )));
    }
    let metadata: Value = serde_json::from_str(&outcome.stdout).map_err(|error| {
        PhaseError::command_failed(format!("`cargo metadata` printed no JSON: {error}"))
    })?;
    let cargo = cargo_path(cwd);
    let packages = metadata.get("packages").and_then(Value::as_array);
    Ok(packages
        .into_iter()
        .flatten()
        .filter_map(|package| {
            let manifest = PathBuf::from(package.get("manifest_path")?.as_str()?);
            let mut env = pkg_vars(package);
            env.push(("CARGO".into(), cargo.clone()));
            env.push((
                "CARGO_MANIFEST_PATH".into(),
                manifest.clone().into_os_string(),
            ));
            Some((manifest, env))
        })
        .collect())
}

/// The `CARGO_PKG_*` variables of one `cargo metadata` package; a field the
/// manifest does not set is empty, as under cargo.
fn pkg_vars(package: &Value) -> Vec<(OsString, OsString)> {
    let text = |key: &str| package.get(key).and_then(Value::as_str).unwrap_or_default();
    let authors: Vec<&str> = package
        .get("authors")
        .and_then(Value::as_array)
        .map(|authors| authors.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let version = text("version");
    let core = version.split_once('+').map_or(version, |(core, _)| core);
    let (numbers, pre) = core.split_once('-').unwrap_or((core, ""));
    let mut numbers = numbers.split('.');
    let major = numbers.next().unwrap_or_default();
    let minor = numbers.next().unwrap_or_default();
    let patch = numbers.next().unwrap_or_default();
    [
        ("NAME", text("name").to_string()),
        ("VERSION", version.to_string()),
        ("VERSION_MAJOR", major.to_string()),
        ("VERSION_MINOR", minor.to_string()),
        ("VERSION_PATCH", patch.to_string()),
        ("VERSION_PRE", pre.to_string()),
        ("AUTHORS", authors.join(":")),
        ("DESCRIPTION", text("description").to_string()),
        ("HOMEPAGE", text("homepage").to_string()),
        ("REPOSITORY", text("repository").to_string()),
        ("LICENSE", text("license").to_string()),
        ("LICENSE_FILE", text("license_file").to_string()),
        ("RUST_VERSION", text("rust_version").to_string()),
        ("README", text("readme").to_string()),
    ]
    .into_iter()
    .map(|(name, value)| (format!("CARGO_PKG_{name}").into(), value.into()))
    .collect()
}

/// The cargo program `cargo test` names in `CARGO`: the one of the toolchain
/// in use in `cwd` (not the rustup proxy), else `cargo`.
fn cargo_path(cwd: &Path) -> OsString {
    let args = ["--print", "sysroot"].map(str::to_string);
    run_program(Path::new("rustc"), cwd, &args, Sink::None, Sink::None)
        .ok()
        .filter(|outcome| outcome.success)
        .map(|outcome| {
            Path::new(outcome.stdout.trim())
                .join("bin")
                .join(format!("cargo{}", std::env::consts::EXE_SUFFIX))
        })
        .filter(|path| path.is_file())
        .map_or_else(|| "cargo".into(), PathBuf::into_os_string)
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

/// One `compiler-artifact` message of `cargo --message-format=json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    /// The package id (`path+file://...` for a local package).
    pub package_id: String,
    /// The package's `Cargo.toml`.
    pub manifest_path: PathBuf,
    /// The target kinds, such as `lib`, `test`, `bin` or `custom-build`.
    pub kinds: Vec<String>,
    /// The target name.
    pub name: String,
    /// True for a test build (`profile.test`).
    pub test: bool,
    /// The files the compiler produced.
    pub filenames: Vec<PathBuf>,
    /// The executable, for a test, a bin or a build script.
    pub executable: Option<PathBuf>,
}

impl Artifact {
    /// True for a package on disk (a workspace member or a path dependency),
    /// not one from a registry or git.
    pub fn is_local(&self) -> bool {
        self.package_id.contains("path+file://")
    }

    /// The [`PackageBuild`] key of a test artifact: `test`, `bin`, `example`
    /// and `bench` targets by name, every library kind as `lib`; `None` for
    /// build scripts.
    fn test_key(&self) -> Option<(String, String)> {
        let has = |kind: &str| self.kinds.iter().any(|k| k == kind);
        if has("test") {
            Some(("test".to_string(), self.name.clone()))
        } else if has("bin") {
            Some(("bin".to_string(), self.name.clone()))
        } else if has("example") {
            Some(("example".to_string(), self.name.clone()))
        } else if has("bench") {
            Some(("bench".to_string(), self.name.clone()))
        } else if has("custom-build") {
            None
        } else {
            Some(("lib".to_string(), String::new()))
        }
    }
}

/// Every `compiler-artifact` message in the JSON lines `stdout`; other lines
/// are skipped.
pub fn read_artifacts(stdout: &str) -> Vec<Artifact> {
    fn text(value: Option<&Value>) -> Option<String> {
        value.and_then(Value::as_str).map(str::to_string)
    }
    fn strings(value: Option<&Value>) -> Vec<String> {
        value
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(|item| text(Some(item))).collect())
            .unwrap_or_default()
    }
    stdout
        .lines()
        .filter_map(|line| {
            let value: Value = serde_json::from_str(line.trim()).ok()?;
            if value.get("reason")?.as_str()? != "compiler-artifact" {
                return None;
            }
            let target = value.get("target");
            Some(Artifact {
                package_id: text(value.get("package_id")).unwrap_or_default(),
                manifest_path: PathBuf::from(text(value.get("manifest_path")).unwrap_or_default()),
                kinds: strings(target.and_then(|t| t.get("kind"))),
                name: text(target.and_then(|t| t.get("name"))).unwrap_or_default(),
                test: value
                    .get("profile")
                    .and_then(|p| p.get("test"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                filenames: strings(value.get("filenames"))
                    .into_iter()
                    .map(PathBuf::from)
                    .collect(),
                executable: text(value.get("executable")).map(PathBuf::from),
            })
        })
        .collect()
}

/// The dep-info file of a non-test artifact.
///
/// `target/` can hold builds of the same crate with other features, and cargo
/// writes `<profile>/<name>.d` only when the target itself is asked for, not
/// when it is built for a test. So the compiler's own file of the reported
/// build comes first: the one beside the program that is the same file (a hard
/// link) as the reported one, and the one of a produced file in the compiler's
/// output folder (`deps` or `out`).
///
/// Then for each produced file
/// `<dir>/<stem>.<ext>`, `<dir>/<stem>.d` or (for `lib<name>-<hash>.rlib`)
/// `<dir>/<name>-<hash>.d`, the first that exists (cargo's own dep-info of
/// an uplifted file has absolute paths); else the one `<crate>-<hash>.d` in
/// the folder of a produced file (a build script's folder), when there is
/// exactly one; else, for a program, the one beside a program with the same
/// content in the compiler's output folders (T-284).
pub fn find_dep_info(artifact: &Artifact) -> Option<PathBuf> {
    let programs = compiled_programs(artifact);
    if let Some(program) = artifact.executable.as_deref() {
        let linked: Vec<&PathBuf> = programs
            .iter()
            .filter(|path| is_same_file(program, path).unwrap_or(false))
            .collect();
        if !linked.is_empty() {
            return common_dep_info(&linked);
        }
    }
    let mut produced: Vec<&PathBuf> = artifact
        .filenames
        .iter()
        .chain(artifact.executable.iter())
        .collect();
    // Stable: the files in the compiler's output folder first.
    produced.sort_by_key(|file| !in_compiler_dir(file));
    for file in &produced {
        let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
            continue;
        };
        let name = name.to_string_lossy();
        let stem = name.split('.').next().unwrap_or_default();
        let stems = [Some(stem), stem.strip_prefix("lib")];
        for stem in stems.into_iter().flatten() {
            let candidate = dir.join(format!("{stem}.d"));
            if !stem.is_empty() && candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let prefix = format!("{}-", artifact.name.replace('-', "_"));
    let dirs: BTreeSet<&Path> = produced.iter().filter_map(|file| file.parent()).collect();
    for dir in dirs {
        // The shared `deps` folder: a lone file with another hash belongs to
        // another build.
        if dir.file_name().is_some_and(|name| name == "deps") {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let found: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().is_some_and(|ext| ext == "d")
                    && path
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
            })
            .collect();
        if let [only] = found.as_slice() {
            return Some(only.clone());
        }
    }
    let content = fs::read(artifact.executable.as_deref()?).ok()?;
    let copies: Vec<&PathBuf> = programs
        .iter()
        .filter(|path| fs::read(path).is_ok_and(|other| other == content))
        .collect();
    common_dep_info(&copies)
}

/// True for a file in a folder the compiler writes to: `<profile>/deps` or,
/// since cargo 1.100, `<profile>/build/<package>/<hash>/out`.
fn in_compiler_dir(file: &Path) -> bool {
    file.parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "deps" || name == "out")
}

/// The programs in the compiler's output folders that can be the program
/// `artifact` reports, judged by their size. Cargo compiles
/// `<profile>/deps/<crate>-<hash>[.exe]` or, since 1.100,
/// `<profile>/build/<package>/<hash>/out/<crate>[.exe]` with the `.d` file
/// beside it, and links (or copies) it to `<profile>/<name>[.exe]`, the path
/// it reports. The programs of other features and older builds stay there, so
/// only the file itself tells which one was reported. Empty for anything but a
/// program.
fn compiled_programs(artifact: &Artifact) -> Vec<PathBuf> {
    if !artifact.kinds.iter().any(|kind| kind == "bin") {
        return Vec::new();
    }
    let Some(program) = artifact.executable.as_deref() else {
        return Vec::new();
    };
    let (Some(profile), Ok(meta)) = (program.parent(), fs::metadata(program)) else {
        return Vec::new();
    };
    let mut dirs = vec![profile.join("deps")];
    if let Some(package) = package_name(&artifact.package_id)
        && let Ok(builds) = fs::read_dir(profile.join("build").join(package))
    {
        dirs.extend(
            builds
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("out")),
        );
    }
    dirs.iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            // The `.pdb` and `.d` files are no programs.
            path.extension() == program.extension()
                && fs::metadata(path)
                    .is_ok_and(|other| other.is_file() && other.len() == meta.len())
        })
        .collect()
}

/// The dep-info file beside one of `programs`; `None` when there is none, one
/// cannot be read or they list different inputs.
fn common_dep_info(programs: &[&PathBuf]) -> Option<PathBuf> {
    let mut found: Option<(PathBuf, Vec<String>)> = None;
    for path in programs {
        let dep_info = path.with_extension("d");
        let files = parse_dep_info(&fs::read_to_string(&dep_info).ok()?);
        match &found {
            Some((_, first)) if *first != files => return None,
            Some(_) => {}
            None => found = Some((dep_info, files)),
        }
    }
    found.map(|(dep_info, _)| dep_info)
}

/// The package name in a cargo package id: `<url>#<name>@<version>`, or
/// `<url>/<name>#<version>` when the folder has the package's name.
fn package_name(package_id: &str) -> Option<&str> {
    let (url, fragment) = package_id.rsplit_once('#')?;
    let name = match fragment.split_once('@') {
        Some((name, _)) => name,
        None => url.trim_end_matches('/').rsplit('/').next()?,
    };
    (!name.is_empty()).then_some(name)
}

/// True when both paths name one file on disk (hard links of each other).
#[cfg(windows)]
fn is_same_file(a: &Path, b: &Path) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };

    fn id(file: &fs::File) -> io::Result<(u64, [u8; 16])> {
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the handle belongs to the open `file`, and the buffer is a
        // FILE_ID_INFO of the size passed with it.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((info.VolumeSerialNumber, info.FileId.Identifier))
    }

    // Both files stay open while their ids are compared.
    let (a, b) = (fs::File::open(a)?, fs::File::open(b)?);
    Ok(id(&a)? == id(&b)?)
}

/// True when both paths name one file on disk (hard links of each other).
#[cfg(unix)]
fn is_same_file(a: &Path, b: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (fs::metadata(a)?, fs::metadata(b)?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// Reads the dep-info file `path` and returns every file it lists, made
/// absolute: a relative path is joined to the first of `bases` where it
/// exists, else to the first base.
pub fn read_dep_info(path: &Path, bases: &[&Path]) -> io::Result<BTreeSet<PathBuf>> {
    let text = fs::read_to_string(path)?;
    Ok(parse_dep_info(&text)
        .into_iter()
        .map(|dep| {
            let dep = PathBuf::from(dep);
            if dep.is_absolute() {
                return dep;
            }
            bases
                .iter()
                .map(|base| base.join(&dep))
                .find(|joined| joined.exists())
                .or_else(|| bases.first().map(|base| base.join(&dep)))
                .unwrap_or(dep)
        })
        .collect())
}

/// The files a Makefile-style dep-info text (rustc's `--emit=dep-info`, or
/// cargo's) lists: the prerequisites of every rule, in order, each once.
/// A rule is `<target>: <file> <file> ...` (a Windows target holds a drive
/// colon, so the separator is `: `); a line that ends with `:` is a file's
/// empty rule; `#` lines (`# env-dep:`) are comments; `\ ` is an escaped
/// space.
pub fn parse_dep_info(text: &str) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') || line.ends_with(':') {
            continue;
        }
        let Some((_, prerequisites)) = line.split_once(": ") else {
            continue;
        };
        for file in split_escaped(prerequisites) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    files
}

/// Splits `text` at whitespace that is not escaped with `\`.
fn split_escaped(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&' ') {
            word.push(' ');
            chars.next();
        } else if ch.is_whitespace() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Formats one `PHASE-STEP` line in the T-162 format.
pub fn format_step_line(result: &UnitResult) -> String {
    let status = if result.passed { "ok" } else { "failed" };
    let seconds = if result.seconds.is_finite() && result.seconds >= 0.0 {
        result.seconds
    } else {
        0.0
    };
    format!("PHASE-STEP {} {status} {seconds:.3}", result.id)
}

fn project_cwd(root: &Path, project: &Project) -> PathBuf {
    if project.dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(&project.dir)
    }
}

#[derive(Default)]
struct PackageTargets {
    lib: bool,
    tests: BTreeSet<String>,
    bins: BTreeSet<String>,
    examples: BTreeSet<String>,
    benches: BTreeSet<String>,
}

impl PackageTargets {
    fn is_empty(&self) -> bool {
        !self.lib
            && self.tests.is_empty()
            && self.bins.is_empty()
            && self.examples.is_empty()
            && self.benches.is_empty()
    }

    /// The package and target flags of `cargo test --no-run` for `pkg`.
    fn args(&self, pkg: &str) -> Vec<String> {
        let mut args = Vec::new();
        push_pkg(&mut args, pkg);
        if self.lib {
            args.push("--lib".to_string());
        }
        for test_name in &self.tests {
            args.push("--test".to_string());
            args.push(test_name.clone());
        }
        for bin_name in &self.bins {
            args.push("--bin".to_string());
            args.push(bin_name.clone());
        }
        for example_name in &self.examples {
            args.push("--example".to_string());
            args.push(example_name.clone());
        }
        for bench_name in &self.benches {
            args.push("--bench".to_string());
            args.push(bench_name.clone());
        }
        args
    }
}

/// The selected non-doc targets of `units` per package; packages without
/// one are left out.
fn group_targets(units: &[&TestUnit]) -> BTreeMap<String, PackageTargets> {
    let mut by_pkg: BTreeMap<String, PackageTargets> = BTreeMap::new();
    for unit in units {
        let entry = by_pkg.entry(unit.run.package.clone()).or_default();
        match unit.run.kind.as_str() {
            "lib" => entry.lib = true,
            "test" if !unit.run.target.is_empty() => {
                entry.tests.insert(unit.run.target.clone());
            }
            "bin" if !unit.run.target.is_empty() => {
                entry.bins.insert(unit.run.target.clone());
            }
            "example" if !unit.run.target.is_empty() => {
                entry.examples.insert(unit.run.target.clone());
            }
            "bench" if !unit.run.target.is_empty() => {
                entry.benches.insert(unit.run.target.clone());
            }
            // `--doc` cannot be combined with `--no-run` in Cargo; doc units
            // compile when `cargo test --doc` runs.
            _ => {}
        }
    }
    by_pkg.retain(|_, targets| !targets.is_empty());
    by_pkg
}

/// Builds all selected non-doc targets once per package using `cargo test --no-run`.
///
/// Returns a map of `package_name -> build_seconds` for any package whose build
/// failed. A build failure causes every selected unit of that package to fail.
fn build_selected_targets(
    cwd: &Path,
    units: &[&TestUnit],
    rust_args: &[String],
    echo: Echo,
) -> Result<BTreeMap<String, f64>, PhaseError> {
    let mut failed_packages = BTreeMap::new();
    for (pkg, targets) in group_targets(units) {
        let mut args = cargo_test(rust_args);
        args.push("--no-run".to_string());
        args.extend(targets.args(&pkg));

        let started = Instant::now();
        let outcome = run_cargo(cwd, &args, echo)?;
        if !outcome.success {
            failed_packages.insert(pkg, started.elapsed().as_secs_f64());
        }
    }

    Ok(failed_packages)
}

fn run_unit(
    cwd: &Path,
    project: &Project,
    unit: &TestUnit,
    rust_args: &[String],
    lib_test_cache: &mut BTreeMap<String, LibTests>,
    echo: Echo,
) -> Result<UnitResult, PhaseError> {
    let started = Instant::now();

    let passed = match unit.run.kind.as_str() {
        kind @ ("test" | "bin" | "example" | "bench") => {
            let mut args = cargo_test(rust_args);
            push_pkg(&mut args, &unit.run.package);
            args.push(format!("--{kind}"));
            args.push(unit.run.target.clone());
            args.extend(unit.run.args.iter().cloned());
            run_cargo(cwd, &args, echo)?.success
        }
        "doc" => {
            let mut args = cargo_test(rust_args);
            push_pkg(&mut args, &unit.run.package);
            args.push("--doc".to_string());
            args.extend(unit.run.args.iter().cloned());
            run_cargo(cwd, &args, echo)?.success
        }
        "lib" => run_lib_unit(cwd, project, unit, rust_args, lib_test_cache, echo)?,
        other => {
            return Err(PhaseError::invalid_args(format!(
                "unsupported Rust test unit kind `{other}` for `{}`",
                unit.id
            )));
        }
    };

    Ok(UnitResult {
        id: unit.id.clone(),
        passed,
        seconds: started.elapsed().as_secs_f64(),
    })
}

fn run_lib_unit(
    cwd: &Path,
    project: &Project,
    unit: &TestUnit,
    rust_args: &[String],
    lib_test_cache: &mut BTreeMap<String, LibTests>,
    echo: Echo,
) -> Result<bool, PhaseError> {
    let tests = if let Some(cached) = lib_test_cache.get(&unit.run.package) {
        cached
    } else {
        let mut list_args = cargo_test(rust_args);
        push_pkg(&mut list_args, &unit.run.package);
        list_args.extend([
            "--lib".to_string(),
            "--".to_string(),
            "--list".to_string(),
            "--format".to_string(),
            "terse".to_string(),
        ]);
        let list_out = run_cargo(cwd, &list_args, Echo::Silent)?;
        if !list_out.success {
            // Surface the failure output when echoing is enabled.
            echo_bytes(echo, &list_out.stdout, false);
            echo_bytes(echo, &list_out.stderr, true);
            return Ok(false);
        }
        let all = parse_test_list(&list_out.stdout);
        lib_test_cache
            .entry(unit.run.package.clone())
            .or_insert(LibTests::of_package(all, project, &unit.run.package))
    };

    if tests.of(&unit.run.target).is_empty() {
        return Ok(true);
    }

    let mut args = cargo_test(rust_args);
    push_pkg(&mut args, &unit.run.package);
    args.push("--lib".to_string());
    args.push("--".to_string());
    args.extend(tests.filter_args(&unit.run.target));
    args.extend(unit.run.args.iter().cloned());

    Ok(run_cargo(cwd, &args, echo)?.success)
}

/// The start of every `cargo test` call: `test` and the configured options.
fn cargo_test(rust_args: &[String]) -> Vec<String> {
    let mut args = vec!["test".to_string()];
    args.extend(rust_args.iter().cloned());
    args
}

fn push_pkg(args: &mut Vec<String>, package: &str) {
    if !package.is_empty() {
        args.push("-p".to_string());
        args.push(package.to_string());
    }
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

fn echo_bytes(echo: Echo, text: &str, is_stderr: bool) {
    if text.is_empty() {
        return;
    }
    match (echo, is_stderr) {
        (Echo::Silent, _) => {}
        (Echo::Split, false) => {
            let mut out = io::stdout().lock();
            let _ = out.write_all(text.as_bytes());
            let _ = out.flush();
        }
        (Echo::Split, true) | (Echo::Stderr, _) => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(text.as_bytes());
            let _ = err.flush();
        }
    }
}

struct CargoOutcome {
    success: bool,
    stdout: String,
    stderr: String,
}

fn run_cargo(cwd: &Path, args: &[String], echo: Echo) -> Result<CargoOutcome, PhaseError> {
    let (out_sink, err_sink) = match echo {
        Echo::Silent => (Sink::None, Sink::None),
        Echo::Split => (Sink::Stdout, Sink::Stderr),
        Echo::Stderr => (Sink::Stderr, Sink::Stderr),
    };
    run_test_program(Path::new("cargo"), cwd, args, out_sink, err_sink)
}

/// Like [`run_program`], but strips session, terminal and agent variables so a
/// test build, test binary or test listing cannot see variables left out of
/// the environment digest (DEC-044).
fn run_test_program(
    program: &Path,
    cwd: &Path,
    args: &[String],
    out_sink: Sink,
    err_sink: Sink,
) -> Result<CargoOutcome, PhaseError> {
    run_program_with_env(program, cwd, args, out_sink, err_sink, true)
}

/// Runs `program` with `args` in `cwd`, copying its stdout and stderr to the
/// sinks while capturing both.
fn run_program(
    program: &Path,
    cwd: &Path,
    args: &[String],
    out_sink: Sink,
    err_sink: Sink,
) -> Result<CargoOutcome, PhaseError> {
    run_program_with_env(program, cwd, args, out_sink, err_sink, false)
}

fn run_program_with_env(
    program: &Path,
    cwd: &Path,
    args: &[String],
    out_sink: Sink,
    err_sink: Sink,
    strip_session: bool,
) -> Result<CargoOutcome, PhaseError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if strip_session {
        trace::strip_session_env(&mut cmd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() != io::ErrorKind::NotFound {
            PhaseError::from(err)
        } else if program == Path::new("cargo") {
            PhaseError::prereq_missing("cargo is not installed or not on PATH")
                .with_hint("install Rust so `cargo` runs in a terminal")
        } else {
            PhaseError::command_failed(format!("{} was not found", program.display()))
        }
    })?;

    let stdout_reader = child.stdout.take().map(|pipe| pump(pipe, out_sink));
    let stderr_reader = child.stderr.take().map(|pipe| pump(pipe, err_sink));

    let status = child.wait().map_err(PhaseError::from)?;
    let stdout = collect(stdout_reader, "stdout")?;
    let stderr = collect(stderr_reader, "stderr")?;

    Ok(CargoOutcome {
        success: status.success(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

#[derive(Debug, Clone, Copy)]
enum Sink {
    None,
    Stdout,
    Stderr,
}

impl Sink {
    fn write(self, bytes: &[u8]) {
        let _ = match self {
            Self::None => Ok(()),
            Self::Stdout => {
                let mut out = io::stdout().lock();
                out.write_all(bytes).and_then(|()| out.flush())
            }
            Self::Stderr => {
                let mut err = io::stderr().lock();
                err.write_all(bytes).and_then(|()| err.flush())
            }
        };
    }
}

fn pump<R: Read + Send + 'static>(mut source: R, sink: Sink) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut captured = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match source.read(&mut chunk) {
                Ok(0) => return Ok(captured),
                Ok(read) => {
                    let bytes = chunk.get(..read).unwrap_or_default();
                    sink.write(bytes);
                    captured.extend_from_slice(bytes);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
    })
}

fn collect(
    reader: Option<JoinHandle<io::Result<Vec<u8>>>>,
    stream: &str,
) -> Result<Vec<u8>, PhaseError> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    match reader.join() {
        Ok(result) => result.map_err(PhaseError::from),
        Err(_) => Err(PhaseError::command_failed(format!(
            "reading the {stream} of a test process failed unexpectedly"
        ))),
    }
}
