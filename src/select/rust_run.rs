//! Rust test runner for `phase test-changed` (T-181, T-205).
//!
//! Untraced ([`StackRunner::run`]): builds the selected Cargo targets once
//! with `cargo test --no-run`, then runs each selected [`TestUnit`]
//! individually through `cargo test` and prints a `PHASE-STEP` line (T-162
//! format) after each unit.
//!
//! Traced (M25, T-205): [`RustBuild::build`] builds the selected targets once,
//! untraced, with `cargo test --no-run` and reads every test executable from the
//! `compiler-artifact` messages. In a workspace one call builds the targets of
//! all packages (T-457, [`workspace_build_args`]).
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
//!
//! Two kinds of inputs stand in no dep-info file (T-399). What a build script
//! reads: cargo reports each script it ran, also in a build that had nothing to
//! do, and [`script_inputs`] takes the paths from what the script printed. And
//! the files cargo reads its settings from ([`cargo_config`]). Without them a
//! change that alters the test programs would select no test, because the
//! programs on disk are still the old ones when the tests are chosen.
//!
//! What a cargo call reported is filtered before it counts for a package (T-456):
//! [`BuildReport::of_package`] keeps the package's own test programs and what the
//! crates it uses made ([`PackageGraph`]), so that one call can build several
//! packages without giving each of them the inputs of all.
//!
//! What cargo builds is judged by its sources, never by its content (T-376,
//! DEC-086): after `cargo clean` and in a new worktree it is missing, although a
//! build of the same sources would make the same files. [`CargoOutputs`] knows
//! what cargo reported in the builds of a run. A test that opened one of these
//! files gets the inputs of its build instead, and the folders that cargo made
//! are no inputs. Everything else in a target folder counts by content, such as a
//! test's own data and a program that cargo did not report.
//!
//! A program that is still the same (T-403, DEC-090): every test program holds the
//! library, so a changed source selects nearly all of them, but most programs come
//! out of the build as they were. [`CargoOutputs::program_pass`] notes which program
//! passed and what it observed while it ran, and [`CargoOutputs::still_same`] tells
//! after a build whether the unit would run the same again.
//!
//! A test program that phase starts itself runs as under `cargo test` (T-388):
//! through the runner of cargo's settings, with the variables of their `[env]`
//! table ([`CargoSettings`]) and with the folders of the build in front of the
//! library search path.
//!
//! Doc tests (T-357, DEC-082): `cargo test --doc` cannot be traced as one
//! unit. A run says how many doc tests it ran ([`RunFindings::doc_tests`]), and
//! [`doc_inputs`] gives the inputs of a doc unit that ran none, or says why it
//! has to run every time. The selected doc units of a workspace run in one cargo
//! call ([`workspace_doc_args`], T-481), and [`doc_results`] reads the result of
//! each from its output.

use std::cell::{OnceCell, RefCell};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::ops::Range;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::PhaseError;
use crate::git;
use crate::runner::Echo;
use crate::select::engine::ignoring_entry;
use crate::select::rust::{cargo_options, metadata_args};
use crate::select::rust_doc_call::{DocLibrary, DocResult, doc_results, has_same_crate_name};
use crate::select::store::{Observations, ProgramPass};
use crate::select::trace::{self, Normalizer, Observation, TraceLog};
use crate::select::{
    Deps, FileUniverse, Project, Stack, StackRunner, TestUnit, UnitCommand, UnitResult, in_dir,
};

/// The longest list of exact lib test names (in bytes, with separators) a
/// lib unit passes on its command line; [`LibTests::filter_args`] replaces a
/// longer list, so the command stays below the 8191-character limit of
/// `cmd.exe`.
pub const MAX_EXACT_FILTER_LEN: usize = 6000;

/// The longest `cargo` command line (in bytes, with separators) that
/// [`workspace_build_args`] makes. Windows starts no command with more than
/// 32767 characters.
pub const MAX_BUILD_COMMAND_LEN: usize = 30_000;

/// The tag file cargo writes into every target folder.
const CACHEDIR_TAG: &str = "CACHEDIR.TAG";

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
        // The files git lists only matter for the inputs, which nobody asks for.
        let universe = FileUniverse::default();
        let build = RustBuild::build(
            root,
            project,
            &[unit],
            &universe,
            &self.rust_args,
            Echo::Silent,
        )?;
        Ok(build.unit_command(unit))
    }
}

impl RustRunner {
    /// [`StackRunner::run`], with what the run learned about its lib and doc
    /// units.
    pub fn run_with_findings(
        &self,
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        echo: Echo,
    ) -> Result<(Vec<UnitResult>, RunFindings), PhaseError> {
        let mut findings = RunFindings::default();
        if units.is_empty() {
            return Ok((Vec::new(), findings));
        }

        let cwd = project_cwd(root, project);

        // Step 1: Build selected non-doc targets once per package with `--no-run`.
        let failed_packages = build_selected_targets(&cwd, project, units, &self.rust_args, echo)?;

        // Cache `--lib -- --list --format terse` output per package so multiple
        // lib module units in the same package only list tests once.
        let mut lib_test_cache: BTreeMap<String, LibTests> = BTreeMap::new();

        // Step 2: Run the doc units of a workspace in one call.
        let docs: Vec<&TestUnit> = units
            .iter()
            .copied()
            .filter(|unit| unit.run.kind == "doc")
            .filter(|unit| !failed_packages.contains_key(&unit.run.package))
            .collect();
        let doc_results = run_doc_units(&cwd, &docs, &self.rust_args, echo)?;

        // Step 3: Run each other selected unit and report every result.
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
            if let Some((found, seconds)) = doc_results.get(&unit.id) {
                findings.doc_tests.insert(unit.id.clone(), found.doc_tests);
                let result = UnitResult {
                    id: unit.id.clone(),
                    passed: found.passed,
                    seconds: *seconds,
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
                &mut findings,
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
    /// Every source and manifest file the executable was compiled from, what
    /// the build scripts read and cargo's settings files.
    pub files: BTreeSet<PathBuf>,
    /// Every folder a build script reads: a new file in it is a change.
    pub folders: BTreeSet<PathBuf>,
    /// Paths that a build script or cargo looks for and that do not exist.
    pub absent: BTreeSet<PathBuf>,
    /// The folders of the build in front of the library search path, see
    /// [`library_dirs`].
    pub library_dirs: Vec<PathBuf>,
    /// The output folders of the build scripts (`OUT_DIR`).
    pub out_dirs: BTreeSet<PathBuf>,
    /// Why the inputs are incomplete (a dep-info file or the output of a build
    /// script that could not be found or read); `None` when they are complete.
    pub untraceable: Option<String>,
}

impl UnitInputs {
    /// True when there is no executable, no path and no untraceable reason.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn add(&mut self, inputs: &BuildInputs) {
        self.files.extend(inputs.files.iter().cloned());
        self.folders.extend(inputs.folders.iter().cloned());
        self.absent.extend(inputs.absent.iter().cloned());
        self.untraceable = join_reasons(self.untraceable.take(), inputs.untraceable.clone());
    }
}

/// Inputs of a build that no dep-info file lists (T-399): what build scripts
/// read ([`script_inputs`]) or cargo's settings ([`cargo_config`]). The paths
/// are absolute OS paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildInputs {
    pub files: BTreeSet<PathBuf>,
    /// Folders whose entries count.
    pub folders: BTreeSet<PathBuf>,
    /// Paths that do not exist.
    pub absent: BTreeSet<PathBuf>,
    /// Why more inputs may exist; `None` when these are all.
    pub untraceable: Option<String>,
}

impl BuildInputs {
    fn add(&mut self, other: &BuildInputs) {
        self.files.extend(other.files.iter().cloned());
        self.folders.extend(other.folders.iter().cloned());
        self.absent.extend(other.absent.iter().cloned());
        self.untraceable = join_reasons(self.untraceable.take(), other.untraceable.clone());
    }

    /// These inputs as a trace would have observed them; `None` when more may
    /// exist.
    fn observed(&self, normalizer: &Normalizer) -> Option<ObservedInputs> {
        let raw = |paths: &BTreeSet<PathBuf>| -> BTreeSet<String> {
            let paths = paths.iter();
            paths
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        };
        let missing = TraceLog {
            absent: raw(&self.absent),
            ..TraceLog::default()
        };
        let all = TraceLog {
            opened: raw(&self.files),
            listed: raw(&self.folders),
            untraceable: self.untraceable.clone(),
            ..missing.clone()
        };
        let all = normalizer.normalize(&all);
        all.untraceable.is_none().then(|| ObservedInputs {
            missing: normalizer.normalize(&missing).observations,
            all: all.observations,
        })
    }
}

/// [`BuildInputs`] as observations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ObservedInputs {
    all: BTreeSet<Observation>,
    /// Those of `all` that say that a path did not exist for the build.
    missing: BTreeSet<Observation>,
}

/// What the compiler made of one crate in a build.
#[derive(Debug, Clone)]
struct CrateOutput {
    /// The files cargo reported, and the compiler's dep-info file.
    files: Vec<PathBuf>,
    /// The sources of a test program. Those of every other crate are in
    /// [`PackageBuild::shared`].
    sources: BTreeSet<PathBuf>,
    /// False when `sources` is incomplete.
    is_known: bool,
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
    /// The package id of the test's package, as in [`Artifact::package_id`].
    pub package_id: String,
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
    /// What the build scripts behind the test executables read. Every
    /// executable of the package shares it.
    scripts: BuildInputs,
    /// The variables each build script set for its package, by package id,
    /// see [`script_env`].
    script_env: BTreeMap<String, Vec<(OsString, OsString)>>,
    /// The tests of the lib executable by unit, or why listing them failed;
    /// `None` when no lib unit was built.
    lib_tests: Option<Result<LibTests, String>>,
    /// The programs built with the tests, by package `Cargo.toml` and target
    /// name (as in `Cargo.toml`).
    programs: BTreeMap<PathBuf, BTreeMap<String, PathBuf>>,
    /// The folders of the build that `cargo test` puts in front of the library
    /// search path, see [`library_dirs`].
    library_dirs: Vec<PathBuf>,
    /// Every crate cargo reported, also those of a registry.
    outputs: Vec<CrateOutput>,
    /// The folders the build scripts write to (`OUT_DIR`).
    out_dirs: BTreeSet<PathBuf>,
}

/// The test executables of the selected units of one project, built once,
/// untraced (M25, T-205).
#[derive(Debug, Clone)]
pub struct RustBuild {
    packages: BTreeMap<String, PackageBuild>,
    /// The run-time variables of every package, by its `Cargo.toml`.
    env: BTreeMap<PathBuf, Vec<(OsString, OsString)>>,
    /// The files cargo reads its settings from.
    config: BuildInputs,
    /// The program and arguments cargo starts a test program with, empty for
    /// none; or why they are not known.
    runner: Result<Vec<String>, String>,
    /// The variables of the `[env]` table that a test program gets.
    config_env: Vec<(OsString, OsString)>,
    /// The library folder of the toolchain for the target of the build.
    toolchain_libs: Option<PathBuf>,
    /// The folders cargo builds in: the target folder, and the build folder when
    /// the settings name another one.
    target_dirs: BTreeSet<PathBuf>,
    /// The files that say which toolchain built, see [`toolchain_inputs`].
    toolchain: BuildInputs,
}

impl Default for RustBuild {
    fn default() -> Self {
        Self {
            packages: BTreeMap::new(),
            env: BTreeMap::new(),
            config: BuildInputs::default(),
            runner: Ok(Vec::new()),
            config_env: Vec::new(),
            toolchain_libs: None,
            target_dirs: BTreeSet::new(),
            toolchain: BuildInputs::default(),
        }
    }
}

impl RustBuild {
    /// Builds the selected non-doc targets of `units` (all from `project`) and
    /// reads every test executable, every dep-info file and what every build
    /// script printed. A workspace with several packages is built in one call
    /// ([`workspace_build_args`]). A package is built in a call of its own (the
    /// package and target flags of [`StackRunner::run`]) when it is the only one
    /// of the project, when `cargo metadata` does not describe every selected
    /// package, or when the one call gave it no program and no compiler error
    /// says why.
    ///
    /// Compiler errors are printed to stderr as `echo` says; a failed build fails
    /// every selected unit of its package ([`RustBuild::failed`]). `universe`
    /// holds the files git lists in the repository at `root`, `rust_args` are the
    /// cargo options of `[test_select] rust_args`.
    pub fn build(
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        universe: &FileUniverse,
        rust_args: &[String],
        echo: Echo,
    ) -> Result<Self, PhaseError> {
        let cwd = project_cwd(root, project);
        let mut build = Self::default();
        let selected = group_targets(units);
        let mut metadata = None;
        if !selected.is_empty() {
            metadata = cargo_metadata(&cwd, rust_args).ok();
        }
        let mut graph = metadata
            .as_ref()
            .map(PackageGraph::read)
            .unwrap_or_default();
        // The packages to build in a call of their own.
        let mut alone: Vec<&str> = selected.keys().map(String::as_str).collect();
        // Without the packages behind each selected one, the programs and inputs
        // of several could not be told apart.
        let is_described = |pkg: &&str| {
            let closure = graph.member(pkg).and_then(|id| graph.closure(id));
            closure.is_some()
        };
        if graph.members.len() > 1 && !alone.is_empty() && alone.iter().all(is_described) {
            let count = match alone.len() {
                1 => "1 package".to_string(),
                count => format!("{count} packages"),
            };
            let line = format!("Building the Rust tests of {count} in one call...\n");
            echo_bytes(echo, &line, true);
            let args = workspace_build_args(units, rust_args);
            let started = Instant::now();
            let outcome = run_test_program(
                Path::new("cargo"),
                &cwd,
                &args,
                diagnostics_sink(echo),
                stderr_sink(echo),
            )?;
            let seconds = started.elapsed().as_secs_f64();
            let report = BuildReport::read(&outcome.stdout);
            let broken = packages_with_errors(&outcome.stdout);
            alone.clear();
            for (pkg, targets) in &selected {
                build.add_package(root, project, universe, pkg, &report, &graph);
                let is_complete = build.packages.get(pkg).is_some_and(|package| {
                    let mut keys = targets.keys();
                    keys.all(|key| package.binaries.contains_key(&key))
                });
                if is_complete {
                    continue;
                }
                let closure = graph.member(pkg).and_then(|id| graph.closure(id));
                let has_error =
                    closure.is_some_and(|ids| ids.iter().any(|id| broken.contains(*id)));
                if has_error {
                    let failed = PackageBuild::failed_after(seconds);
                    build.packages.insert(pkg.clone(), failed);
                } else {
                    alone.push(pkg);
                }
            }
        }
        for (pkg, targets) in &selected {
            if !alone.contains(&pkg.as_str()) {
                continue;
            }
            let mut args = cargo_test(rust_args);
            args.push("--no-run".to_string());
            args.push("--message-format=json-render-diagnostics".to_string());
            args.extend(targets.args(project, pkg));
            let started = Instant::now();
            let outcome = run_test_program(
                Path::new("cargo"),
                &cwd,
                &args,
                Sink::None,
                stderr_sink(echo),
            )?;
            if !outcome.success {
                let failed = PackageBuild::failed_after(started.elapsed().as_secs_f64());
                build.packages.insert(pkg.clone(), failed);
                continue;
            }
            // After a build that succeeded, cargo has written `Cargo.lock` and has
            // the packages at hand.
            if metadata.is_none()
                && let Ok(found) = cargo_metadata(&cwd, rust_args)
            {
                graph = PackageGraph::read(&found);
                metadata = Some(found);
            }
            let report = BuildReport::read(&outcome.stdout);
            build.add_package(root, project, universe, pkg, &report, &graph);
        }
        build.config = cargo_config(&cwd, rust_args);
        if build.packages.values().any(|pkg| !pkg.binaries.is_empty()) {
            let metadata = match metadata {
                Some(metadata) => metadata,
                None => members_metadata(&cwd, rust_args)?,
            };
            build.read_run_settings(&cwd, rust_args, &metadata);
            if let Err(reason) = &build.runner {
                let warning = format!(
                    "warning: {reason}; the Rust tests in {} run through `cargo test` without the tracer\n",
                    cwd.display()
                );
                echo_bytes(echo, &warning, true);
            }
        }
        for (pkg, _) in selected.iter().filter(|(_, targets)| targets.lib) {
            if build
                .packages
                .get(pkg)
                .is_none_or(|package| package.failed.is_some())
            {
                continue;
            }
            let listed = build.list_lib_tests(pkg);
            if let Some(package) = build.packages.get_mut(pkg) {
                package.lib_tests = Some(listed.map(|all| LibTests::of_package(all, project, pkg)));
            }
        }
        Ok(build)
    }

