//! Rust test runner for `phase test-changed` (T-181).
//!
//! Builds the selected Cargo targets once with `cargo test --no-run`, then
//! runs each selected [`TestUnit`] individually and prints a `PHASE-STEP`
//! line (T-162 format) after each unit.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::error::PhaseError;
use crate::runner::Echo;
use crate::select::{Project, StackRunner, TestUnit, UnitResult};

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs selected Rust test units using `cargo test`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RustRunner;

impl StackRunner for RustRunner {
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

        let cwd = project_cwd(root, project);

        // Step 1: Build selected non-doc targets once per package with `--no-run`.
        let failed_packages = build_selected_targets(&cwd, units, echo)?;

        // Cache `--lib -- --list --format terse` output per package so multiple
        // lib module units in the same package only list tests once.
        let mut lib_test_cache: BTreeMap<String, Vec<String>> = BTreeMap::new();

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

            let result = run_unit(&cwd, unit, &mut lib_test_cache, echo)?;
            emit_step(&result, echo);
            results.push(result);
        }

        Ok(results)
    }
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

/// Parses test names from `cargo test --lib -- --list --format terse` output
/// and filters them to those belonging to `mod_path`.
///
/// - When `mod_path` is empty, returns top-level tests (names without `::`).
/// - When `mod_path` is non-empty, returns tests whose name starts with
///   `"{mod_path}::"`.
pub fn filter_lib_tests(list_stdout: &str, mod_path: &str) -> Vec<String> {
    let prefix = if mod_path.is_empty() {
        None
    } else {
        Some(format!("{mod_path}::"))
    };

    list_stdout
        .lines()
        .filter_map(|line| line.trim().strip_suffix(": test"))
        .filter(|name| match &prefix {
            None => !name.contains("::"),
            Some(pfx) => name.starts_with(pfx.as_str()),
        })
        .map(str::to_string)
        .collect()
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
}

impl PackageTargets {
    fn is_empty(&self) -> bool {
        !self.lib && self.tests.is_empty() && self.bins.is_empty()
    }
}

/// Builds all selected non-doc targets once per package using `cargo test --no-run`.
///
/// Returns a map of `package_name -> build_seconds` for any package whose build
/// failed. A build failure causes every selected unit of that package to fail.
fn build_selected_targets(
    cwd: &Path,
    units: &[&TestUnit],
    echo: Echo,
) -> Result<BTreeMap<String, f64>, PhaseError> {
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
            // `--doc` cannot be combined with `--no-run` in Cargo; doc units
            // compile when `cargo test --doc` runs.
            _ => {}
        }
    }

    let mut failed_packages = BTreeMap::new();
    for (pkg, targets) in by_pkg {
        if targets.is_empty() {
            continue;
        }
        let mut args = vec!["test".to_string(), "--no-run".to_string()];
        if !pkg.is_empty() {
            args.push("-p".to_string());
            args.push(pkg.clone());
        }
        if targets.lib {
            args.push("--lib".to_string());
        }
        for test_name in &targets.tests {
            args.push("--test".to_string());
            args.push(test_name.clone());
        }
        for bin_name in &targets.bins {
            args.push("--bin".to_string());
            args.push(bin_name.clone());
        }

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
    unit: &TestUnit,
    lib_test_cache: &mut BTreeMap<String, Vec<String>>,
    echo: Echo,
) -> Result<UnitResult, PhaseError> {
    let started = Instant::now();

    let passed = match unit.run.kind.as_str() {
        "test" => {
            let mut args = vec!["test".to_string()];
            push_pkg(&mut args, &unit.run.package);
            args.push("--test".to_string());
            args.push(unit.run.target.clone());
            args.extend(unit.run.args.iter().cloned());
            run_cargo(cwd, &args, echo)?.success
        }
        "bin" => {
            let mut args = vec!["test".to_string()];
            push_pkg(&mut args, &unit.run.package);
            args.push("--bin".to_string());
            args.push(unit.run.target.clone());
            args.extend(unit.run.args.iter().cloned());
            run_cargo(cwd, &args, echo)?.success
        }
        "doc" => {
            let mut args = vec!["test".to_string()];
            push_pkg(&mut args, &unit.run.package);
            args.push("--doc".to_string());
            args.extend(unit.run.args.iter().cloned());
            run_cargo(cwd, &args, echo)?.success
        }
        "lib" => run_lib_unit(cwd, unit, lib_test_cache, echo)?,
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
    unit: &TestUnit,
    lib_test_cache: &mut BTreeMap<String, Vec<String>>,
    echo: Echo,
) -> Result<bool, PhaseError> {
    let all_tests = if let Some(cached) = lib_test_cache.get(&unit.run.package) {
        cached
    } else {
        let mut list_args = vec!["test".to_string()];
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
        let parsed: Vec<String> = list_out
            .stdout
            .lines()
            .filter_map(|line| line.trim().strip_suffix(": test"))
            .map(str::to_string)
            .collect();
        lib_test_cache.insert(unit.run.package.clone(), parsed);
        lib_test_cache
            .get(&unit.run.package)
            .ok_or_else(|| PhaseError::command_failed("lib test cache entry missing"))?
    };

    let matching: Vec<String> = filter_cached_lib_tests(all_tests, &unit.run.target);
    if matching.is_empty() {
        return Ok(true);
    }

    let mut args = vec!["test".to_string()];
    push_pkg(&mut args, &unit.run.package);
    args.push("--lib".to_string());
    args.push("--".to_string());
    args.push("--exact".to_string());
    args.extend(matching);
    args.extend(unit.run.args.iter().cloned());

    Ok(run_cargo(cwd, &args, echo)?.success)
}

fn filter_cached_lib_tests(all_tests: &[String], mod_path: &str) -> Vec<String> {
    if mod_path.is_empty() {
        all_tests
            .iter()
            .filter(|name| !name.contains("::"))
            .cloned()
            .collect()
    } else {
        let prefix = format!("{mod_path}::");
        all_tests
            .iter()
            .filter(|name| name.starts_with(prefix.as_str()))
            .cloned()
            .collect()
    }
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
    let mut cmd = Command::new("cargo");
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            PhaseError::prereq_missing("cargo is not installed or not on PATH")
                .with_hint("install Rust so `cargo` runs in a terminal")
        } else {
            PhaseError::from(err)
        }
    })?;

    let (out_sink, err_sink) = match echo {
        Echo::Silent => (Sink::None, Sink::None),
        Echo::Split => (Sink::Stdout, Sink::Stderr),
        Echo::Stderr => (Sink::Stderr, Sink::Stderr),
    };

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
            "reading the {stream} of `cargo` failed unexpectedly"
        ))),
    }
}