    /// Adds the package `package` of `project` from `report`, what cargo reported
    /// in a build of it, also together with other packages: only what belongs to
    /// it by `graph` counts, see [`BuildReport::of_package`].
    pub fn add_package(
        &mut self,
        root: &Path,
        project: &Project,
        universe: &FileUniverse,
        package: &str,
        report: &BuildReport,
        graph: &PackageGraph,
    ) {
        let BuildReport { artifacts, scripts } = report.of_package(graph, package);
        let native = scripts.iter().flat_map(|script| script.linked.clone());
        let native: BTreeSet<PathBuf> = native.collect();
        let runs: Vec<ScriptRun> = scripts.into_iter().map(|script| script.run).collect();
        let mut build = PackageBuild {
            scripts: script_inputs(root, universe, &artifacts, &runs),
            library_dirs: library_dirs(&artifacts, &native),
            script_env: script_env(&runs),
            out_dirs: runs.into_iter().map(|run| run.out_dir).collect(),
            ..PackageBuild::default()
        };
        build.collect(&project_cwd(root, project), &artifacts);
        self.packages.insert(package.to_string(), build);
    }

    /// Reads how `cargo test` starts a test program in `cwd`: its variables, its
    /// runner and the libraries of the toolchain. `metadata` is what `cargo
    /// metadata` prints about the workspace.
    fn read_run_settings(&mut self, cwd: &Path, rust_args: &[String], metadata: &Value) {
        let sysroot = rustc_output(cwd, &["--print", "sysroot"])
            .map(|output| PathBuf::from(output.trim()))
            .filter(|path| path.is_dir());
        let cargo = cargo_path(sysroot.as_deref());
        (self.env, self.target_dirs) = package_env(metadata, &cargo);
        self.toolchain = toolchain_inputs(cwd, sysroot.as_deref());

        let settings = CargoSettings::read(cwd, rust_args);
        // The build and the test programs do not see the session variables.
        let stripped = trace::current_session_env_names();
        self.config_env = settings.env(|name| {
            env::var_os(name).is_some() && !stripped.iter().any(|other| is_same_var(other, name))
        });

        let version = rustc_output(cwd, &["-vV"]).unwrap_or_default();
        let field = |name: &str| {
            let value = version.lines().find_map(|line| line.strip_prefix(name));
            value.map(|value| value.trim().to_string())
        };
        let host = field("host: ");
        if !gives_out_dir(&field("release: ").unwrap_or_default()) {
            for package in self.packages.values_mut() {
                for vars in package.script_env.values_mut() {
                    vars.retain(|(name, _)| name != "OUT_DIR");
                }
            }
        }
        let triples = settings.targets(rust_args, env::var("CARGO_BUILD_TARGET").ok().as_deref());
        let mut triples: Vec<String> = triples
            .into_iter()
            .filter_map(|target| match target.as_str() {
                "host-tuple" => host.clone(),
                // The file of a custom target.
                file if file.ends_with(".json") => {
                    let stem = Path::new(file).file_stem()?;
                    Some(stem.to_string_lossy().into_owned())
                }
                _ => Some(target),
            })
            .collect();
        triples.sort();
        triples.dedup();
        if triples.is_empty() {
            triples.extend(host);
        }
        self.runner = match triples.as_slice() {
            [triple] => {
                self.toolchain_libs =
                    sysroot.map(|dir| dir.join("lib/rustlib").join(triple).join("lib"));
                settings.runner(triple, env::var(runner_var(triple)).ok().as_deref())
            }
            [] => Err("rustc did not say which target it builds for".to_string()),
            _ => Err(format!(
                "cargo builds the tests for several targets ({})",
                triples.join(", ")
            )),
        };
    }

    /// Why cargo's runner for the test programs is not known; then every unit
    /// runs through `cargo test`. `None` when it is known or there is none.
    pub fn unknown_runner(&self) -> Option<&str> {
        self.runner.as_ref().err().map(String::as_str)
    }

    /// The variables `cargo test` sets for the test program `binary` of
    /// `package`, a unit of the kind `kind`, in the order cargo gives them: the
    /// library search path, the variables the build script of the package set
    /// (only its own, never a dependency's), then cargo's own variables, which
    /// win over a script variable with the same name. As in cargo, the `[env]`
    /// table comes last and does not replace a variable that is set already.
    fn run_env(
        &self,
        package: &PackageBuild,
        binary: &TestBinary,
        kind: &str,
    ) -> Vec<(OsString, OsString)> {
        let mut env = Vec::new();
        let mut dirs = package.library_dirs.clone();
        dirs.extend(self.toolchain_libs.clone());
        if let Some(path) = library_path(dirs, env::var_os(LIBRARY_PATH_VAR)) {
            env.push((LIBRARY_PATH_VAR.into(), path));
        }
        if let Some(vars) = package.script_env.get(&binary.package_id) {
            env.extend(vars.iter().cloned());
        }
        env.extend(self.env.get(&binary.manifest).cloned().unwrap_or_default());
        env.push((
            "CARGO_MANIFEST_DIR".into(),
            binary.package_dir.clone().into_os_string(),
        ));
        if matches!(kind, "test" | "bench") {
            for (name, program) in package.programs.get(&binary.manifest).into_iter().flatten() {
                env.push((
                    format!("CARGO_BIN_EXE_{name}").into(),
                    program.clone().into_os_string(),
                ));
            }
        }
        for (name, value) in &self.config_env {
            if !env.iter().any(|(other, _)| is_same_var(other, name)) {
                env.push((name.clone(), value.clone()));
            }
        }
        env
    }

    /// The test names of the lib executable of the package `pkg` (`--list
    /// --format terse`), or why they could not be listed.
    fn list_lib_tests(&self, pkg: &str) -> Result<Vec<String>, String> {
        let runner = self.runner.as_ref().map_err(Clone::clone)?;
        let key = ("lib".to_string(), String::new());
        let (package, binary) = self
            .packages
            .get(pkg)
            .and_then(|package| Some((package, package.binaries.get(&key)?)))
            .ok_or_else(|| "the build reported no lib test executable".to_string())?;
        let executable = binary.executable.to_string_lossy().into_owned();
        let mut words = runner.iter().cloned().chain([executable]);
        let program = PathBuf::from(words.next().unwrap_or_default());
        let args: Vec<String> = words
            .chain(["--list", "--format", "terse"].map(str::to_string))
            .collect();
        let failed = |why: &str| {
            format!(
                "listing the tests of {} failed: {why}",
                binary.executable.display()
            )
        };
        let env = self.run_env(package, binary, "lib");
        let outcome = run_program_with_env(
            &program,
            &binary.package_dir,
            &args,
            Sink::None,
            Sink::None,
            true,
            &env,
        )
        .map_err(|error| failed(&error.to_string()))?;
        if !outcome.success {
            return Err(failed(outcome.stderr.trim()));
        }
        Ok(parse_test_list(&outcome.stdout))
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
    /// package folder, or through the runner of cargo's settings. Its
    /// environment holds the library search path, the variables its build
    /// script set, `CARGO`, `CARGO_MANIFEST_DIR`, `CARGO_MANIFEST_PATH` and the
    /// `CARGO_PKG_*` variables as `cargo test` sets them, the variables of
    /// cargo's `[env]` table, and for an
    /// integration test or bench `CARGO_BIN_EXE_<name>` of every program of the
    /// package. A lib unit runs only its own tests
    /// (see [`LibTests::filter_args`]); the unit's own `args` follow. `None`
    /// for a doc unit, a failed build, a missing executable, a runner that is
    /// not known ([`RustBuild::unknown_runner`]) or a lib executable whose
    /// tests could not be listed: such a unit runs through
    /// [`StackRunner::run`].
    pub fn unit_command(&self, unit: &TestUnit) -> Option<UnitCommand> {
        let package = self.packages.get(&unit.run.package)?;
        if package.failed.is_some() {
            return None;
        }
        let runner = self.runner.as_ref().ok()?;
        let binary = package.binaries.get(&unit_key(unit)?)?;
        let mut args = Vec::new();
        if unit.run.kind == "lib" {
            let Some(Ok(tests)) = &package.lib_tests else {
                return None;
            };
            args = tests.filter_args(&unit.run.target);
        }
        args.extend(unit.run.args.iter().cloned());
        Some(UnitCommand {
            command: direct_command(runner, binary, &args),
            cwd: binary.package_dir.clone(),
            report: None,
            env: self.run_env(package, binary, &unit.run.kind),
        })
    }

    /// What the build shows about the lib units among `units`; nothing about a
    /// unit whose library failed to build or to list its tests.
    pub fn lib_findings(&self, units: &[&TestUnit]) -> RunFindings {
        let mut findings = RunFindings::default();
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
    /// dep-info lists, the inputs its package's test executables share (with
    /// what the build scripts read), its package's `Cargo.toml` and cargo's
    /// settings. Untraceable when the unit has no executable or some of its
    /// inputs are unknown.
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
        let mut inputs = UnitInputs {
            executable: Some(binary.executable.clone()),
            files,
            library_dirs: package.library_dirs.clone(),
            out_dirs: package.out_dirs.clone(),
            untraceable: join_reasons(binary.untraceable.clone(), package.untraceable.clone()),
            ..UnitInputs::default()
        };
        inputs.add(&package.scripts);
        inputs.add(&self.config);
        inputs
    }
}

impl PackageBuild {
    /// A package whose build failed after `seconds`.
    fn failed_after(seconds: f64) -> Self {
        Self {
            failed: Some(seconds),
            ..Self::default()
        }
    }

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
                self.outputs.push(CrateOutput {
                    files: artifact.files().cloned().chain(dep_info.clone()).collect(),
                    sources: sources.clone(),
                    is_known: untraceable.is_none(),
                });
                self.binaries.entry(key).or_insert(TestBinary {
                    executable: executable.clone(),
                    package_dir,
                    manifest: artifact.manifest_path.clone(),
                    package_id: artifact.package_id.clone(),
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
                let dep_info = find_dep_info(artifact);
                self.add_output(artifact, dep_info.clone());
                let found = dep_info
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
            } else {
                self.add_output(artifact, None);
            }
        }
    }

    /// Notes the files of a crate that is no test program. Its sources are in
    /// `shared`, or fixed by `Cargo.lock`.
    fn add_output(&mut self, artifact: &Artifact, dep_info: Option<PathBuf>) {
        self.outputs.push(CrateOutput {
            files: artifact.files().cloned().chain(dep_info).collect(),
            sources: BTreeSet::new(),
            is_known: true,
        });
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

/// What a run learned about the lib units (T-352) and doc units (T-357) it ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunFindings {
    /// The rest units that ran tests which lie in a module, with the names of
    /// those tests.
    pub rest: Vec<(String, Vec<String>)>,
    /// The ids of the module units that no test belongs to.
    pub unmatched: Vec<String>,
    /// How many doc tests each doc unit ran, by unit id; a unit whose output
    /// does not say it is left out.
    pub doc_tests: BTreeMap<String, usize>,
}

impl RunFindings {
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
    pub fn extend(&mut self, other: RunFindings) {
        self.rest.extend(other.rest);
        self.unmatched.extend(other.unmatched);
        self.doc_tests.extend(other.doc_tests);
    }
}

/// How many tests the output of a test run says it ran: the sum of its
/// `running N tests` lines (rustdoc prints one per group of doc tests). `None`
/// when there is no such line.
pub fn count_tests_run(stdout: &str) -> Option<usize> {
    stdout
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("running ")?;
            let count = rest
                .strip_suffix(" tests")
                .or_else(|| rest.strip_suffix(" test"))?;
            count.parse::<usize>().ok()
        })
        .reduce(usize::saturating_add)
}

/// The patterns searched in non-package workspace folders of a doc unit
/// ([`DocInputs::searched`], GitHub #80): only `.rs` and `.md` files can hold a
/// doc comment or an included doc file.
pub const DOC_SEARCH_PATTERNS: [&str; 2] = ["*.rs", "*.md"];

/// The inputs of a doc unit that ran no doc test (T-357, GitHub #80): a doc
/// test can only appear when one of them changes. The paths are
/// repository-relative with `/`.
///
/// Each local package the unit uses counts in full, except when it is the
/// workspace root itself, where only its `src` folder counts in full. From the
/// rest of the workspace folder only `.rs` and `.md` files count, because no
/// doc comment or included doc file can come from any other file (such as a
/// Vitest file next to a workspace at the repository root); the workspace's
/// `Cargo.toml` and `Cargo.lock`, the package manifests, the unit's static
/// dependencies and cargo's settings always count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocInputs {
    /// Every file git lists in the local packages that count in full, every
    /// `.rs` and `.md` file (without regard to case) git lists in the workspace
    /// folder, the workspace's `Cargo.toml` and `Cargo.lock`, the unit's static
    /// dependencies (also those git ignores), and the manifests of used local
    /// packages.
    pub files: BTreeSet<String>,
    /// Every folder that counts in full (those of the local packages the unit
    /// uses, or `src` when a package is the workspace root): any new file in it
    /// is a change.
    pub folders: BTreeSet<String>,
    /// Folders outside [`DocInputs::folders`] that hold a `.rs` or `.md` file,
    /// and the workspace folder itself: only a new `.rs` or `.md` file in them
    /// is a change (`Observation::Searched` with [`DOC_SEARCH_PATTERNS`]).
    pub searched: BTreeSet<String>,
    /// The `Cargo.toml` of the unit's package, one of `files`.
    pub manifest: String,
    /// The files cargo reads its settings from, which can turn on code with doc
    /// tests. They may lie outside the repository.
    pub config: BuildInputs,
}

/// The inputs of the doc unit `unit`, which passed with `doc_tests` doc tests
/// (`None`: unknown), or why it has to run every time: it ran a doc test, its
/// static dependencies or cargo's settings are not known, or a local package it
/// uses has a build script or lies outside the files git lists. The build script
/// of a package from a registry does not count: it cannot change the docs of a
/// local one.
///
/// A local package the unit uses counts in full (`folders`), except when it is
/// the workspace root itself, where only its `src` folder counts in full. From
/// the rest of the workspace folder only `.rs` and `.md` files count (without
/// regard to case) and only the workspace folder itself and folders holding
/// such a file are searched (`searched`), so files of other stacks next to a
/// root workspace select no doc test (GitHub #80). The workspace's `Cargo.toml`
/// and `Cargo.lock`, the manifests of used local packages, the unit's static
/// dependencies and cargo's settings always count.
pub fn doc_inputs(
    root: &Path,
    project: &Project,
    unit: &TestUnit,
    universe: &FileUniverse,
    rust_args: &[String],
    doc_tests: Option<usize>,
) -> Result<DocInputs, String> {
    match doc_tests {
        Some(0) => {}
        Some(count) => {
            return Err(format!(
                "it ran {count} doc {}, and rustdoc cannot be traced",
                if count == 1 { "test" } else { "tests" }
            ));
        }
        None => return Err("cargo did not say how many doc tests ran".to_string()),
    }
    let Deps::Files(deps) = &unit.deps else {
        return Err("the files its docs come from are not all known".to_string());
    };
    let cwd = project_cwd(root, project);
    let manifests = local_manifests(&cwd, &unit.run.package, rust_args)?;

    let config = cargo_config(&cwd, rust_args);
    if let Some(reason) = config.untraceable {
        return Err(reason);
    }

    let mut inputs = DocInputs {
        config,
        ..DocInputs::default()
    };
    add_folder_into(
        &mut inputs.files,
        &mut inputs.searched,
        universe,
        &project.dir,
        is_doc_source,
    );
    inputs.files.insert(if project.dir.is_empty() {
        "Cargo.toml".to_string()
    } else {
        format!("{}/Cargo.toml", project.dir)
    });
    for manifest in &manifests {
        let folder = manifest
            .parent()
            .and_then(|dir| repo_relative(root, dir))
            .ok_or_else(|| {
                format!(
                    "it uses a package outside the repository: {}",
                    manifest.display()
                )
            })?;
        let path = if folder.is_empty() {
            "Cargo.toml".to_string()
        } else {
            format!("{folder}/Cargo.toml")
        };
        if !universe.contains(&path) {
            return Err(format!("it uses a package that git does not list: {path}"));
        }
        if folder == project.dir {
            let src = if folder.is_empty() {
                "src".to_string()
            } else {
                format!("{folder}/src")
            };
            add_folder_into(
                &mut inputs.files,
                &mut inputs.folders,
                universe,
                &src,
                |_| true,
            );
        } else {
            add_folder_into(
                &mut inputs.files,
                &mut inputs.folders,
                universe,
                &folder,
                |_| true,
            );
        }
        // The unit's own package comes first.
        if inputs.manifest.is_empty() {
            inputs.manifest = path;
        }
    }
    inputs
        .searched
        .retain(|folder| !inputs.folders.contains(folder));
    inputs.files.extend(deps.iter().cloned());
    inputs.files.insert(if project.dir.is_empty() {
        "Cargo.lock".to_string()
    } else {
        format!("{}/Cargo.lock", project.dir)
    });
    Ok(inputs)
}

/// True when `path` ends in `.rs` or `.md` (without regard to ASCII case): the
/// endings a doc comment or included doc file can come from (GitHub #80).
fn is_doc_source(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let has = |suffix: &str| {
        name.len() >= suffix.len()
            && name.as_bytes()[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
    };
    has(".rs") || has(".md")
}

/// Adds every file `universe` lists in `folder` that satisfies `keep` to
/// `files`, and the folders that hold those files (plus `folder` itself) to
/// `folders`.
fn add_folder_into(
    files: &mut BTreeSet<String>,
    folders: &mut BTreeSet<String>,
    universe: &FileUniverse,
    folder: &str,
    keep: impl Fn(&str) -> bool,
) {
    folders.insert(folder.to_string());
    for (path, _) in universe.under(folder) {
        if !keep(path) {
            continue;
        }
        files.insert(path.to_string());
        let mut path = path;
        while let Some((parent, _)) = path.rsplit_once('/') {
            if parent == folder || !folders.insert(parent.to_string()) {
                break;
            }
            path = parent;
        }
    }
}

/// `path` relative to `root` with `/`; `None` when it lies outside or does not
/// exist.
fn repo_relative(root: &Path, path: &Path) -> Option<String> {
    let root = fs::canonicalize(root).ok()?;
    let path = fs::canonicalize(path).ok()?;
    let names: Vec<_> = path
        .strip_prefix(&root)
        .ok()?
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    Some(names.join("/"))
}

/// The `Cargo.toml` of the workspace package `package` of `cwd`, then those of
/// every local (path) package it uses, directly or not. An error when one of
/// them has a build script, which may write docs from anything, or when `cargo
/// metadata` does not tell.
fn local_manifests(
    cwd: &Path,
    package: &str,
    rust_args: &[String],
) -> Result<Vec<PathBuf>, String> {
    let unknown = |why: String| format!("the packages it uses are not known: {why}");
    let metadata = cargo_metadata(cwd, rust_args).map_err(unknown)?;
    let own = items(&metadata, "packages")
        .filter(|found| text(found, "name") == Some(package))
        .filter_map(|found| text(found, "id"))
        .find(|id| items(&metadata, "workspace_members").any(|member| member == id))
        .ok_or_else(|| unknown(format!("`cargo metadata` does not list `{package}`")))?;
    let packages = local_packages(&metadata, own, true).map_err(unknown)?;
    if let Some(builds) = packages.iter().find(|package| package.has_script) {
        return Err(format!(
            "the build script of `{}` may change its docs",
            builds.name
        ));
    }
    Ok(packages.into_iter().map(|found| found.manifest).collect())
}

/// What `cargo metadata` prints about the workspace of `cwd` and every package it
/// uses.
fn cargo_metadata(cwd: &Path, rust_args: &[String]) -> Result<Value, String> {
    let mut args = ["metadata", "--format-version", "1"]
        .map(str::to_string)
        .to_vec();
    args.extend(metadata_args(rust_args));
    let outcome = run_program(Path::new("cargo"), cwd, &args, Sink::None, Sink::None)
        .map_err(|error| error.to_string())?;
    if !outcome.success {
        let why = outcome.stderr.trim().lines().next().unwrap_or_default();
        return Err(format!("`cargo metadata` failed: {why}"));
    }
    serde_json::from_str(&outcome.stdout)
        .map_err(|error| format!("`cargo metadata` printed no JSON: {error}"))
}

/// A local (path) package, as `cargo metadata` describes it.
#[derive(Debug, Clone)]
struct LocalPackage {
    name: String,
    manifest: PathBuf,
    /// The crate name of its library.
    library: Option<String>,
    has_script: bool,
}

/// The package with the id `own`, then every local package it uses, directly or
/// not. Without `with_dev` those that only a test, an example or a bench of a
/// package uses are left out.
fn local_packages(
    metadata: &Value,
    own: &str,
    with_dev: bool,
) -> Result<Vec<LocalPackage>, String> {
    let by_id = |found: &'_ Value| text(found, "id").map(str::to_string);
    let packages: BTreeMap<String, &Value> = items(metadata, "packages")
        .filter_map(|package| Some((by_id(package)?, package)))
        .collect();
    let nodes: BTreeMap<String, &Value> = metadata
        .get("resolve")
        .into_iter()
        .flat_map(|resolve| items(resolve, "nodes"))
        .filter_map(|node| Some((by_id(node)?, node)))
        .collect();

    let mut local = Vec::new();
    let mut seen = BTreeSet::from([own]);
    let mut queue = VecDeque::from([own]);
    while let Some(id) = queue.pop_front() {
        let (Some(found), Some(node)) = (packages.get(id), nodes.get(id)) else {
            return Err(format!("`cargo metadata` does not describe {id}"));
        };
        // A package from a registry or a git repository has a source.
        if text(found, "source").is_none() {
            let manifest =
                text(found, "manifest_path").ok_or_else(|| format!("{id} has no manifest path"))?;
            let is_kind = |target: &Value, kinds: &[&str]| {
                items(target, "kind")
                    .filter_map(Value::as_str)
                    .any(|kind| kinds.contains(&kind))
            };
            let others = ["bin", "test", "example", "bench", "custom-build"];
            local.push(LocalPackage {
                name: text(found, "name").unwrap_or(id).to_string(),
                manifest: PathBuf::from(manifest),
                library: items(found, "targets")
                    .find(|target| !is_kind(target, &others))
                    .and_then(|target| text(target, "name"))
                    .map(|name| name.replace('-', "_")),
                has_script: items(found, "targets")
                    .any(|target| is_kind(target, &["custom-build"])),
            });
        }
        let is_used = |dep: &&Value| {
            with_dev || items(dep, "dep_kinds").any(|kind| text(kind, "kind") != Some("dev"))
        };
        for next in items(node, "deps")
            .filter(is_used)
            .filter_map(|dep| text(dep, "pkg"))
        {
            if seen.insert(next) {
                queue.push_back(next);
            }
        }
    }
    Ok(local)
}

/// Which packages each package uses, from `cargo metadata` with dependencies.
/// The default knows no package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageGraph {
    /// The id of each package of the workspace, by its name.
    members: BTreeMap<String, String>,
    /// What each package uses, by its id.
    uses: BTreeMap<String, PackageUses>,
}

/// The ids of the packages that one package uses itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PackageUses {
    /// The normal and the build dependencies.
    always: BTreeSet<String>,
    /// What only its tests, examples and benches use.
    dev: BTreeSet<String>,
}

impl PackageGraph {
    /// The graph in `metadata`, what `cargo metadata` prints.
    pub fn read(metadata: &Value) -> Self {
        let members = member_packages(metadata)
            .filter_map(|package| Some((text(package, "name")?, text(package, "id")?)))
            .map(|(name, id)| (name.to_string(), id.to_string()))
            .collect();
        let mut uses: BTreeMap<String, PackageUses> = BTreeMap::new();
        let nodes = metadata.get("resolve").into_iter();
        for node in nodes.flat_map(|resolve| items(resolve, "nodes")) {
            let Some(id) = text(node, "id") else {
                continue;
            };
            let used = uses.entry(id.to_string()).or_default();
            for dep in items(node, "deps") {
                let Some(package) = text(dep, "pkg") else {
                    continue;
                };
                let mut kinds = items(dep, "dep_kinds").peekable();
                // Without a kind it counts everywhere.
                let is_dev =
                    kinds.peek().is_some() && kinds.all(|kind| text(kind, "kind") == Some("dev"));
                let list = if is_dev {
                    &mut used.dev
                } else {
                    &mut used.always
                };
                list.insert(package.to_string());
            }
        }
        Self { members, uses }
    }

    /// The id of the workspace package `name`.
    pub fn member(&self, name: &str) -> Option<&str> {
        self.members.get(name).map(String::as_str)
    }

    /// The package `id` and all it uses, directly or not. Dev dependencies count
    /// only for the package itself: those of a package below it are not in its
    /// build. `None` when one of the packages is not in the graph.
    pub fn closure(&self, id: &str) -> Option<BTreeSet<&str>> {
        let (own, uses) = self.uses.get_key_value(id)?;
        let mut closure = BTreeSet::from([own.as_str()]);
        let mut open: Vec<&str> = uses.always.iter().chain(&uses.dev).map(|s| &**s).collect();
        while let Some(id) = open.pop() {
            if closure.insert(id) {
                open.extend(self.uses.get(id)?.always.iter().map(String::as_str));
            }
        }
        Some(closure)
    }
}

/// What one cargo call reported about its build, in the order of its messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildReport {
    pub artifacts: Vec<Artifact>,
    pub scripts: Vec<ReportedScript>,
}

/// One build script run, with the folders its libraries are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedScript {
    pub run: ScriptRun,
    /// See [`linked_paths`].
    pub linked: BTreeSet<PathBuf>,
}

impl BuildReport {
    /// Reads the JSON lines `stdout` of a cargo call.
    pub fn read(stdout: &str) -> Self {
        let scripts = stdout.lines().flat_map(|line| {
            let runs = read_script_runs(line).into_iter();
            runs.map(move |run| ReportedScript {
                run,
                linked: linked_paths(line),
            })
        });
        Self {
            artifacts: read_artifacts(stdout),
            scripts: scripts.collect(),
        }
    }

    /// The part that belongs to the workspace package `package`: its own test
    /// programs, and the other crates and the build scripts of the packages in its
    /// [`PackageGraph::closure`].
    ///
    /// Too many inputs are safe, too few are not. So when `graph` does not know a
    /// package of the closure or of the report, every crate and script stays; and
    /// when it does not know `package` itself, the test programs of all packages
    /// stay too.
    pub fn of_package(&self, graph: &PackageGraph, package: &str) -> Self {
        let Some(own) = graph.member(package) else {
            return self.clone();
        };
        let artifact_ids = self.artifacts.iter().map(|artifact| &artifact.package_id);
        let script_ids = self.scripts.iter().map(|script| &script.run.package_id);
        let is_known = artifact_ids
            .chain(script_ids)
            .all(|id| graph.uses.contains_key(id));
        let closure = graph.closure(own).filter(|_| is_known);
        let is_used = |id: &str| closure.as_ref().is_none_or(|ids| ids.contains(id));
        let is_kept = |artifact: &&Artifact| {
            if artifact.test {
                artifact.package_id == own
            } else {
                is_used(&artifact.package_id)
            }
        };
        let scripts = self.scripts.iter();
        Self {
            artifacts: self.artifacts.iter().filter(is_kept).cloned().collect(),
            scripts: scripts
                .filter(|script| is_used(&script.run.package_id))
                .cloned()
                .collect(),
        }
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

/// The shell command that runs `binary` with `args` through `runner` (empty for
/// none).
fn direct_command(runner: &[String], binary: &TestBinary, args: &[String]) -> String {
    let mut parts: Vec<String> = runner.iter().map(|word| shell_quote(word)).collect();
    parts.push(shell_quote(&binary.executable.to_string_lossy()));
    parts.extend(args.iter().map(|arg| shell_quote(arg)));
    parts.join(" ")
}

/// The run-time variables of each package, by its `Cargo.toml`.
type PackageVars = BTreeMap<PathBuf, Vec<(OsString, OsString)>>;

/// What `cargo metadata --no-deps` prints about the workspace of `cwd`. It works
/// also where the packages of a registry are not at hand.
fn members_metadata(cwd: &Path, rust_args: &[String]) -> Result<Value, PhaseError> {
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
    serde_json::from_str(&outcome.stdout).map_err(|error| {
        PhaseError::command_failed(format!("`cargo metadata` printed no JSON: {error}"))
    })
}

/// The packages of the workspace that `metadata` describes, without those they
/// use from elsewhere.
fn member_packages(metadata: &Value) -> impl Iterator<Item = &Value> {
    let members: BTreeSet<&str> = items(metadata, "workspace_members")
        .filter_map(Value::as_str)
        .collect();
    items(metadata, "packages")
        .filter(move |package| text(package, "id").is_some_and(|id| members.contains(id)))
}

/// The variables `cargo test` sets for the test programs of every workspace
/// package in `metadata`, by its `Cargo.toml`: `CARGO` (the program `cargo`),
/// `CARGO_MANIFEST_PATH` and `CARGO_PKG_*`. Then the folders cargo builds in.
fn package_env(metadata: &Value, cargo: &OsString) -> (PackageVars, BTreeSet<PathBuf>) {
    let vars = member_packages(metadata)
        .filter_map(|package| {
            let manifest = PathBuf::from(text(package, "manifest_path")?);
            let mut env = pkg_vars(package);
            env.push(("CARGO".into(), cargo.clone()));
            env.push((
                "CARGO_MANIFEST_PATH".into(),
                manifest.clone().into_os_string(),
            ));
            Some((manifest, env))
        })
        .collect();
    let folders = ["target_directory", "build_directory"];
    let folders = folders.iter().filter_map(|key| text(metadata, key));
    (vars, folders.map(PathBuf::from).collect())
}

/// The entries of the array `key` of `value`; none when there is no such array.
fn items<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The string `key` of `value`.
fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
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

/// The cargo program `cargo test` names in `CARGO`: the one of the toolchain in
/// `sysroot` (not the rustup proxy), else `cargo`.
fn cargo_path(sysroot: Option<&Path>) -> OsString {
    sysroot
        .map(|dir| {
            dir.join("bin")
                .join(format!("cargo{}", std::env::consts::EXE_SUFFIX))
        })
        .filter(|path| path.is_file())
        .map_or_else(|| "cargo".into(), PathBuf::into_os_string)
}

/// What the rustc of the toolchain in use in `cwd` prints for `args`; `None`
/// when it fails.
fn rustc_output(cwd: &Path, args: &[&str]) -> Option<String> {
    let args: Vec<String> = args.iter().map(ToString::to_string).collect();
    run_program(Path::new("rustc"), cwd, &args, Sink::None, Sink::None)
        .ok()
        .filter(|outcome| outcome.success)
        .map(|outcome| outcome.stdout)
}

/// True when both name one environment variable; on Windows letter case does not
/// count.
fn is_same_var(a: &OsStr, b: &OsStr) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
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
        // A `\` before the closing quote would escape it.
        let end = arg.len() - arg.trim_end_matches('\\').len();
        format!("\"{}{}\"", arg.replace('"', "\\\""), "\\".repeat(end))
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

    /// Every file the compiler produced, with the executable.
    fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.filenames.iter().chain(&self.executable)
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

/// One `build-script-executed` message of `cargo --message-format=json`. Cargo
/// sends it for every build script behind the build, also when the script did not
/// have to run again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRun {
    /// The package of the script, as in [`Artifact::package_id`].
    pub package_id: String,
    /// The folder the script writes to (`OUT_DIR`).
    pub out_dir: PathBuf,
    /// The variables the script sets for its package (`cargo::rustc-env`), as
    /// the `[name, value]` pairs of the message's `env`.
    pub env: Vec<(String, String)>,
}

/// Every `build-script-executed` message in the JSON lines `stdout`; other lines
/// are skipped.
pub fn read_script_runs(stdout: &str) -> Vec<ScriptRun> {
    stdout
        .lines()
        .filter_map(|line| {
            let value: Value = serde_json::from_str(line.trim()).ok()?;
            let text = |key: &str| value.get(key).and_then(Value::as_str);
            (text("reason")? == "build-script-executed").then(|| ScriptRun {
                package_id: text("package_id").unwrap_or_default().to_string(),
                out_dir: PathBuf::from(text("out_dir").unwrap_or_default()),
                env: message_env(&value),
            })
        })
        .collect()
}

/// The `[name, value]` pairs of the `env` field of a `build-script-executed`
/// message; a missing field is empty, and a pair that is not two strings is
/// skipped.
fn message_env(message: &Value) -> Vec<(String, String)> {
    let pairs = message.get("env").and_then(Value::as_array);
    pairs
        .into_iter()
        .flatten()
        .filter_map(|pair| {
            let [name, value] = pair.as_array()?.as_slice() else {
                return None;
            };
            Some((name.as_str()?.to_string(), value.as_str()?.to_string()))
        })
        .collect()
}

/// True when the cargo of the toolchain `release` (as in `rustc -vV`) gives a
/// test program the `OUT_DIR` of its build script: up to 1.100, no longer from
/// 1.101 on.
pub fn gives_out_dir(release: &str) -> bool {
    let mut numbers = release.split('.').map(str::parse::<u32>);
    matches!((numbers.next(), numbers.next()), (Some(Ok(1)), Some(Ok(minor))) if minor <= 100)
}

/// The run-time variables of each package's build script, by package id, in the
/// order cargo sets them: `OUT_DIR` (see [`gives_out_dir`]), then those the
/// script named. When a name comes twice, the last value counts.
fn script_env(runs: &[ScriptRun]) -> BTreeMap<String, Vec<(OsString, OsString)>> {
    let mut by_package: BTreeMap<String, Vec<(OsString, OsString)>> = BTreeMap::new();
    for run in runs {
        let vars = by_package.entry(run.package_id.clone()).or_default();
        vars.push(("OUT_DIR".into(), run.out_dir.clone().into_os_string()));
        vars.extend(
            run.env
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
        );
    }
    by_package
}

/// The `linked_paths` of every `build-script-executed` message in the JSON lines
/// `stdout`: the folders with native libraries, without the kind (`native=`)
/// that may stand in front.
pub fn linked_paths(stdout: &str) -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    for line in stdout.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if value.get("reason").and_then(Value::as_str) != Some("build-script-executed") {
            continue;
        }
        let linked = value.get("linked_paths").and_then(Value::as_array);
        for path in linked.into_iter().flatten().filter_map(Value::as_str) {
            let path = match path.split_once('=') {
                Some(("native" | "crate" | "dependency" | "framework" | "all", path)) => path,
                _ => path,
            };
            paths.insert(PathBuf::from(path));
        }
    }
    paths
}

/// The variable with the folders the system looks for libraries in.
const LIBRARY_PATH_VAR: &str = if cfg!(windows) {
    "PATH"
} else if cfg!(target_os = "macos") {
    "DYLD_FALLBACK_LIBRARY_PATH"
} else {
    "LD_LIBRARY_PATH"
};

/// The folders of one build that `cargo test` puts in front of the library
/// search path, in its order: those of `native` in the profile folder, the
/// profile folder itself (`<target>/debug`), and the folders the compiler wrote
/// dynamic libraries to.
pub fn library_dirs(artifacts: &[Artifact], native: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |dir: &Path| {
        if !dirs.iter().any(|known| known == dir) {
            dirs.push(dir.to_path_buf());
        }
    };
    let programs = artifacts
        .iter()
        .filter(|artifact| artifact.test)
        .filter_map(|artifact| artifact.executable.as_deref()?.parent());
    for folder in programs {
        // `<profile>/build/<package>/<hash>/out` since cargo 1.100, else
        // `<profile>/deps` or `<profile>/examples`.
        let is_out = folder.file_name().is_some_and(|name| name == "out");
        let Some(profile) = folder.ancestors().nth(if is_out { 4 } else { 1 }) else {
            continue;
        };
        native
            .iter()
            .filter(|dir| dir.starts_with(profile))
            .for_each(|dir| add(dir));
        add(profile);
        if !is_out {
            add(&profile.join("deps"));
        }
    }
    for artifact in artifacts {
        // Cargo leaves out a `cdylib`, which no other crate links to.
        if !artifact.test && artifact.kinds.iter().any(|kind| kind == "dylib") {
            let folders = artifact.filenames.iter().filter_map(|file| file.parent());
            folders.for_each(&mut add);
        }
    }
    dirs
}

/// The value of [`LIBRARY_PATH_VAR`] with `dirs` in front of `current`; `None`
/// when a folder cannot stand in it.
fn library_path(mut dirs: Vec<PathBuf>, current: Option<OsString>) -> Option<OsString> {
    let current = current.unwrap_or_default();
    if !current.is_empty() {
        dirs.extend(env::split_paths(&current));
    } else if cfg!(target_os = "macos") {
        // The folders the system takes when the variable is not set.
        dirs.extend(env::home_dir().map(|home| home.join("lib")));
        dirs.extend(["/usr/local/lib", "/usr/lib"].map(PathBuf::from));
    }
    env::join_paths(dirs).ok()
}

/// What a build script with the output folder `out_dir` printed when it last
/// ran, as cargo reads it: from `run/stdout` beside that folder (cargo 1.100),
/// else from `output` (older). When the target folder was moved since then, the
/// output folder is given as it is now.
pub fn script_output(out_dir: &Path) -> io::Result<Vec<u8>> {
    let file = script_output_file(out_dir);
    let output = fs::read(&file)?;
    let now = out_dir.to_string_lossy();
    match fs::read_to_string(file.with_file_name("root-output")) {
        Ok(then) if !then.is_empty() && then != now => {
            // Only the lines with UTF-8 count, see `rerun_paths`.
            let output = String::from_utf8_lossy(&output);
            Ok(output.replace(&then, &now).into_bytes())
        }
        _ => Ok(output),
    }
}

/// The file with the [`script_output`] of `out_dir`.
fn script_output_file(out_dir: &Path) -> PathBuf {
    let folder = out_dir.parent().unwrap_or(out_dir);
    let new = folder.join("run").join("stdout");
    if new.is_file() {
        new
    } else {
        folder.join("output")
    }
}

/// The paths a build script names in the `rerun-if-changed` lines of its
/// `output`, by cargo's rules: `cargo:` and `cargo::` begin a line for cargo, and
/// a line that is no UTF-8 is skipped. `None` when it has no `rerun-if` line at
/// all: cargo then runs the script again when any file of its package changes.
pub fn rerun_paths(output: &[u8]) -> Option<Vec<String>> {
    let mut paths = None;
    for line in output.split(|byte| *byte == b'\n') {
        let line = std::str::from_utf8(line).unwrap_or_default().trim();
        let rule = line
            .strip_prefix("cargo::")
            .or_else(|| line.strip_prefix("cargo:"))
            .unwrap_or_default();
        if let Some(path) = rule.strip_prefix("rerun-if-changed=") {
            paths.get_or_insert_with(Vec::new).push(path.to_string());
        } else if rule.starts_with("rerun-if-env-changed=") {
            // The variable is part of the environment digest that every record
            // has. One that the digest leaves out stays left out: those of a
            // session, which the build does not see either
            // (`trace::SESSION_ENV_RULES`), and those of phase itself
            // (`trace::RUN_ENV_PREFIX`).
            paths.get_or_insert_with(Vec::new);
        }
    }
    paths
}

/// What the build scripts of one build read (T-399): `runs` and `artifacts` are
/// cargo's messages about it, `universe` the files git lists in the repository
/// at `root`.
///
/// A script of a local package depends on every path it names with
/// `rerun-if-changed`; a folder stands for everything in it, except new files
/// that git ignores, as for every listed folder. A script that prints no
/// `rerun-if` line depends on its whole package ([`InputFinder::add_package`]).
/// Of a package from a registry or from git only the named paths inside the
/// repository count: its own files change only with `Cargo.lock`. The output of a
/// script that cannot be read makes the inputs untraceable.
pub fn script_inputs(
    root: &Path,
    universe: &FileUniverse,
    artifacts: &[Artifact],
    runs: &[ScriptRun],
) -> BuildInputs {
    let mut inputs = BuildInputs::default();
    let mut unknown = |package_id: &str, why: &str| {
        let name = package_name(package_id).unwrap_or(package_id);
        let reason = format!("what the build script of `{name}` reads is unknown: {why}");
        inputs.untraceable = join_reasons(inputs.untraceable.take(), Some(reason));
    };
    let mut found = Vec::new();
    for run in runs {
        let package = artifacts
            .iter()
            .find(|artifact| artifact.package_id == run.package_id);
        let Some((package, dir)) = package.and_then(|p| Some((p, p.manifest_path.parent()?)))
        else {
            unknown(&run.package_id, "cargo did not say where the package is");
            continue;
        };
        match script_output(&run.out_dir) {
            Ok(output) => found.push((package.is_local(), dir, run, rerun_paths(&output))),
            Err(error) => {
                let folder = run.out_dir.display();
                unknown(
                    &run.package_id,
                    &format!("its output beside {folder} could not be read: {error}"),
                );
            }
        }
    }
    let is_script = |artifact: &&Artifact| {
        artifact.is_local() && artifact.kinds.iter().any(|kind| kind == "custom-build")
    };
    for script in artifacts.iter().filter(is_script) {
        if !runs.iter().any(|run| run.package_id == script.package_id) {
            unknown(&script.package_id, "cargo did not say where its output is");
        }
    }
    for (is_local, dir, run, paths) in found {
        let mut finder = InputFinder::new(root, dir, &run.out_dir, &mut inputs);
        match paths {
            Some(paths) => {
                for path in paths {
                    // Cargo takes a relative path from the package folder.
                    let path = dir.join(path);
                    if is_local || finder.is_in_repository(&path) {
                        finder.add(&path);
                    }
                }
            }
            None if is_local => finder.add_package(universe, dir),
            None => {}
        }
    }
    inputs
}

/// Adds the paths one build script reads to `inputs`.
struct InputFinder<'a> {
    root: &'a Path,
    /// Folders that hold no input, as by [`place_of`]: the one of the script
    /// itself and the target folder.
    skipped: Vec<PathBuf>,
    /// The folders whose entries were added.
    walked: BTreeSet<PathBuf>,
    inputs: &'a mut BuildInputs,
}

impl<'a> InputFinder<'a> {
    /// For a script of the package in `package_dir` with the output folder
    /// `out_dir`.
    fn new(
        root: &'a Path,
        package_dir: &Path,
        out_dir: &Path,
        inputs: &'a mut BuildInputs,
    ) -> Self {
        let folders = [out_dir.parent(), target_dir(package_dir, out_dir)];
        Self {
            root,
            skipped: folders.into_iter().flatten().map(place_of).collect(),
            walked: BTreeSet::new(),
            inputs,
        }
    }

    fn is_in_repository(&self, path: &Path) -> bool {
        place_of(path).starts_with(place_of(self.root))
    }

    /// Adds `path`; of a folder, everything in it.
    fn add(&mut self, path: &Path) {
        // Without `..`, so equal paths are equal.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.add_below(path, &mut Vec::new());
    }

    /// [`InputFinder::add`] for a path found in the folders `above`.
    fn add_below(&mut self, path: PathBuf, above: &mut Vec<PathBuf>) {
        let place = place_of(&path);
        let in_git = place.components().any(|part| part.as_os_str() == ".git");
        if in_git || self.skipped.iter().any(|dir| place.starts_with(dir)) {
            return;
        }
        match fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => {
                self.inputs.folders.insert(path.clone());
                // A link can lead back to a folder above it.
                if above.contains(&place) || !self.walked.insert(path.clone()) {
                    return;
                }
                above.push(place);
                // The digest of a folder that cannot be read says so.
                for entry in fs::read_dir(&path).into_iter().flatten().flatten() {
                    let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
                    if is_file && entry.file_name() != ".git" {
                        self.inputs.files.insert(entry.path());
                    } else {
                        self.add_below(entry.path(), above);
                    }
                }
                above.pop();
            }
            Err(error) if is_missing(&error) => {
                self.inputs.absent.insert(path);
            }
            Ok(_) | Err(_) => {
                self.inputs.files.insert(path);
            }
        }
    }

    /// Adds the package in `dir`, by cargo's rule for a script without a
    /// `rerun-if` line: every file git lists in it, without the packages below
    /// it, and the folders that hold them. When git does not list the package,
    /// everything in its folder except `target`.
    fn add_package(&mut self, universe: &FileUniverse, dir: &Path) {
        let listed = repo_relative(self.root, dir).filter(|folder| {
            universe.contains(format!("{folder}/Cargo.toml").trim_start_matches('/'))
        });
        let Some(folder) = listed else {
            self.skipped.push(place_of(&dir.join("target")));
            self.add(dir);
            return;
        };
        let mut left_out: Vec<String> = self
            .skipped
            .iter()
            .filter_map(|skipped| repo_relative(self.root, skipped))
            .collect();
        left_out.extend(
            universe
                .under(&folder)
                .filter_map(|(path, _)| path.strip_suffix("/Cargo.toml"))
                .filter(|package| *package != folder)
                .map(str::to_string),
        );
        let mut folders = BTreeSet::from([folder.as_str()]);
        for (path, _) in universe.under(&folder) {
            // Of a folder that is left out only its own place counts.
            let outside = left_out
                .iter()
                .filter(|dir| in_dir(path, dir))
                .min_by_key(|dir| dir.len());
            let mut entry = outside.map_or(path, String::as_str);
            if outside.is_none() {
                let file = self.root.join(path);
                if file.is_dir() {
                    // A submodule.
                    self.add(&file);
                } else {
                    self.inputs.files.insert(file);
                }
            }
            while let Some((parent, _)) = entry.rsplit_once('/') {
                if parent == folder || !folders.insert(parent) {
                    break;
                }
                entry = parent;
            }
        }
        let folders = folders.into_iter().map(|folder| self.root.join(folder));
        self.inputs.folders.extend(folders);
    }
}

/// The target folder that holds the output folder `out_dir` of the build script
/// of the package in `package_dir`: the nearest one above it with cargo's tag.
/// Cargo does not tag a folder that existed before; then it is the one with
/// `<profile>/build` in it. A folder that holds the package too is the target
/// folder of another project.
fn target_dir<'p>(package_dir: &Path, out_dir: &'p Path) -> Option<&'p Path> {
    let package = place_of(package_dir);
    let above: Vec<&Path> = out_dir
        .ancestors()
        .take_while(|dir| !package.starts_with(place_of(dir)))
        .collect();
    let is_build = |dir: &&Path| dir.file_name().is_some_and(|name| name == "build");
    above
        .iter()
        .find(|dir| dir.join(CACHEDIR_TAG).is_file())
        .or_else(|| above.get(above.iter().position(is_build)? + 2))
        .copied()
}

/// `path` in one spelling, to compare it with others: links are followed as far
/// as it exists, and on Windows it is in lower case.
fn place_of(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let known = path.ancestors().find(|dir| dir.exists());
    let place = match known.and_then(|dir| Some((dir, path.strip_prefix(dir).ok()?))) {
        Some((dir, rest)) => git::normalize_path(dir).join(rest),
        None => path,
    };
    if cfg!(windows) {
        PathBuf::from(place.to_string_lossy().to_lowercase())
    } else {
        place
    }
}

/// True when nothing is at the path that gave `error`.
fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// The files cargo reads its settings from when it runs in `cwd` with the
/// options `rust_args` (T-399): `config.toml` and `config` in the `.cargo` folder
/// of `cwd` and of every folder above it and in cargo's home folder, the files
/// that `--config` names, and those that one of these files includes. One that
/// does not exist is in `absent`, so a new one counts. A file that cannot be read
/// makes the inputs untraceable, because it may include others.
pub fn cargo_config(cwd: &Path, rust_args: &[String]) -> BuildInputs {
    let mut wanted: Vec<PathBuf> = config_dirs(cwd)
        .into_iter()
        .flat_map(|dir| CONFIG_NAMES.map(|name| dir.join(name)))
        .collect();
    // `--config` takes a setting too; cargo looks for a file first.
    let options = cargo_options(rust_args).unwrap_or_default();
    let values = options.iter().filter(|option| option.name == "--config");
    wanted.extend(
        values
            .filter_map(|option| Some(cwd.join(option.value?)))
            .filter(|path| path.exists()),
    );

    let mut inputs = BuildInputs::default();
    while let Some(path) = wanted.pop() {
        if inputs.files.contains(&path) || inputs.absent.contains(&path) {
            continue;
        }
        let read = match fs::read_to_string(&path) {
            Err(error) if is_missing(&error) => {
                inputs.absent.insert(path);
                continue;
            }
            read => read.map_err(|error| error.to_string()),
        };
        let folder = path.parent().unwrap_or(cwd);
        match read.and_then(|text| Ok(included_configs(&parse_config(&text)?))) {
            Ok(included) => wanted.extend(included.iter().map(|other| folder.join(other))),
            Err(error) => {
                let reason = format!(
                    "the cargo settings in {} could not be read: {error}",
                    path.display()
                );
                inputs.untraceable = join_reasons(inputs.untraceable.take(), Some(reason));
            }
        }
        inputs.files.insert(path);
    }
    inputs
}

/// The names of a settings file; cargo reads only the first that exists.
const CONFIG_NAMES: [&str; 2] = ["config", "config.toml"];

/// The folders cargo looks for a settings file in when it runs in `cwd`: the
/// nearest first, cargo's home folder last.
fn config_dirs(cwd: &Path) -> Vec<PathBuf> {
    let home = env::var_os("CARGO_HOME")
        .filter(|home| !home.is_empty())
        .map(|home| cwd.join(home))
        .or_else(|| env::home_dir().map(|home| home.join(".cargo")));
    cwd.ancestors()
        .map(|dir| dir.join(".cargo"))
        .chain(home)
        .collect()
}

fn parse_config(text: &str) -> Result<toml::Table, String> {
    toml::from_str(text).map_err(|error| error.to_string())
}

/// The files `settings` include, as they are written there: each entry of
/// `include` is a path or a table with one.
fn included_configs(settings: &toml::Table) -> Vec<String> {
    let entries = settings.get("include").and_then(toml::Value::as_array);
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.as_str().or_else(|| entry.get("path")?.as_str()))
        .map(str::to_string)
        .collect()
}

/// The variable that names cargo's runner for the target `triple`.
fn runner_var(triple: &str) -> String {
    let triple = triple.replace(['-', '.'], "_").to_uppercase();
    format!("CARGO_TARGET_{triple}_RUNNER")
}

/// One value of cargo's settings and where it comes from.
#[derive(Debug, Clone)]
struct Setting {
    value: SettingValue,
    /// The folder a relative path in it starts from: the one that holds the
    /// folder of the file (`.cargo`), else the working folder.
    root: PathBuf,
    /// True for `--config`, which wins over an environment variable.
    from_option: bool,
}

#[derive(Debug, Clone)]
enum SettingValue {
    Table(BTreeMap<String, Setting>),
    Other(toml::Value),
}

impl Setting {
    fn new(value: toml::Value, root: &Path, from_option: bool) -> Self {
        let value = match value {
            toml::Value::Table(table) => SettingValue::Table(
                table
                    .into_iter()
                    .map(|(key, value)| (key, Self::new(value, root, from_option)))
                    .collect(),
            ),
            other => SettingValue::Other(other),
        };
        Self {
            value,
            root: root.to_path_buf(),
            from_option,
        }
    }

    /// Adds what `lower` sets and this does not. Lists are not joined: cargo
    /// takes a runner from one place only.
    fn add_lower(&mut self, lower: Self) {
        let (SettingValue::Table(own), SettingValue::Table(lower)) = (&mut self.value, lower.value)
        else {
            return;
        };
        for (key, value) in lower {
            match own.entry(key) {
                Entry::Occupied(mut entry) => entry.get_mut().add_lower(value),
                Entry::Vacant(entry) => {
                    entry.insert(value);
                }
            }
        }
    }

    fn table(&self) -> Option<&BTreeMap<String, Setting>> {
        match &self.value {
            SettingValue::Table(table) => Some(table),
            SettingValue::Other(_) => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Setting> {
        self.table()?.get(key)
    }

    fn text(&self) -> Option<&str> {
        match &self.value {
            SettingValue::Other(value) => value.as_str(),
            SettingValue::Table(_) => None,
        }
    }

    fn is_true(&self) -> bool {
        matches!(&self.value, SettingValue::Other(toml::Value::Boolean(true)))
    }

    /// The strings of a list, or what `split` makes of a string.
    fn words(&self, split: impl Fn(&str) -> Vec<String>) -> Vec<String> {
        match &self.value {
            SettingValue::Other(toml::Value::Array(items)) => {
                let texts = items.iter().filter_map(toml::Value::as_str);
                texts.map(str::to_string).collect()
            }
            _ => self.text().map(split).unwrap_or_default(),
        }
    }
}

/// Cargo's settings, merged as cargo merges them (T-388): a later `--config` wins
/// over an earlier one, those over the files, a nearer file over one further up,
/// and a file over the ones it includes. The files are those of [`cargo_config`].
#[derive(Debug, Clone)]
pub struct CargoSettings {
    cwd: PathBuf,
    root: Setting,
    /// Why some settings are not known.
    unknown: Option<String>,
}

impl CargoSettings {
    /// The settings of a cargo call in `cwd` with the options `rust_args`.
    pub fn read(cwd: &Path, rust_args: &[String]) -> Self {
        let empty = toml::Value::Table(toml::Table::new());
        let mut settings = Self {
            cwd: cwd.to_path_buf(),
            root: Setting::new(empty, cwd, false),
            unknown: None,
        };
        // From the strongest to the weakest.
        let options = cargo_options(rust_args).unwrap_or_default();
        let values = options.iter().filter(|option| option.name == "--config");
        for value in values.rev().filter_map(|option| option.value) {
            let path = cwd.join(value);
            if path.exists() {
                settings.add_file(&path, true, &mut Vec::new());
            } else {
                match parse_config(value) {
                    Ok(table) => settings.add_table(table, cwd, cwd, true, &mut Vec::new()),
                    Err(error) => settings.add_unknown(&format!("`--config {value}`"), &error),
                }
            }
        }
        for dir in config_dirs(cwd) {
            let files = CONFIG_NAMES.map(|name| dir.join(name));
            if let Some(file) = files.iter().find(|file| file.exists()) {
                settings.add_file(file, false, &mut Vec::new());
            }
        }
        settings
    }

    fn add_unknown(&mut self, place: &str, error: &str) {
        let reason = format!("the cargo settings in {place} could not be read: {error}");
        self.unknown = join_reasons(self.unknown.take(), Some(reason));
    }

    /// Adds the file `path` and those it includes; `above` are the files that
    /// lead to it.
    fn add_file(&mut self, path: &Path, from_option: bool, above: &mut Vec<PathBuf>) {
        // Without `..`, because the folders above it count.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if above.contains(&path) {
            return;
        }
        let text = fs::read_to_string(&path).map_err(|error| error.to_string());
        match text.and_then(|text| parse_config(&text)) {
            Ok(table) => {
                let folder = path.parent().unwrap_or(&path).to_path_buf();
                let root = folder.parent().unwrap_or(&folder).to_path_buf();
                above.push(path);
                self.add_table(table, &folder, &root, from_option, above);
                above.pop();
            }
            Err(error) => self.add_unknown(&path.display().to_string(), &error),
        }
    }

    /// Adds `table`, whose includes are relative to `folder` and whose paths are
    /// relative to `root`.
    fn add_table(
        &mut self,
        table: toml::Table,
        folder: &Path,
        root: &Path,
        from_option: bool,
        above: &mut Vec<PathBuf>,
    ) {
        let included = included_configs(&table);
        let table = toml::Value::Table(table);
        self.root.add_lower(Setting::new(table, root, from_option));
        // A later one wins. One that is missing is optional, or cargo fails.
        for path in included.iter().rev().map(|path| folder.join(path)) {
            if path.exists() {
                self.add_file(&path, from_option, above);
            }
        }
    }

    /// The targets cargo builds for: those of `--target` in `rust_args`, else of
    /// `build.target` or `variable`, the value of `CARGO_BUILD_TARGET`. Empty for
    /// the host.
    pub fn targets(&self, rust_args: &[String], variable: Option<&str>) -> Vec<String> {
        let options = cargo_options(rust_args).unwrap_or_default();
        let named: Vec<String> = options
            .iter()
            .filter(|option| option.name == "--target")
            .filter_map(|option| option.value.map(str::to_string))
            .collect();
        if !named.is_empty() {
            return named;
        }
        let setting = self.root.get("build").and_then(|build| build.get("target"));
        match (setting, variable) {
            (Some(setting), None) => setting.words(|text| vec![text.to_string()]),
            (Some(setting), _) if setting.from_option => {
                setting.words(|text| vec![text.to_string()])
            }
            (_, Some(variable)) => vec![variable.to_string()],
            (None, None) => Vec::new(),
        }
    }

    /// The program and arguments that cargo puts in front of a test program for
    /// the target `triple`, empty for none: of `--config`, else of `variable` (the
    /// value of `CARGO_TARGET_<TRIPLE>_RUNNER`), else of the files. An error when
    /// that is not known: a settings file cannot be read, or only a `cfg(...)` key
    /// has a runner, and phase cannot tell whether it matches the target.
    pub fn runner(&self, triple: &str, variable: Option<&str>) -> Result<Vec<String>, String> {
        if let Some(reason) = &self.unknown {
            return Err(reason.clone());
        }
        let split = |text: &str| text.split_whitespace().map(str::to_string).collect();
        let targets = self.root.get("target");
        let setting = targets
            .and_then(|targets| targets.get(triple))
            .and_then(|target| target.get("runner"));
        let (mut words, root) = match (setting, variable) {
            (Some(setting), None) => (setting.words(split), &setting.root),
            (Some(setting), _) if setting.from_option => (setting.words(split), &setting.root),
            (_, Some(variable)) => (split(variable), &self.cwd),
            (None, None) => {
                let mut keys = targets.and_then(Setting::table).into_iter().flatten();
                let judged = keys.find(|(key, target)| {
                    key.starts_with("cfg(") && target.get("runner").is_some()
                });
                return match judged {
                    Some((key, _)) => Err(format!(
                        "the cargo settings have a runner under `target.'{key}'`, and phase cannot tell whether it is used"
                    )),
                    None => Ok(Vec::new()),
                };
            }
        };
        // A name without a folder is looked up in `PATH`.
        if let Some(program) = words.first_mut()
            && (program.contains('/') || (cfg!(windows) && program.contains('\\')))
        {
            *program = root.join(&*program).to_string_lossy().into_owned();
        }
        Ok(words)
    }

    /// The variables of the `[env]` table. One that `is_set` says is set already
    /// is left out, unless it has `force = true`.
    pub fn env(&self, is_set: impl Fn(&OsStr) -> bool) -> Vec<(OsString, OsString)> {
        let table = self.root.get("env").and_then(Setting::table);
        table
            .into_iter()
            .flatten()
            .filter_map(|(name, setting)| {
                let has = |key: &str| setting.get(key).is_some_and(Setting::is_true);
                if !has("force") && is_set(OsStr::new(name)) {
                    return None;
                }
                let value = setting.get("value").unwrap_or(setting);
                let text = value.text()?;
                let text = if has("relative") {
                    value.root.join(text).into_os_string()
                } else {
                    text.into()
                };
                Some((name.into(), text))
            })
            .collect()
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
    compiled_files(package_name(&artifact.package_id), program)
}

/// [`compiled_programs`] for `file`, a program or a library of `package` in the
/// profile folder.
fn compiled_files(package: Option<&str>, file: &Path) -> Vec<PathBuf> {
    let (Some(profile), Ok(meta)) = (file.parent(), fs::metadata(file)) else {
        return Vec::new();
    };
    let mut dirs = vec![profile.join("deps")];
    if let Some(package) = package {
        let builds = entries(&profile.join("build").join(package));
        dirs.extend(builds.iter().map(|build| build.join("out")));
    }
    let ending = |path: &Path| path.extension().map(|end| one_case(&end.to_string_lossy()));
    dirs.iter()
        .flat_map(|dir| entries(dir))
        .filter(|path| {
            // The `.pdb` and `.d` files are no programs.
            ending(path) == ending(file)
                && fs::metadata(path)
                    .is_ok_and(|other| other.is_file() && other.len() == meta.len())
        })
        .collect()
}

/// The paths of the entries of `dir`; none when it cannot be read.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let found = fs::read_dir(dir).into_iter().flatten().flatten();
    found.map(|entry| entry.path()).collect()
}

/// The dep-info file beside one of `programs`; `None` when there is none, one
/// cannot be read or they list different inputs.
fn common_dep_info(programs: &[&PathBuf]) -> Option<PathBuf> {
    let mut found: Option<(PathBuf, Vec<String>)> = None;
    for path in programs {
        // Outside Windows a library has `lib` in front, its dep-info file does not.
        let stem = path
            .file_name()
            .and_then(|name| crate_stem(name.to_str()?))?;
        let dep_info = path.with_file_name(format!("{stem}.d"));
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

/// The endings of the files that the compiler makes for one crate, each with
/// whether `lib` stands in front of the crate's name. A longer one comes first.
const CRATE_ENDINGS: [(&str, bool); 16] = [
    (".dll.lib", false),
    (".dll.exp", false),
    (".dll.a", true),
    (".exe", false),
    (".dll", false),
    (".pdb", false),
    (".lib", false),
    (".exp", false),
    (".dwp", false),
    (".wasm", false),
    (".d", false),
    (".rlib", true),
    (".rmeta", true),
    (".dylib", true),
    (".so", true),
    (".a", true),
];

/// The part of a file name that all files of one compiled crate share, such as
/// `demo-0a1b` of `libdemo-0a1b.rlib`, `demo-0a1b.d` and `demo-0a1b.exe`. `None`
/// for a file the compiler does not make.
fn crate_stem(name: &str) -> Option<&str> {
    let known = CRATE_ENDINGS
        .iter()
        .find_map(|(ending, is_library)| Some((name.strip_suffix(ending)?, *is_library)));
    match known {
        Some((stem, true)) => stem.strip_prefix("lib"),
        Some((stem, false)) => Some(stem),
        // Outside Windows a program has no ending.
        None => (!cfg!(windows)).then_some(name),
    }
}

/// The folders cargo makes in a profile folder such as `<target>/debug`.
const PROFILE_FOLDERS: [&str; 5] = ["build", "deps", "examples", "incremental", ".fingerprint"];

/// The files cargo keeps for itself in a profile folder.
const PROFILE_FILES: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

/// What separates the names in the path of an observation.
const SEPARATORS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

/// The path of an observation as [`CargoOutputs`] compares it: on Windows letter
/// case does not count.
fn one_case(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

/// The entry `name` of the folder `folder`, both as in [`one_case`].
fn entry_key(folder: &str, name: &str) -> String {
    let is_outside = folder.starts_with(trace::ABS_PREFIX);
    let separator = if cfg!(windows) && is_outside {
        '\\'
    } else {
        '/'
    };
    format!("{folder}{separator}{name}")
}

/// `path` as in [`one_case`]; `None` when no observation has it, such as a path in
/// the temp folder.
fn path_key(normalizer: &Normalizer, path: &Path) -> Option<String> {
    let log = TraceLog {
        opened: BTreeSet::from([path.to_string_lossy().into_owned()]),
        ..TraceLog::default()
    };
    let observed = normalizer.normalize(&log).observations;
    observed.first().map(|found| one_case(found.path()))
}

/// One package that was built in this run.
#[derive(Debug)]
struct BuiltPackage {
    /// The folder of its project, as in [`TestUnit::project_dir`].
    project_dir: String,
    package: String,
    /// What the crates of the build were made from, without the sources of the
    /// test programs; `None` when not all of it is known.
    inputs: Option<ObservedInputs>,
    /// The files that say which toolchain built. The units of the same project
    /// have the toolchain in their record.
    toolchain: Option<ObservedInputs>,
}

/// One crate or one build script that made files in this run.
#[derive(Debug)]
struct Maker {
    /// A file that only this crate has, or the folder of the build script.
    id: String,
    /// The builds that reported it, as indices of [`CargoOutputs::builds`].
    builds: BTreeSet<usize>,
    /// The sources of a test program.
    sources: BTreeSet<Observation>,
    /// False when more sources may exist.
    is_known: bool,
}

/// Adds `maker` to those of one path; the same crate stands there once, however
/// many builds reported it.
fn add_maker(makers: &mut Vec<Maker>, maker: Maker) {
    match makers.iter_mut().find(|known| known.id == maker.id) {
        Some(known) => {
            known.builds.extend(maker.builds);
            known.sources.extend(maker.sources);
            known.is_known &= maker.is_known;
        }
        None => makers.push(maker),
    }
}

/// What cargo made in the builds of one run, and from what (T-376, DEC-086). It
/// decides which observations of a unit are replaced by the inputs of a build,
/// see [`CargoOutputs::judge`].
///
/// Known are the files of every crate that cargo reported (the program or library
/// with its `.d` and `.pdb` file and its hard links), the output folders of the
/// build scripts, and the folders above them up to the target folder. Every other
/// path in a target folder counts by content.
///
/// A unit of another stack can load a Rust library that no build of this run
/// made, such as a Flutter test with FFI. Then `cargo metadata` and the dep-info
/// files in the target folder tell what it was built from
/// ([`Workspace::inputs_of`]).
#[derive(Debug)]
pub struct CargoOutputs<'a> {
    root: &'a Path,
    universe: &'a FileUniverse,
    rust_args: &'a [String],
    /// The folders of the cargo workspaces in the repository.
    workspace_dirs: Vec<PathBuf>,
    /// The same workspaces, read when the first unit needs them.
    workspaces: OnceCell<Vec<Workspace>>,
    /// What each program or library that [`CargoOutputs::workspaces`] was asked
    /// about was built from.
    libraries: RefCell<BTreeMap<String, Option<Rc<ObservedInputs>>>>,
    builds: Vec<BuiltPackage>,
    /// The folders cargo built in.
    targets: BTreeSet<String>,
    /// Folder -> [`crate_stem`] of a file in it -> the crates that have such
    /// files. All paths here are as in [`one_case`].
    files: BTreeMap<String, BTreeMap<String, Vec<Maker>>>,
    /// The output folders of build scripts.
    out_dirs: BTreeMap<String, Vec<Maker>>,
    /// The folders that cargo made.
    folders: BTreeSet<String>,
    /// The files that cargo keeps for itself.
    own_files: BTreeSet<String>,
    /// The programs and libraries read so far, each with its time and size then.
    contents: RefCell<BTreeMap<PathBuf, KnownContent>>,
}

/// Time and size of a file, and its content if that could be judged.
type KnownContent = ((SystemTime, u64), Option<Rc<FileContent>>);

/// What the observations of one unit say about the outputs of cargo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JudgedOutputs {
    /// The observations of files and folders that cargo made.
    pub made: BTreeSet<Observation>,
    /// What the opened ones were built from, as far as another package of this
    /// run or an earlier build made them. The unit's own inputs
    /// ([`RustBuild::unit_inputs`]) hold what its package was built from.
    pub built_from: BTreeSet<Observation>,
    /// Those of `built_from` that say that a path did not exist for the build.
    pub missing: BTreeSet<Observation>,
    /// The listings of folders that cargo made. Their digest tells whether they
    /// show anything else, see [`CargoOutputs::settle`].
    pub listed: BTreeSet<Observation>,
}

impl JudgedOutputs {
    /// The observations that count by content, of a unit that observed `observed`.
    pub fn inputs<'j>(
        &'j self,
        observed: &'j BTreeSet<Observation>,
    ) -> impl Iterator<Item = &'j Observation> {
        let all = observed.iter().chain(&self.built_from);
        all.filter(|observation| !self.made.contains(observation))
    }

    /// True when `observation` is one of [`JudgedOutputs::inputs`].
    pub fn is_input(&self, observation: &Observation, observed: &BTreeSet<Observation>) -> bool {
        (observed.contains(observation) || self.built_from.contains(observation))
            && !self.made.contains(observation)
    }

    fn add(&mut self, inputs: &ObservedInputs) {
        self.built_from.extend(inputs.all.iter().cloned());
        self.missing.extend(inputs.missing.iter().cloned());
    }
}

impl<'a> CargoOutputs<'a> {
    /// For a run in the repository at `root` with `projects`, before any build.
    /// `universe` holds the files git lists, `rust_args` are the cargo options of
    /// `[test_select] rust_args`.
    pub fn new(
        root: &'a Path,
        projects: &[Project],
        universe: &'a FileUniverse,
        rust_args: &'a [String],
    ) -> Self {
        let rust = projects
            .iter()
            .filter(|project| project.stack == Stack::Rust);
        Self {
            root,
            universe,
            rust_args,
            workspace_dirs: rust.map(|project| project_cwd(root, project)).collect(),
            workspaces: OnceCell::new(),
            libraries: RefCell::default(),
            builds: Vec::new(),
            targets: BTreeSet::new(),
            files: BTreeMap::new(),
            out_dirs: BTreeMap::new(),
            folders: BTreeSet::new(),
            own_files: BTreeSet::new(),
            contents: RefCell::default(),
        }
    }

    /// Adds what cargo reported in `build`, a build of `project`.
    pub fn add(&mut self, normalizer: &Normalizer, project: &Project, build: &RustBuild) {
        let targets: BTreeSet<String> = build
            .target_dirs
            .iter()
            .filter_map(|dir| path_key(normalizer, dir))
            .collect();
        self.targets.extend(targets.iter().cloned());
        for (name, package) in &build.packages {
            if package.failed.is_some() {
                continue;
            }
            let mut inputs = BuildInputs {
                files: package.shared.clone(),
                untraceable: package.untraceable.clone(),
                ..BuildInputs::default()
            };
            inputs.add(&package.scripts);
            inputs.add(&build.config);
            let manifests = package.binaries.values().map(|binary| &binary.manifest);
            inputs.files.extend(manifests.cloned());
            let index = self.builds.len();
            self.builds.push(BuiltPackage {
                project_dir: project.dir.clone(),
                package: name.clone(),
                inputs: inputs.observed(normalizer),
                toolchain: build.toolchain.observed(normalizer),
            });
            for output in &package.outputs {
                self.add_crate(normalizer, &targets, index, output);
            }
            let out_dirs = package.out_dirs.iter();
            for dir in out_dirs.filter_map(|dir| path_key(normalizer, dir)) {
                if self.add_folders(&targets, &dir) {
                    let maker = Maker {
                        id: dir.clone(),
                        builds: BTreeSet::from([index]),
                        sources: BTreeSet::new(),
                        is_known: true,
                    };
                    add_maker(self.out_dirs.entry(dir).or_default(), maker);
                }
            }
        }
    }

    /// Adds the files of one crate that the build `index` reported.
    fn add_crate(
        &mut self,
        normalizer: &Normalizer,
        targets: &BTreeSet<String>,
        index: usize,
        output: &CrateOutput,
    ) {
        let files: Vec<String> = output
            .files
            .iter()
            .filter_map(|file| path_key(normalizer, file))
            .collect();
        // The dep-info file comes last. Only one crate has it, while two builds
        // can put their program at the same place.
        let Some(id) = files.last() else {
            return;
        };
        let sources = BuildInputs {
            files: output.sources.clone(),
            ..BuildInputs::default()
        };
        let sources = sources.observed(normalizer);
        for file in &files {
            let Some((folder, name)) = file.rsplit_once(SEPARATORS) else {
                continue;
            };
            let Some(stem) = crate_stem(name) else {
                continue;
            };
            if !self.add_folders(targets, folder) {
                continue;
            }
            let maker = Maker {
                id: id.clone(),
                builds: BTreeSet::from([index]),
                sources: sources.clone().unwrap_or_default().all,
                is_known: output.is_known && sources.is_some(),
            };
            let in_folder = self.files.entry(folder.to_string()).or_default();
            add_maker(in_folder.entry(stem.to_string()).or_default(), maker);
        }
    }

    /// Notes that cargo made `folder` and those above it up to the one of
    /// `targets` that holds it, with the folders and files cargo always puts
    /// there. False when it lies in none of them.
    fn add_folders(&mut self, targets: &BTreeSet<String>, folder: &str) -> bool {
        let found = targets.iter().find_map(|target| {
            let below = folder.strip_prefix(target.as_str())?;
            (below.is_empty() || below.starts_with(SEPARATORS)).then_some((target, below))
        });
        let Some((target, below)) = found else {
            return false;
        };
        self.folders.insert(target.clone());
        // `CARGO_TARGET_TMPDIR`.
        self.folders.insert(entry_key(target, "tmp"));
        for name in [CACHEDIR_TAG, ".rustc_info.json"] {
            self.own_files.insert(entry_key(target, &one_case(name)));
        }
        // `<profile>` or `<triple>/<profile>`, then a folder of cargo or nothing.
        let names = below.split(SEPARATORS).filter(|name| !name.is_empty());
        let names: Vec<&str> = names.collect();
        let is_known = |name: &&str| PROFILE_FOLDERS.contains(name);
        let profile = names.iter().position(is_known).unwrap_or(names.len());
        let mut folder = target.clone();
        for (above, name) in names.iter().enumerate() {
            folder = entry_key(&folder, name);
            self.folders.insert(folder.clone());
            if above + 1 == profile {
                let folders = PROFILE_FOLDERS.map(|name| entry_key(&folder, name));
                self.folders.extend(folders);
                let files = PROFILE_FILES.map(|name| entry_key(&folder, name));
                self.own_files.extend(files);
            }
        }
        true
    }

    /// Who made the path `key`: crates or build scripts, or nobody in particular
    /// for a folder and a file that cargo keeps for itself. `None` when no build
    /// of this run made it.
    fn makers(&self, key: &str) -> Option<&[Maker]> {
        if !self.targets.iter().any(|target| key.starts_with(target)) {
            return None;
        }
        if let Some((folder, name)) = key.rsplit_once(SEPARATORS)
            && let Some(stem) = crate_stem(name)
            && let Some(makers) = self.files.get(folder).and_then(|stems| stems.get(stem))
        {
            return Some(makers);
        }
        let mut dir = key;
        loop {
            if let Some(makers) = self.out_dirs.get(dir) {
                return Some(makers);
            }
            match dir.rsplit_once(SEPARATORS) {
                Some((above, _)) => dir = above,
                None => break,
            }
        }
        (self.folders.contains(key) || self.own_files.contains(key)).then_some(&[])
    }

    /// Finds the outputs of cargo among `observations`, what `unit` observed with
    /// its own inputs, and what they were built from.
    ///
    /// An output whose inputs are not all known is not judged, so it counts by
    /// content. A path that the unit wrote or did not find is left as it is.
    pub fn judge(
        &self,
        normalizer: &Normalizer,
        unit: &TestUnit,
        observations: &BTreeSet<Observation>,
    ) -> JudgedOutputs {
        let mut judged = JudgedOutputs::default();
        if self.workspace_dirs.is_empty() {
            return judged;
        }
        let mut added: BTreeSet<usize> = BTreeSet::new();
        // What a build read can be the output of another one, such as a source that
        // a build script writes.
        let mut queue: Vec<&Observation> = observations.iter().collect();
        while let Some(observation) = queue.pop() {
            let is_listing = observation.pattern().is_some();
            if !is_listing && !matches!(observation, Observation::Read(_)) {
                continue;
            }
            let Some(makers) = self.makers(&one_case(observation.path())) else {
                if !is_listing
                    && unit.stack != Stack::Rust
                    && let Some(inputs) = self.inputs_of_library(normalizer, observation.path())
                {
                    judged.made.insert(observation.clone());
                    judged.add(&inputs);
                }
                continue;
            };
            if is_listing && makers.is_empty() {
                judged.listed.insert(observation.clone());
                continue;
            }
            let Some(builds) = self.builds_behind(makers, unit) else {
                continue;
            };
            judged.made.insert(observation.clone());
            let sources = makers.iter().flat_map(|maker| &maker.sources);
            for source in sources {
                if judged.built_from.insert(source.clone()) {
                    queue.push(source);
                }
            }
            for (index, inputs) in builds {
                if added.insert(index) {
                    for inputs in inputs {
                        judged.add(inputs);
                        queue.extend(&inputs.all);
                    }
                }
            }
        }
        judged
    }

    /// The builds whose inputs `unit` needs besides its own when it opened what
    /// `makers` made, by index: for each maker the one with the fewest inputs, and
    /// none for a maker that the unit's own package was built with. `None` when the
    /// inputs of a maker are not all known.
    fn builds_behind(
        &self,
        makers: &[Maker],
        unit: &TestUnit,
    ) -> Option<Vec<(usize, Vec<&ObservedInputs>)>> {
        let is_same_project = |build: &BuiltPackage| {
            unit.stack == Stack::Rust && build.project_dir == unit.project_dir
        };
        let mut behind = Vec::new();
        for maker in makers {
            if !maker.is_known {
                return None;
            }
            let builds = maker
                .builds
                .iter()
                .filter_map(|index| Some((*index, self.builds.get(*index)?)));
            let is_own = |(_, build): (usize, &BuiltPackage)| {
                is_same_project(build) && build.package == unit.run.package
            };
            if builds.clone().any(is_own) {
                continue;
            }
            let known = builds.filter_map(|(index, build)| {
                let mut inputs = vec![build.inputs.as_ref()?];
                if !is_same_project(build) {
                    inputs.push(build.toolchain.as_ref()?);
                }
                Some((index, inputs))
            });
            let len = |inputs: &[&ObservedInputs]| -> usize {
                inputs.iter().map(|inputs| inputs.all.len()).sum()
            };
            behind.push(known.min_by_key(|(_, inputs)| len(inputs))?);
        }
        Some(behind)
    }

    /// Completes the digests of a unit: `observations` holds what
    /// [`JudgedOutputs::inputs`] gives. What cargo made is recorded as
    /// [`trace::OUTPUT`], so the record still names it, and a listing that shows
    /// nothing but outputs of cargo is left out: the folder is missing after
    /// `cargo clean`.
    pub fn settle(&self, judged: &JudgedOutputs, observations: &mut BTreeMap<Observation, String>) {
        observations.retain(|observation, digest| {
            !judged.listed.contains(observation) || !self.shows_only_outputs(observation, digest)
        });
        let made = judged.made.iter();
        observations.extend(
            made.filter(|observation| observation.pattern().is_none())
                .map(|observation| (observation.clone(), trace::OUTPUT.to_string())),
        );
    }

    /// True when the listing `listed` with the digest `digest` found only what
    /// cargo made, or nothing that counts, such as what git ignores.
    fn shows_only_outputs(&self, listed: &Observation, digest: &str) -> bool {
        if trace::is_empty_listing(digest) {
            return true;
        }
        let Some(pattern) = listed.pattern() else {
            return false;
        };
        let Ok(mut entries) = fs::read_dir(self.on_disk(listed.path())) else {
            return false;
        };
        let folder = one_case(listed.path());
        entries.all(|entry| {
            entry.is_ok_and(|entry| {
                let name = one_case(&entry.file_name().to_string_lossy());
                !trace::search_finds(pattern, &entry.path())
                    || self.makers(&entry_key(&folder, &name)).is_some()
            })
        })
    }

    /// The path of an observation on disk.
    fn on_disk(&self, path: &str) -> PathBuf {
        match path.strip_prefix(trace::ABS_PREFIX) {
            Some(outside) => PathBuf::from(outside),
            None => self.root.join(path),
        }
    }

    /// What the program or library `path`, which no build of this run made, was
    /// built from, when it is one of a workspace in the repository and the target
    /// folder still tells.
    fn inputs_of_library(&self, normalizer: &Normalizer, path: &str) -> Option<Rc<ObservedInputs>> {
        let file = self.on_disk(path);
        let name = one_case(&file.file_name()?.to_string_lossy());
        let endings = [env::consts::DLL_SUFFIX, env::consts::EXE_SUFFIX];
        if !endings.iter().any(|ending| name.ends_with(ending)) {
            return None;
        }
        if let Some(known) = self.libraries.borrow().get(path) {
            return known.clone();
        }
        // Cargo is asked only about a file in what looks like a profile folder.
        let is_built = |folder: &Path| {
            let mut made = ["build", "deps"].iter();
            made.any(|name| folder.join(name).is_dir())
        };
        let inputs = file
            .parent()
            .filter(|folder| is_built(folder))
            .and_then(|_| {
                let workspaces = self.workspaces.get_or_init(|| {
                    let dirs = self.workspace_dirs.iter();
                    dirs.filter_map(|dir| Workspace::read(dir, self.rust_args))
                        .collect()
                });
                workspaces.iter().find_map(|workspace| {
                    workspace.inputs_of(&file, self.root, self.universe, self.rust_args)
                })
            });
        let inputs = inputs
            .and_then(|inputs| inputs.observed(normalizer))
            .map(Rc::new);
        let mut libraries = self.libraries.borrow_mut();
        libraries.insert(path.to_string(), inputs.clone());
        inputs
    }
}

// ------------------------------------------- a program that is still the same (T-403)

/// Starts a digest of [`ProgramPass::observations`] of a file that cargo made.
const MADE: &str = "made:";

/// Starts a digest of [`ProgramPass::observations`] of all names in a folder.
const NAMES: &str = "names:";

/// SHA-256 as lower-case hex.
fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A Windows program or library (PE file), as far as [`FileContent`] needs it. A
/// place is an offset in the file. A method gives `None` when the file does not have
/// the form it should have.
struct WindowsProgram<'a> {
    bytes: &'a [u8],
    /// The place of the header, after its signature.
    header: usize,
}

impl<'a> WindowsProgram<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let signature = Self { bytes, header: 0 }.long(0x3c)?;
        let header = signature + 4;
        (bytes.get(signature..header)? == b"PE\0\0").then_some(Self { bytes, header })
    }

    /// The number in the two bytes at `place`.
    fn short(&self, place: usize) -> Option<usize> {
        let bytes = self.bytes.get(place..place + 2)?.try_into().ok()?;
        Some(u16::from_le_bytes(bytes).into())
    }

    /// The number in the four bytes at `place`.
    fn long(&self, place: usize) -> Option<usize> {
        let bytes = self.bytes.get(place..place + 4)?.try_into().ok()?;
        usize::try_from(u32::from_le_bytes(bytes)).ok()
    }

    /// The place of what the system loads at `address`.
    fn place(&self, address: usize) -> Option<usize> {
        let sections = self.header + 20 + self.short(self.header + 16)?;
        (0..self.short(self.header + 2)?).find_map(|index| {
            let section = sections + 40 * index;
            let offset = address.checked_sub(self.long(section + 12)?)?;
            (offset < self.long(section + 16)?).then_some(self.long(section + 20)? + offset)
        })
    }

    /// Place and size of the table `index` that the header names; the inner `None`
    /// when the file has no such table.
    fn table(&self, index: usize) -> Option<Option<(usize, usize)>> {
        let header = self.header + 20;
        let tables = header
            + match self.short(header)? {
                0x10b => 96,
                0x20b => 112,
                _ => return None,
            };
        if index >= self.long(tables - 4)? {
            return Some(None);
        }
        let entry = tables + 8 * index;
        let (address, size) = (self.long(entry)?, self.long(entry + 4)?);
        if address == 0 || size == 0 {
            return Some(None);
        }
        Some(Some((self.place(address)?, size)))
    }

    /// The names of the dynamic libraries that the system loads with this file.
    fn libraries(&self) -> Option<Vec<String>> {
        let mut names = Vec::new();
        let Some((mut entry, _)) = self.table(1)? else {
            return Some(names);
        };
        loop {
            let address = self.long(entry + 12)?;
            if address == 0 {
                return Some(names);
            }
            let name = self.bytes.get(self.place(address)?..)?;
            let name = name.split(|byte| *byte == 0).next()?;
            names.push(String::from_utf8_lossy(name).into_owned());
            entry += 20;
        }
    }

    /// What differs each time the same code is linked (measured with the linker of
    /// Visual Studio): the time stamps of the header and of every debug entry, and
    /// the debug entry with the name and the new ID of the `.pdb` file.
    fn link_marks(&self) -> Option<Vec<Range<usize>>> {
        const ENTRY_SIZE: usize = 28;
        const PDB: usize = 2;
        // In the header and in an entry alike.
        let time_stamp = |start: usize| start + 4..start + 8;
        let mut marks = Vec::from([time_stamp(self.header)]);
        let (entries, size) = self.table(6)?.unwrap_or_default();
        for index in 0..size / ENTRY_SIZE {
            let entry = entries + ENTRY_SIZE * index;
            marks.push(time_stamp(entry));
            let (size, place) = (self.long(entry + 16)?, self.long(entry + 24)?);
            if self.long(entry + 12)? == PDB && self.bytes.get(place..place + 4)? == b"RSDS" {
                marks.push(place..place + size);
            }
        }
        Some(marks)
    }
}

/// When `path` was last written and how long it is.
fn file_state(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// What a file holds, for the comparison with a later build of it.
#[derive(Debug)]
struct FileContent {
    /// The digest of the file without the [`WindowsProgram::link_marks`].
    digest: String,
    /// See [`WindowsProgram::libraries`].
    libraries: Vec<String>,
}

impl FileContent {
    /// `None` when the file cannot be read or is a program of an unknown form.
    fn read(path: &Path) -> Option<Self> {
        let mut bytes = fs::read(path).ok()?;
        let mut libraries = Vec::new();
        let mut marks = Vec::new();
        if bytes.starts_with(b"MZ") {
            let program = WindowsProgram::read(&bytes)?;
            libraries = program.libraries()?;
            marks = program.link_marks()?;
        }
        for mark in marks {
            bytes.get_mut(mark)?.fill(0);
        }
        Some(Self {
            digest: sha256(&bytes),
            libraries,
        })
    }
}

/// The folders in which the system looks for the libraries of a program that runs
/// with `inputs` and `command`, after the folder of the program. Those of the system
/// and of the user are left out: no build writes there.
fn search_folders(inputs: &UnitInputs, command: &UnitCommand) -> Vec<PathBuf> {
    let folders = [&command.cwd].into_iter().chain(&inputs.library_dirs);
    folders.cloned().collect()
}

/// When the build scripts with the output folders `out_dirs` last ran; `None` when
/// that is not known.
fn script_times(out_dirs: &BTreeSet<PathBuf>) -> Option<String> {
    let times = out_dirs.iter().map(|dir| {
        let time = modified(&script_output_file(dir))?;
        let time = time.duration_since(UNIX_EPOCH).ok()?;
        Some(time.as_nanos().to_string())
    });
    Some(times.collect::<Option<Vec<_>>>()?.join(" "))
}

impl CargoOutputs<'_> {
    /// What the unit with `inputs` and `command` ran when it just passed. `ran` holds
    /// what it observed while it ran, `recorded` the observations of its new record,
    /// from which `ignore` left some out. `None` when something cannot be compared
    /// later; its sources then decide as before.
    ///
    /// `recorded` also has what the build read, and says nothing about the files that
    /// cargo made ([`trace::OUTPUT`]). Here only what the program itself saw counts,
    /// so these files count by content. Three things count as well that neither a
    /// trace nor its digests show, and for which the sources stood until now:
    ///
    /// - the dynamic libraries that a program is linked with: the system loads them
    ///   before the tracer starts ([`CargoOutputs::program_digest`]);
    /// - the names that git ignores in a folder, which a build script or cargo may
    ///   have made ([`CargoOutputs::names_digest`]);
    /// - the same names in a folder of the repository that the unit listed as a
    ///   whole. Other tests may write there at any time, so there it counts whether
    ///   a build script ran again ([`script_times`]).
    pub fn program_pass(
        &self,
        inputs: &UnitInputs,
        command: &UnitCommand,
        ran: &BTreeSet<Observation>,
        recorded: &BTreeMap<Observation, String>,
        ignore: &[String],
    ) -> Option<ProgramPass> {
        let folders = search_folders(inputs, command);
        let mut observations = BTreeMap::new();
        let mut scripts = None;
        for observation in ran {
            let path = observation.path();
            if ignoring_entry(path, ignore).is_some() {
                continue;
            }
            let is_made = self.makers(&one_case(path)).is_some();
            let in_repository = !observation.is_outside_repo();
            let digest = match observation {
                Observation::Listed(_) | Observation::Searched { .. } if is_made => {
                    self.names_digest(observation)?
                }
                Observation::Searched { .. } if in_repository => self.names_digest(observation)?,
                _ => {
                    if in_repository && observation.pattern().is_some() {
                        scripts = Some(script_times(&inputs.out_dirs)?);
                    }
                    let digest = recorded.get(observation)?;
                    let is_read = matches!(observation, Observation::Read(_));
                    if is_read && digest == trace::OUTPUT {
                        self.made_digest(path, &folders)?
                    } else {
                        digest.clone()
                    }
                }
            };
            observations.insert(observation.clone(), digest);
            // A source that the run also wrote is still an input in the record.
            let read = Observation::Read(path.to_string());
            if matches!(observation, Observation::Written(_))
                && let Some(digest) = recorded.get(&read)
                && digest != trace::OUTPUT
            {
                observations.insert(read, digest.clone());
            }
        }
        Some(ProgramPass {
            start: self.start_digest(inputs, command)?,
            scripts,
            observations: observations.into(),
        })
    }

    /// Compares `pass` with the build of this run, in which the unit has `inputs` and
    /// `command`. `None` when the unit would not run the same program in the same
    /// way, or would find another output of cargo. Else the observations that are
    /// left to compare: the unit need not run when they hold too.
    pub fn still_same(
        &self,
        pass: &ProgramPass,
        inputs: &UnitInputs,
        command: &UnitCommand,
    ) -> Option<Observations> {
        if pass.scripts.is_some() && pass.scripts != script_times(&inputs.out_dirs) {
            return None;
        }
        if self.start_digest(inputs, command)? != pass.start {
            return None;
        }
        let folders = search_folders(inputs, command);
        let mut rest = BTreeMap::new();
        for (observation, digest) in &pass.observations {
            let now = if digest.starts_with(NAMES) {
                self.names_digest(observation)?
            } else if digest.starts_with(MADE) {
                self.made_digest(observation.path(), &folders)?
            } else {
                rest.insert(observation.clone(), digest.clone());
                continue;
            };
            if now != *digest {
                return None;
            }
        }
        Some(rest.into())
    }

    /// The digest of the test program of `inputs` and of how `command` starts it:
    /// its arguments, its folder and its variables. Paths in the repository count
    /// from its root, so another worktree gets the same digest.
    fn start_digest(&self, inputs: &UnitInputs, command: &UnitCommand) -> Option<String> {
        let folders = search_folders(inputs, command);
        let program = self.program_digest(inputs.executable.as_ref()?, &folders)?;
        // With the separators of the system, as cargo writes its paths.
        let root: PathBuf = self.root.components().collect();
        let root = format!("{}{MAIN_SEPARATOR}", root.display());
        // The separator is for a value that is the root itself. No value holds a NUL.
        let from_root = |value: &OsStr| {
            let value = format!("{}{MAIN_SEPARATOR}", value.to_string_lossy());
            value.replace(&root, "\0")
        };
        let env = command.env.iter();
        let env: Vec<_> = env
            .map(|(name, value)| (name.to_string_lossy(), from_root(value)))
            .collect();
        let start = json!({
            "program": program,
            "command": from_root(OsStr::new(&command.command)),
            "folder": from_root(command.cwd.as_os_str()),
            "env": env,
        });
        Some(sha256(start.to_string().as_bytes()))
    }

    /// The digest of `path` of an observation, which a build of this run made. `None`
    /// when none did: the file on disk may then be older than its sources.
    fn made_digest(&self, path: &str, folders: &[PathBuf]) -> Option<String> {
        if self.makers(&one_case(path))?.is_empty() {
            // A folder, or a file that cargo keeps for itself.
            return Some(trace::OUTPUT.to_string());
        }
        let on_disk = self.on_disk(path);
        let digest = if on_disk.is_dir() {
            trace::DIR.to_string()
        } else {
            self.program_digest(&on_disk, folders)?
        };
        Some(format!("{MADE}{digest}"))
    }

    /// The digest of the file `program` and of the dynamic libraries that the system
    /// loads with it from its own folder or from `folders`, with the libraries that
    /// these need.
    fn program_digest(&self, program: &Path, folders: &[PathBuf]) -> Option<String> {
        let own = program.parent();
        let mut digests: BTreeMap<String, String> = BTreeMap::new();
        let mut queue = vec![(String::new(), program.to_path_buf())];
        while let Some((name, path)) = queue.pop() {
            let content = self.content(&path)?;
            digests.insert(name, content.digest.clone());
            for library in &content.libraries {
                let library = one_case(library);
                if digests.contains_key(&library) {
                    continue;
                }
                let places = own.into_iter().chain(folders.iter().map(PathBuf::as_path));
                let mut places = places.map(|folder| folder.join(&library));
                if let Some(found) = places.find(|place| place.is_file()) {
                    queue.push((library, found));
                }
            }
        }
        Some(sha256(json!(digests).to_string().as_bytes()))
    }

    /// Reads the files `programs` on several threads (at most the number of cores
    /// minus one), so that [`CargoOutputs::still_same`] answers from memory. Windows
    /// scans a new program when it is first read, which takes much longer than the
    /// reading itself (T-412). A file that is not read here is read when needed.
    pub fn read_ahead<'p>(&self, programs: impl IntoIterator<Item = &'p PathBuf>) {
        let programs: BTreeSet<&PathBuf> = programs.into_iter().collect();
        let known = self
            .contents
            .borrow()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        let new: Vec<&PathBuf> = programs
            .into_iter()
            .filter(|path| !known.contains(*path))
            .collect();
        let cores = thread::available_parallelism().map_or(1, usize::from);
        let threads = cores.saturating_sub(1).clamp(1, new.len().max(1));
        let next = AtomicUsize::new(0);
        let read = || {
            let mut found = Vec::new();
            while let Some(path) = new.get(next.fetch_add(1, Ordering::Relaxed)) {
                // The state is taken first: a file that changes meanwhile is read again.
                if let Some(state) = file_state(path) {
                    found.push(((*path).clone(), state, FileContent::read(path)));
                }
            }
            found
        };
        let found: Vec<_> = thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .filter_map(|_| thread::Builder::new().spawn_scoped(scope, read).ok())
                .collect();
            let results = handles.into_iter().filter_map(|handle| handle.join().ok());
            results.flatten().collect()
        });
        let mut contents = self.contents.borrow_mut();
        for (path, state, content) in found {
            contents.insert(path, (state, content.map(Rc::new)));
        }
    }

    /// The content of the file `path`, read again only when it changed.
    fn content(&self, path: &Path) -> Option<Rc<FileContent>> {
        let state = file_state(path)?;
        if let Some((known, content)) = self.contents.borrow().get(path)
            && *known == state
        {
            return content.clone();
        }
        let content = FileContent::read(path).map(Rc::new);
        let mut contents = self.contents.borrow_mut();
        contents.insert(path.to_path_buf(), (state, content.clone()));
        content
    }

    /// The digest of all names that `listed` finds now, also of those that git
    /// ignores.
    fn names_digest(&self, listed: &Observation) -> Option<String> {
        let pattern = listed.pattern()?;
        let entries = match fs::read_dir(self.on_disk(listed.path())) {
            Ok(entries) => entries,
            Err(error) if is_missing(&error) => {
                return Some(format!("{NAMES}{}", trace::ABSENT));
            }
            Err(_) => return None,
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.ok()?;
            if trace::search_finds(pattern, &entry.path()) {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        Some(format!("{NAMES}{}", sha256(names.join("\0").as_bytes())))
    }
}

/// A cargo workspace of the repository, for the programs and libraries that no
/// build of this run made.
#[derive(Debug)]
struct Workspace {
    /// The folder of its `Cargo.toml`.
    dir: PathBuf,
    /// Its target folder, as by [`place_of`].
    target: PathBuf,
    /// What `cargo metadata` says.
    metadata: Value,
}

impl Workspace {
    /// The workspace in `dir`; `None` when `cargo metadata` fails.
    fn read(dir: &Path, rust_args: &[String]) -> Option<Self> {
        let metadata = cargo_metadata(dir, rust_args).ok()?;
        let target = place_of(Path::new(text(&metadata, "target_directory")?));
        Some(Self {
            dir: dir.to_path_buf(),
            target,
            metadata,
        })
    }

    /// What `file` was built from, when it is the program or the dynamic library of
    /// a package of this workspace and lies in a profile folder of its target
    /// folder: the sources in the dep-info files of its crate and of the libraries
    /// of the local packages it uses, what their build scripts read, the manifests,
    /// `Cargo.lock`, cargo's settings and the toolchain.
    ///
    /// `None` when one of these is not known, and when one of the files is newer
    /// than the build: then `file` is not what cargo would build from them now.
    fn inputs_of(
        &self,
        file: &Path,
        root: &Path,
        universe: &FileUniverse,
        rust_args: &[String],
    ) -> Option<BuildInputs> {
        let profile = file.parent()?;
        if !place_of(profile).starts_with(&self.target) {
            return None;
        }
        let own = self.package_of(file)?;
        let packages = local_packages(&self.metadata, own, false).ok()?;
        let package = packages.first()?;
        let dep_info = compiled_dep_info(&package.name, file)?;
        // The compiler writes it before it makes the program.
        let built = modified(file)?.min(modified(&dep_info)?);

        let mut inputs = cargo_config(&self.dir, rust_args);
        let sysroot = rustc_output(&self.dir, &["--print", "sysroot"])?;
        let sysroot = Path::new(sysroot.trim());
        inputs.add(&toolchain_inputs(&self.dir, Some(sysroot)));
        inputs.files.insert(self.dir.join("Cargo.toml"));
        inputs.files.insert(self.dir.join("Cargo.lock"));
        let mut out_dirs = Vec::new();
        let mut dep_infos = vec![(package.manifest.parent()?, dep_info)];
        for package in &packages {
            let dir = package.manifest.parent()?;
            inputs.files.insert(package.manifest.clone());
            let found = BuiltFiles::of(profile, &package.name);
            if let Some(library) = &package.library {
                dep_infos.extend(found.dep_infos_of(library)?.map(|path| (dir, path)));
            }
            if package.has_script {
                // Cargo names it `build-script-<file>`.
                let script = found.dep_infos_of("build_script")?;
                dep_infos.extend(script.map(|path| (dir, path)));
                if found.out_dirs.is_empty() {
                    return None;
                }
                for out_dir in found.out_dirs {
                    let named = rerun_paths(&script_output(&out_dir).ok()?);
                    let mut finder = InputFinder::new(root, dir, &out_dir, &mut inputs);
                    match named {
                        Some(paths) => paths.iter().for_each(|path| finder.add(&dir.join(path))),
                        None => finder.add_package(universe, dir),
                    }
                    out_dirs.push(place_of(&out_dir));
                }
            }
        }
        for (dir, path) in dep_infos {
            inputs
                .files
                .extend(read_dep_info(&path, &[&self.dir, dir]).ok()?);
        }
        // What a build script wrote is known by what the script reads.
        inputs.files.retain(|file| {
            let place = place_of(file);
            !out_dirs.iter().any(|dir| place.starts_with(dir))
        });
        let is_newer = |file: &PathBuf| modified(file).is_some_and(|time| time > built);
        (!inputs.files.iter().any(is_newer)).then_some(inputs)
    }

    /// The id of the only package of the workspace with a program or a dynamic
    /// library that cargo gives the name of `file`.
    fn package_of(&self, file: &Path) -> Option<&str> {
        let name = one_case(&file.file_name()?.to_string_lossy());
        let is_library = name.ends_with(env::consts::DLL_SUFFIX);
        let stem = crate_stem(&name)?;
        let makes_file = |target: &Value| {
            let made = text(target, "name").unwrap_or_default();
            let mut kinds = items(target, "kind").filter_map(Value::as_str);
            if is_library {
                kinds.any(|kind| matches!(kind, "cdylib" | "dylib"))
                    && one_case(&made.replace('-', "_")) == stem
            } else {
                kinds.any(|kind| kind == "bin") && one_case(made) == stem
            }
        };
        let members: Vec<&Value> = items(&self.metadata, "workspace_members").collect();
        let mut found = items(&self.metadata, "packages")
            .filter(|package| items(package, "targets").any(makes_file))
            .filter_map(|package| text(package, "id"))
            .filter(|id| members.iter().any(|member| *member == id));
        let only = found.next()?;
        found.next().is_none().then_some(only)
    }
}

/// What the builds of one package left in a profile folder.
struct BuiltFiles {
    /// The dep-info files in the folders of the package and in `deps`, where all
    /// packages have theirs.
    dep_infos: Vec<PathBuf>,
    /// The output folders of its build script, with what the script printed.
    out_dirs: Vec<PathBuf>,
}

impl BuiltFiles {
    fn of(profile: &Path, package: &str) -> Self {
        let build = profile.join("build");
        // `<package>/<hash>` since cargo 1.100, `<package>-<hash>` before.
        let mut folders = entries(&build.join(package));
        folders.extend(entries(&build).into_iter().filter(|folder| {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            let hash = name
                .strip_prefix(package)
                .and_then(|rest| rest.strip_prefix('-'));
            hash.is_some_and(|hash| !hash.contains('-'))
        }));
        let out_dirs: Vec<PathBuf> = folders.iter().map(|folder| folder.join("out")).collect();
        let dirs = folders.iter().chain(&out_dirs);
        let dep_infos = dirs
            .chain([&profile.join("deps")])
            .flat_map(|dir| entries(dir))
            .filter(|path| path.extension().is_some_and(|ending| ending == "d"))
            .collect();
        Self {
            dep_infos,
            out_dirs: out_dirs
                .into_iter()
                .filter(|dir| script_output(dir).is_ok())
                .collect(),
        }
    }

    /// The dep-info files of every build of the crate `name`; `None` when there is
    /// none. Which build a program was linked with is not known, so all count.
    fn dep_infos_of(&self, name: &str) -> Option<impl Iterator<Item = PathBuf>> {
        let found: Vec<PathBuf> = self
            .dep_infos
            .iter()
            .filter(|path| {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                stem.strip_prefix(name).is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with('-') || name == "build_script"
                })
            })
            .cloned()
            .collect();
        (!found.is_empty()).then(|| found.into_iter())
    }
}

/// The compiler's own dep-info file of `file`, a program or a dynamic library of
/// `package` in a profile folder: the one beside the file it is a hard link of,
/// else beside one with the same content.
fn compiled_dep_info(package: &str, file: &Path) -> Option<PathBuf> {
    let compiled = compiled_files(Some(package), file);
    let linked: Vec<&PathBuf> = compiled
        .iter()
        .filter(|path| is_same_file(file, path).unwrap_or(false))
        .collect();
    if !linked.is_empty() {
        return common_dep_info(&linked);
    }
    let content = fs::read(file).ok()?;
    let copies: Vec<&PathBuf> = compiled
        .iter()
        .filter(|path| fs::read(path).is_ok_and(|other| other == content))
        .collect();
    common_dep_info(&copies)
}

/// When `path` was last changed.
fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// The files that say which toolchain builds in `cwd`: `rust-toolchain.toml` and
/// `rust-toolchain` there and in every folder above, the settings of rustup, and
/// the compiler of the toolchain in `sysroot`. A unit of the same project has the
/// toolchain in its record; for any other one a new compiler is a changed file.
fn toolchain_inputs(cwd: &Path, sysroot: Option<&Path>) -> BuildInputs {
    let rustup = env::var_os("RUSTUP_HOME")
        .filter(|home| !home.is_empty())
        .map(|home| cwd.join(home))
        .or_else(|| env::home_dir().map(|home| home.join(".rustup")));
    let files = ["rust-toolchain.toml", "rust-toolchain"];
    let (files, absent) = cwd
        .ancestors()
        .flat_map(|dir| files.map(|name| dir.join(name)))
        .chain(rustup.map(|home| home.join("settings.toml")))
        .partition(|path| path.is_file());
    let mut inputs = BuildInputs {
        files,
        absent,
        ..BuildInputs::default()
    };
    let compiler = format!("rustc{}", env::consts::EXE_SUFFIX);
    match sysroot.map(|dir| dir.join("bin").join(compiler)) {
        Some(compiler) if compiler.is_file() => {
            inputs.files.insert(compiler);
        }
        _ => inputs.untraceable = Some("the compiler of the toolchain is not known".to_string()),
    }
    inputs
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
    fn args(&self, project: &Project, pkg: &str) -> Vec<String> {
        let mut args = Vec::new();
        push_pkg(&mut args, project, pkg);
        if self.lib {
            args.push("--lib".to_string());
        }
        for (kind, _, names) in self.named() {
            for name in names {
                args.push(format!("--{kind}"));
                args.push(name.clone());
            }
        }
        args
    }

    /// The names of each kind with the flag for one target (without `--`) and
    /// the flag for all targets of the kind.
    fn named(&self) -> [(&'static str, &'static str, &BTreeSet<String>); 4] {
        [
            ("test", "--tests", &self.tests),
            ("bin", "--bins", &self.bins),
            ("example", "--examples", &self.examples),
            ("bench", "--benches", &self.benches),
        ]
    }

    /// The [`unit_key`] of every target.
    fn keys(&self) -> impl Iterator<Item = (String, String)> {
        let lib = self.lib.then(|| ("lib".to_string(), String::new()));
        let named = self.named().into_iter().flat_map(|(kind, _, names)| {
            names
                .iter()
                .map(move |name| (kind.to_string(), name.clone()))
        });
        lib.into_iter().chain(named)
    }

    /// Adds the targets of another package; a name that both have counts once.
    fn merge(&mut self, other: Self) {
        self.lib |= other.lib;
        self.tests.extend(other.tests);
        self.bins.extend(other.bins);
        self.examples.extend(other.examples);
        self.benches.extend(other.benches);
    }
}

/// The arguments of the one `cargo` call that builds the selected non-doc targets
/// of `units` in all packages of their workspace.
///
/// It names no package: the features of a shared crate depend on the packages in
/// the call, so with a list of them cargo would compile it again whenever the
/// selection changes. `--workspace` gives the same features every time.
/// `--no-fail-fast` builds everything that does not need a broken crate, and only
/// with `json` do the messages of the compiler name their package.
///
/// The names of a kind give way to the flag for all of its targets, the longest
/// list first, while the command is longer than [`MAX_BUILD_COMMAND_LEN`].
pub fn workspace_build_args(units: &[&TestUnit], rust_args: &[String]) -> Vec<String> {
    let mut args = cargo_test(rust_args);
    args.extend(["--workspace", "--no-run"].map(str::to_string));
    // Cargo refuses the option twice.
    if !args.iter().any(|arg| arg == "--no-fail-fast") {
        args.push("--no-fail-fast".to_string());
    }
    args.push("--message-format=json".to_string());
    let mut targets = PackageTargets::default();
    for (_, of_package) in group_targets(units) {
        targets.merge(of_package);
    }
    if targets.lib {
        args.push("--lib".to_string());
    }
    // A space and two quotes for each argument.
    let length = |args: &[String]| args.iter().map(|arg| arg.len() + 3).sum::<usize>();
    let mut kinds: Vec<(&str, Vec<String>)> = targets
        .named()
        .into_iter()
        .map(|(kind, all, names)| {
            let named = names
                .iter()
                .flat_map(|name| [format!("--{kind}"), name.clone()]);
            (all, named.collect())
        })
        .collect();
    let mut total = "cargo".len() + length(&args);
    total += kinds.iter().map(|(_, named)| length(named)).sum::<usize>();
    while total > MAX_BUILD_COMMAND_LEN {
        let longest = kinds
            .iter_mut()
            .filter(|(_, named)| named.len() > 1)
            .max_by_key(|(_, named)| length(named));
        let Some((all, named)) = longest else {
            break;
        };
        total -= length(named);
        *named = vec![(*all).to_string()];
        total += length(named);
    }
    args.extend(kinds.into_iter().flat_map(|(_, named)| named));
    args
}

/// The ids of the packages for which the JSON lines `stdout` of a cargo call hold
/// an error of the compiler.
fn packages_with_errors(stdout: &str) -> BTreeSet<String> {
    let messages = stdout.lines().filter_map(compiler_message);
    messages
        .filter(|found| found.pointer("/message/level").and_then(Value::as_str) == Some("error"))
        .filter_map(|found| text(&found, "package_id").map(str::to_string))
        .collect()
}

/// The `compiler-message` in one line of cargo's JSON output.
fn compiler_message(line: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    (text(&value, "reason")? == "compiler-message").then_some(value)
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
    project: &Project,
    units: &[&TestUnit],
    rust_args: &[String],
    echo: Echo,
) -> Result<BTreeMap<String, f64>, PhaseError> {
    let mut failed_packages = BTreeMap::new();
    for (pkg, targets) in group_targets(units) {
        let mut args = cargo_test(rust_args);
        args.push("--no-run".to_string());
        args.extend(targets.args(project, &pkg));

        let started = Instant::now();
        let outcome = run_cargo(cwd, &args, echo)?;
        if !outcome.success {
            failed_packages.insert(pkg, started.elapsed().as_secs_f64());
        }
    }

    Ok(failed_packages)
}

/// The arguments of the one `cargo` call that runs the doc tests of a whole
/// workspace; like [`workspace_build_args`] it names no package, so that shared
/// crates keep their features. `None` when `rust_args` choose packages, or when
/// they make cargo leave out the lines that say which library it tests.
pub fn workspace_doc_args(rust_args: &[String]) -> Option<Vec<String>> {
    let is_in_the_way = |arg: &String| {
        let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        matches!(name, "--package" | "--exclude" | "--quiet" | "-q") || arg.starts_with("-p")
    };
    if rust_args.iter().any(is_in_the_way) {
        return None;
    }
    let mut args = cargo_test(rust_args);
    args.extend(["--workspace", "--doc"].map(str::to_string));
    // Cargo refuses the option twice.
    if !args.iter().any(|arg| arg == "--no-fail-fast") {
        args.push("--no-fail-fast".to_string());
    }
    Some(args)
}

/// The libraries with doc tests in `metadata`, what `cargo metadata` prints.
/// `None` when a package lies outside the workspace folder: the paths of its doc
/// tests are not relative to that folder.
fn doc_libraries(metadata: &Value) -> Option<Vec<DocLibrary>> {
    let root = Path::new(text(metadata, "workspace_root")?);
    let mut libraries = Vec::new();
    for package in member_packages(metadata) {
        let has_docs =
            |target: &&Value| target.get("doctest").and_then(Value::as_bool) == Some(true);
        let Some(library) = items(package, "targets").find(has_docs) else {
            continue;
        };
        let folder = Path::new(text(package, "manifest_path")?).parent()?;
        let names: Vec<_> = folder
            .strip_prefix(root)
            .ok()?
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect();
        libraries.push(DocLibrary {
            package: text(package, "name")?.to_string(),
            crate_name: text(library, "name")?.to_string(),
            folder: names.join("/"),
        });
    }
    Some(libraries)
}

/// Runs the doc units `units` of one workspace in one cargo call. Returns the
/// result of each by its id, with an equal share of the time; nothing when they
/// have to run one by one: there are fewer than two, one call cannot tell them
/// apart, or its output leaves a result open.
fn run_doc_units(
    cwd: &Path,
    units: &[&TestUnit],
    rust_args: &[String],
    echo: Echo,
) -> Result<BTreeMap<String, (DocResult, f64)>, PhaseError> {
    let one_by_one = BTreeMap::new();
    if units.len() < 2 || units.iter().any(|unit| !unit.run.args.is_empty()) {
        return Ok(one_by_one);
    }
    let Some(args) = workspace_doc_args(rust_args) else {
        return Ok(one_by_one);
    };
    let metadata = members_metadata(cwd, rust_args).ok();
    let Some(libraries) = metadata.as_ref().and_then(doc_libraries) else {
        return Ok(one_by_one);
    };
    let packages: Vec<&str> = units.iter().map(|unit| unit.run.package.as_str()).collect();
    let is_known = |package: &&str| libraries.iter().any(|library| library.package == *package);
    if has_same_crate_name(&libraries) || !packages.iter().all(is_known) {
        return Ok(one_by_one);
    }

    let count = units.len();
    let line = format!("Running the Rust doc tests of {count} packages in one call...\n");
    echo_bytes(echo, &line, true);
    let started = Instant::now();
    let outcome = run_cargo(cwd, &args, echo)?;
    let share = started.elapsed().as_secs_f64() / count as f64;
    let found = doc_results(
        &packages,
        &libraries,
        &outcome.stdout,
        &outcome.stderr,
        outcome.success,
    );
    let Some(found) = found else {
        let line = "The one call does not say for certain which doc tests passed, so they run one package at a time.\n";
        echo_bytes(echo, line, true);
        return Ok(one_by_one);
    };
    let ids = units.iter().map(|unit| unit.id.clone());
    Ok(ids
        .zip(found.into_iter().map(|result| (result, share)))
        .collect())
}

fn run_unit(
    cwd: &Path,
    project: &Project,
    unit: &TestUnit,
    rust_args: &[String],
    lib_test_cache: &mut BTreeMap<String, LibTests>,
    findings: &mut RunFindings,
    echo: Echo,
) -> Result<UnitResult, PhaseError> {
    let started = Instant::now();

    let passed = match unit.run.kind.as_str() {
        kind @ ("test" | "bin" | "example" | "bench") => {
            let mut args = cargo_test(rust_args);
            push_pkg(&mut args, project, &unit.run.package);
            args.push(format!("--{kind}"));
            args.push(unit.run.target.clone());
            args.extend(unit.run.args.iter().cloned());
            run_cargo(cwd, &args, echo)?.success
        }
        "doc" => {
            let mut args = cargo_test(rust_args);
            push_pkg(&mut args, project, &unit.run.package);
            args.push("--doc".to_string());
            args.extend(unit.run.args.iter().cloned());
            let outcome = run_cargo(cwd, &args, echo)?;
            if let Some(count) = count_tests_run(&outcome.stdout) {
                findings.doc_tests.insert(unit.id.clone(), count);
            }
            outcome.success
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
        push_pkg(&mut list_args, project, &unit.run.package);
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
    push_pkg(&mut args, project, &unit.run.package);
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

/// `-p package`, with the features that `cargo test --workspace` turns on for
/// it (GitHub #67), so that each call compiles what the workspace run does.
fn push_pkg(args: &mut Vec<String>, project: &Project, package: &str) {
    if !package.is_empty() {
        args.push("-p".to_string());
        args.push(package.to_string());
        if let Some(features) = project.workspace_features.get(package) {
            args.push("--features".to_string());
            args.push(features.join(","));
        }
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

/// Where cargo's stderr goes while phase reads its stdout.
fn stderr_sink(echo: Echo) -> Sink {
    match echo {
        Echo::Silent => Sink::None,
        Echo::Split | Echo::Stderr => Sink::Stderr,
    }
}

/// Where the JSON messages of cargo go: what the compiler said, as text to where
/// cargo's stderr goes.
fn diagnostics_sink(echo: Echo) -> Sink {
    match echo {
        Echo::Silent => Sink::None,
        Echo::Split | Echo::Stderr => Sink::Diagnostics,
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
    run_program_with_env(program, cwd, args, out_sink, err_sink, true, &[])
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
    run_program_with_env(program, cwd, args, out_sink, err_sink, false, &[])
}

/// [`run_program`] with the variables `env`, and without the session variables
/// when `strip_session` is set.
fn run_program_with_env(
    program: &Path,
    cwd: &Path,
    args: &[String],
    out_sink: Sink,
    err_sink: Sink,
    strip_session: bool,
    env: &[(OsString, OsString)],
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
    cmd.envs(env.iter().map(|(name, value)| (name, value)));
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
    /// The text of each `compiler-message` in cargo's JSON lines, to stderr.
    Diagnostics,
}

impl Sink {
    /// Writes the new part of `captured`, which starts at `shown`, and returns
    /// where the next one starts. Diagnostics wait for the end of their line.
    fn write_new(self, captured: &[u8], shown: usize) -> usize {
        let new = captured.get(shown..).unwrap_or_default();
        if !matches!(self, Self::Diagnostics) {
            self.write(new);
            return captured.len();
        }
        let Some(end) = new.iter().rposition(|byte| *byte == b'\n') else {
            return shown;
        };
        let lines = String::from_utf8_lossy(new.get(..end).unwrap_or_default());
        for message in lines.lines().filter_map(compiler_message) {
            let rendered = message.pointer("/message/rendered").and_then(Value::as_str);
            Self::Stderr.write(rendered.unwrap_or_default().as_bytes());
        }
        shown + end + 1
    }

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
            // Only whole lines can be read, see `write_new`.
            Self::Diagnostics => Ok(()),
        };
    }
}

fn pump<R: Read + Send + 'static>(mut source: R, sink: Sink) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut captured = Vec::new();
        let mut shown = 0;
        let mut chunk = [0u8; 8192];
        loop {
            match source.read(&mut chunk) {
                Ok(0) => return Ok(captured),
                Ok(read) => {
                    let bytes = chunk.get(..read).unwrap_or_default();
                    captured.extend_from_slice(bytes);
                    shown = sink.write_new(&captured, shown);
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
