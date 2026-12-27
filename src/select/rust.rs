//! Rust import graph for `phase test-changed` (T-180).
//!
//! Discovers Cargo workspaces and standalone packages from a [`FileUniverse`],
//! inspects `cargo metadata` (without building), walks each target's module
//! tree and path references, and computes conservative file dependencies per
//! test unit:
//!
//! - integration test targets: `rust:<pkg>:test:<name>`
//! - binary targets with `test = true`: `rust:<pkg>:bin:<name>`
//! - example targets with `test = true`: `rust:<pkg>:example:<name>`
//! - bench targets with `test = true`: `rust:<pkg>:bench:<name>`
//! - library doc tests: `rust:<pkg>:doc`
//! - library unit tests: `rust:<pkg>:lib` and `rust:<pkg>:lib:<module::path>`
//!
//! Any construct that can reach code without naming its file (inherent `impl`
//! of a foreign type, trait `impl` where neither trait nor type is local,
//! `#[macro_export]` / `macro_rules!`) makes that file a dependency of every
//! unit of the crate. Unresolvable constructs (non-literal `include*!`,
//! `#[ctor]`, `inventory::`, `linkme`, unparseable files) mark affected units
//! as [`Deps::Global`].
//!
//! A source file of a member package that no target reaches (such as a module a
//! macro declares) is in the project's `global_files`, so it counts for every
//! unit without a trace.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::error::PhaseError;
use crate::select::{
    Deps, FileUniverse, LeftOutTarget, Project, RunSpec, Stack, StackGraph, TestUnit, id_path,
    in_dir, normalize_dir,
};

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Discovers Cargo workspaces and their Rust test units.
#[derive(Debug, Default, Clone)]
pub struct RustGraph {
    /// The cargo options of `[test_select] rust_args`.
    rust_args: Vec<String>,
}

impl RustGraph {
    /// A graph for tests that run with the cargo options `rust_args`.
    pub fn new(rust_args: Vec<String>) -> Self {
        Self { rust_args }
    }

    fn discover_projects(
        &self,
        universe: &FileUniverse,
        root: &Path,
        include_untested: bool,
    ) -> Result<Vec<Project>, PhaseError> {
        let mut manifests: Vec<String> = universe
            .iter()
            .map(|(path, _)| path)
            .filter(|path| *path == "Cargo.toml" || path.ends_with("/Cargo.toml"))
            .map(str::to_string)
            .collect();

        if manifests.is_empty() {
            return Ok(Vec::new());
        }

        // Shallowest manifests first so workspace roots are processed before members.
        manifests.sort_by(|a, b| {
            let depth_a = a.matches('/').count();
            let depth_b = b.matches('/').count();
            depth_a.cmp(&depth_b).then_with(|| a.cmp(b))
        });

        let mut toolchain = rustc_version(root)?;
        // Other options build other tests: they make every old pass record of
        // the project invalid. Without options the line is unchanged.
        if !self.rust_args.is_empty() {
            toolchain.push_str(&format!(" rust_args {:?}", self.rust_args));
        }
        let metadata_options = metadata_args(&self.rust_args);
        let mut seen_manifests: BTreeSet<String> = BTreeSet::new();
        let mut seen_workspaces: BTreeSet<String> = BTreeSet::new();
        let mut excluded_dirs: Vec<String> = Vec::new();
        let mut projects = Vec::new();

        for manifest_rel in manifests {
            if seen_manifests.contains(&manifest_rel) {
                continue;
            }
            let manifest_abs = root.join(&manifest_rel);
            let manifest_dir = normalize_dir(&parent_dir(&manifest_rel));
            if excluded_dirs
                .iter()
                .any(|excl| dir_under(&manifest_dir, excl))
                && !manifest_has_workspace(&manifest_abs)
            {
                // Excluded crates without their own `[workspace]` table are not test
                // projects: `cargo test` at the workspace root never runs them (DEC-051).
                seen_manifests.insert(manifest_rel);
                continue;
            }
            let metadata = match cargo_metadata(root, &manifest_abs, &metadata_options) {
                Ok(metadata) => metadata,
                Err(MetadataError::Failed(err)) => {
                    // A crate inside a workspace that does not list it (for example a
                    // `vendor/` crate that the root `Cargo.toml` only patches in) is not
                    // a member: `cargo test` at the workspace root never runs its tests.
                    if seen_workspaces
                        .iter()
                        .any(|ws| dir_under(&manifest_dir, ws))
                    {
                        continue;
                    }
                    return Err(err.with_hint(
                        "add the crate to the workspace's members or exclude, or fix its Cargo.toml",
                    ));
                }
                Err(MetadataError::Fatal(err)) => return Err(err),
            };
            let ws_dir = relativize(root, Path::new(&metadata.workspace_root))
                .map(|p| normalize_dir(&p))
                .unwrap_or_else(|| parent_dir(&manifest_rel));

            // Mark every workspace member manifest as covered even if we skip duplicates.
            let member_ids: BTreeSet<&str> = metadata
                .workspace_members
                .iter()
                .map(String::as_str)
                .collect();
            for pkg in &metadata.packages {
                if member_ids.contains(pkg.id.as_str())
                    && let Some(rel) = relativize(root, Path::new(&pkg.manifest_path))
                {
                    seen_manifests.insert(rel);
                }
            }
            seen_manifests.insert(manifest_rel);

            if !seen_workspaces.insert(ws_dir.clone()) {
                continue;
            }

            excluded_dirs.extend(read_workspace_excludes(
                Path::new(&metadata.workspace_root),
                &ws_dir,
            ));

            let project = analyze_workspace(
                root,
                &ws_dir,
                &metadata,
                universe,
                &toolchain,
                &self.rust_args,
                include_untested,
            )?;
            projects.push(project);
        }

        projects.sort_by(|a, b| a.dir.cmp(&b.dir));
        Ok(projects)
    }
}

impl StackGraph for RustGraph {
    fn discover(&self, universe: &FileUniverse, root: &Path) -> Result<Vec<Project>, PhaseError> {
        self.discover_projects(universe, root, true)
    }

    fn discover_for_rule(
        &self,
        universe: &FileUniverse,
        root: &Path,
    ) -> Result<Vec<Project>, PhaseError> {
        self.discover_projects(universe, root, false)
    }
}

// ---------------------------------------------------------------------------
// Cargo options (`[test_select] rust_args`)
// ---------------------------------------------------------------------------

/// Cargo options that take a value, in the entry itself (`--profile=ci`) or in
/// the next one.
const VALUE_OPTIONS: [&str; 7] = [
    "--features",
    "--jobs",
    "--profile",
    "--target",
    "--config",
    "--color",
    "--lockfile-path",
];

/// Cargo options that change which tests run (or run none).
const SELECTING_OPTIONS: [&str; 19] = [
    "--package",
    "--workspace",
    "--all",
    "--exclude",
    "--lib",
    "--bin",
    "--bins",
    "--test",
    "--tests",
    "--example",
    "--examples",
    "--bench",
    "--benches",
    "--all-targets",
    "--doc",
    "--no-run",
    "--help",
    "--version",
    "--list",
];

/// Cargo options that change the project or where the output goes.
const OUTPUT_OPTIONS: [&str; 3] = ["--message-format", "--manifest-path", "--target-dir"];

/// The cargo options `cargo metadata` accepts too.
const METADATA_OPTIONS: [&str; 6] = [
    "--features",
    "--all-features",
    "--no-default-features",
    "--locked",
    "--offline",
    "--frozen",
];

/// The cargo options that change the features `cargo tree` shows: the features
/// themselves and the platform whose dependencies count.
const TREE_OPTIONS: [&str; 5] = [
    "--features",
    "--all-features",
    "--no-default-features",
    "--target",
    "--config",
];

/// One option of `[test_select] rust_args`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoOption<'a> {
    /// The option without its value; `-F` is given as `--features`.
    pub name: &'a str,
    /// The value, from the entry itself or from the next one.
    pub value: Option<&'a str>,
    /// The entries the option was written with.
    pub entries: &'a [String],
}

/// Splits `args` (one argument per entry) into cargo options. The error says
/// why an entry is refused: it is empty, is no option, lacks its value, or
/// would change which tests run or where the output goes.
pub fn cargo_options(args: &[String]) -> Result<Vec<CargoOption<'_>>, String> {
    let mut options = Vec::new();
    let mut index = 0;
    while let Some(entry) = args.get(index).map(String::as_str) {
        let (name, mut value) = split_option(entry)?;
        let mut end = index + 1;
        if value.is_none() && (VALUE_OPTIONS.contains(&name) || matches!(name, "-j" | "-Z")) {
            value = args
                .get(end)
                .map(String::as_str)
                .filter(|next| !next.trim().is_empty() && !next.starts_with('-'));
            if value.is_none() {
                return Err(format!("entry `{entry}` needs a value in the next entry"));
            }
            end += 1;
        }
        options.push(CargoOption {
            name,
            value,
            entries: args.get(index..end).unwrap_or_default(),
        });
        index = end;
    }
    Ok(options)
}

/// The name and the attached value of one `rust_args` entry, or why the entry
/// is refused.
fn split_option(entry: &str) -> Result<(&str, Option<&str>), String> {
    let selects = || format!("entry `{entry}` would change which tests run");
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return Err("contains an empty entry".to_string());
    }
    if trimmed == "--" {
        return Err(
            "entry `--` would pass the rest to the test programs and change which tests run"
                .to_string(),
        );
    }
    if trimmed.starts_with("--") {
        let (name, value) = match trimmed.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (trimmed, None),
        };
        if SELECTING_OPTIONS.contains(&name) {
            return Err(selects());
        }
        if OUTPUT_OPTIONS.contains(&name) {
            return Err(format!(
                "entry `{entry}` would change where phase finds the project or its output"
            ));
        }
        return Ok((name, value));
    }
    let Some(short) = trimmed.strip_prefix('-') else {
        return Err(format!(
            "entry `{entry}` is not an option: cargo would take it as a test name filter, which would change which tests run"
        ));
    };
    for (letter, name) in [('F', "--features"), ('j', "-j"), ('Z', "-Z")] {
        if let Some(rest) = short.strip_prefix(letter) {
            let value = rest.strip_prefix('=').unwrap_or(rest);
            return Ok((name, (!value.is_empty()).then_some(value)));
        }
    }
    if short.starts_with('p') {
        return Err(selects());
    }
    // `-vv`, `-q`, `-r`. Other letters could hide a `-p` (`-vpname`).
    if !short.is_empty() && short.chars().all(|c| matches!(c, 'v' | 'q' | 'r')) {
        return Ok((trimmed, None));
    }
    Err(format!(
        "entry `{entry}` is not a short cargo option phase can pass on; use the long form"
    ))
}

/// The entries of `rust_args` that `cargo metadata` accepts too.
pub fn metadata_args(rust_args: &[String]) -> Vec<String> {
    cargo_options(rust_args)
        .unwrap_or_default()
        .into_iter()
        .filter(|option| METADATA_OPTIONS.contains(&option.name))
        .flat_map(|option| option.entries.iter().cloned())
        .collect()
}

/// The entries of `rust_args` that decide which features `cargo tree` shows.
/// `--locked` and `--offline` are left out: the caller always gives them, and
/// cargo refuses them twice.
fn tree_args(rust_args: &[String]) -> Vec<String> {
    cargo_options(rust_args)
        .unwrap_or_default()
        .into_iter()
        .filter(|option| TREE_OPTIONS.contains(&option.name))
        .flat_map(|option| option.entries.iter().cloned())
        .collect()
}

/// The features `rust_args` turn on or off.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CargoFeatures {
    /// `--all-features` is given.
    pub all: bool,
    /// `--no-default-features` is given.
    pub no_default: bool,
    /// The features named with `--features` or `-F`.
    pub named: BTreeSet<String>,
}

impl CargoFeatures {
    /// The features of `rust_args`; none when they are not valid.
    pub fn of(rust_args: &[String]) -> Self {
        let mut features = Self::default();
        for option in cargo_options(rust_args).unwrap_or_default() {
            match option.name {
                "--all-features" => features.all = true,
                "--no-default-features" => features.no_default = true,
                "--features" => features.named.extend(
                    option
                        .value
                        .unwrap_or_default()
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|name| !name.is_empty())
                        .map(str::to_string),
                ),
                _ => {}
            }
        }
        features
    }
}

// ---------------------------------------------------------------------------
// Cargo metadata and toolchain
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    packages: Vec<MetaPackage>,
    workspace_members: Vec<String>,
    workspace_root: String,
}

#[derive(Debug, Deserialize)]
struct MetaPackage {
    id: String,
    name: String,
    manifest_path: String,
    targets: Vec<MetaTarget>,
    dependencies: Vec<MetaDependency>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct MetaTarget {
    kind: Vec<String>,
    name: String,
    src_path: String,
    #[serde(default)]
    test: bool,
    #[serde(default)]
    doctest: bool,
    #[serde(default, rename = "required-features")]
    required_features: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MetaDependency {
    name: String,
    rename: Option<String>,
    path: Option<String>,
    /// `dev` or `build`; `None` for a normal dependency.
    kind: Option<String>,
    #[serde(default)]
    optional: bool,
}

fn new_command(program: &str, cwd: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Why `cargo metadata` gave no result.
enum MetadataError {
    /// `cargo` ran and exited with an error (broken manifest, not a workspace member, ...).
    Failed(PhaseError),
    /// `cargo` could not run, or its output was unusable.
    Fatal(PhaseError),
}

/// True when the repository-relative `dir` equals or lies below `base`
/// (both normalized; empty is the repository root). Windows paths compare without case.
fn dir_under(dir: &str, base: &str) -> bool {
    if cfg!(windows) {
        in_dir(&dir.to_ascii_lowercase(), &base.to_ascii_lowercase())
    } else {
        in_dir(dir, base)
    }
}

#[derive(Debug, Default, Deserialize)]
struct CargoManifest {
    workspace: Option<CargoWorkspaceSection>,
}

#[derive(Debug, Default, Deserialize)]
struct CargoWorkspaceSection {
    #[serde(default)]
    exclude: Vec<String>,
}

/// Reads `[workspace] exclude` from `ws_root/Cargo.toml` and returns normalized
/// repository-relative directories (DEC-051).
fn read_workspace_excludes(ws_root: &Path, ws_dir: &str) -> Vec<String> {
    let Ok(text) = fs::read_to_string(ws_root.join("Cargo.toml")) else {
        return Vec::new();
    };
    let Ok(manifest) = toml::from_str::<CargoManifest>(&text) else {
        return Vec::new();
    };
    let Some(workspace) = manifest.workspace else {
        return Vec::new();
    };
    workspace
        .exclude
        .into_iter()
        .filter_map(|entry| {
            let rel = normalize_dir(&normalize_rel_path(&join_rel(ws_dir, &entry)));
            if rel.is_empty() || dir_under(ws_dir, &rel) {
                None
            } else {
                Some(rel)
            }
        })
        .collect()
}

/// True when `manifest_path` parses as TOML and contains a `[workspace]` table.
fn manifest_has_workspace(manifest_path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(manifest_path) else {
        return false;
    };
    let Ok(table) = toml::from_str::<toml::Table>(&text) else {
        return false;
    };
    table.get("workspace").is_some_and(toml::Value::is_table)
}

/// Runs `cargo metadata` for `manifest_path` with `options` (from
/// [`metadata_args`]), offline first.
fn cargo_metadata(
    root: &Path,
    manifest_path: &Path,
    options: &[String],
) -> Result<CargoMetadata, MetadataError> {
    let manifest_str = manifest_path.to_string_lossy();
    let args = [
        "metadata",
        "--format-version",
        "1",
        "--no-deps",
        "--manifest-path",
        manifest_str.as_ref(),
    ];
    // Cargo refuses `--offline` given twice.
    let configured_offline = options.iter().any(|option| option == "--offline");
    let first = new_command("cargo", root)
        .args(args)
        .args(options)
        .args((!configured_offline).then_some("--offline"))
        .output()
        .map_err(|err| MetadataError::Fatal(tool_spawn_error("cargo", err)))?;

    let output = if first.status.success() {
        first
    } else {
        new_command("cargo", root)
            .args(args)
            .args(options)
            .output()
            .map_err(|err| MetadataError::Fatal(tool_spawn_error("cargo", err)))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(MetadataError::Failed(PhaseError::command_failed(format!(
            "`cargo metadata` failed for {}: {stderr}",
            manifest_path.display()
        ))));
    }

    serde_json::from_slice(&output.stdout).map_err(|err| {
        MetadataError::Fatal(PhaseError::command_failed(format!(
            "failed to parse `cargo metadata` JSON: {err}"
        )))
    })
}

fn rustc_version(root: &Path) -> Result<String, PhaseError> {
    let output = new_command("rustc", root)
        .arg("-V")
        .output()
        .map_err(|err| tool_spawn_error("rustc", err))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(PhaseError::command_failed(format!(
            "`rustc -V` failed: {stderr}"
        )));
    }
    let line = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    Ok(line)
}

fn tool_spawn_error(tool: &str, err: io::Error) -> PhaseError {
    if err.kind() == io::ErrorKind::NotFound {
        PhaseError::prereq_missing(format!("{tool} is not installed or not on PATH"))
            .with_hint(format!("install Rust so `{tool}` runs in a terminal"))
    } else {
        PhaseError::from(err)
    }
}

// ---------------------------------------------------------------------------
// Workspace analysis
// ---------------------------------------------------------------------------

/// Analyzed representation of a single Rust source file within a target.
#[derive(Debug, Default, Clone)]
struct FileAnalysis {
    /// Paths referenced in the file (from `use` trees and inline code paths).
    refs: Vec<PathRef>,
    /// Direct file paths from literal `include!`, `include_str!`, `include_bytes!`.
    included_files: BTreeSet<String>,
    /// True if this file defines a macro (`#[macro_export]` or `macro_rules!`)
    /// or has an inherent `impl T` for a foreign `T` or `impl Trait for T`
    /// where neither `Trait` nor `T` is defined in this file.
    crate_wide_dep: bool,
    /// True if this file has a non-literal `include*!`, `#[ctor]`, `inventory::`,
    /// `linkme`, non-literal `#[path]`, or cannot be parsed.
    triggers_global: bool,
    /// Binary references detected via `CARGO_BIN_EXE_<name>` or `cargo_bin(...)`.
    bin_refs: Vec<BinRef>,
    /// True if this file contains any `#[cfg(test)]` or `#[test]` / `#[...::test]`.
    has_tests: bool,
}

/// A path reference extracted from a file at a specific module context.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PathRef {
    /// The module path where this reference occurred (for `super::` / `self::`).
    from_mod: Vec<String>,
    /// Direct child module names declared in the enclosing module.
    child_mods: BTreeSet<String>,
    /// How the path starts.
    anchor: PathAnchor,
    /// Path segments after the anchor.
    segments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathAnchor {
    /// `crate::...`
    Crate,
    /// `self::...`
    SelfMod,
    /// `super::...` (count >= 1)
    Super(usize),
    /// `<ident>::...` or `::<ident>::...` (could be a crate name or a child module)
    Ident { name: String, leading_colon: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BinRef {
    Named(String),
    Any,
}

/// A unit test module discovered inside a `lib` target.
#[derive(Debug, Clone)]
struct LibTestMod {
    /// Module path such as `a::tests` or `tests`.
    mod_path: String,
    /// Root files for this test module (the file containing it, plus parent if out-of-line).
    root_files: Vec<String>,
}

/// Analyzed module tree for a single Cargo target (lib, bin, test, or build script).
#[derive(Debug, Default)]
struct TargetGraph {
    /// Repo-relative `src_path` of the target root.
    root_file: String,
    /// Map from module path (`["a", "b"]`) to repo-relative file path.
    mod_files: BTreeMap<Vec<String>, String>,
    /// Every file in this target's module tree, with its analysis.
    files: BTreeMap<String, FileAnalysis>,
    /// Lib test modules (`#[cfg(test)] mod ...` or top-level `#[test]`).
    lib_test_mods: Vec<LibTestMod>,
    /// True if any file in the target contains tests.
    has_tests: bool,
    /// Files in this target that must be a dep of every unit using this target.
    crate_wide_files: BTreeSet<String>,
    /// True if any file in this target forces Global.
    any_global: bool,
}

struct PackageGraph {
    name: String,
    /// Crate name of the package's lib target (with `-` replaced by `_`), if any.
    lib_crate_name: Option<String>,
    /// Lib target graph, if the package has a lib target.
    lib: Option<TargetGraph>,
    /// Whether `cargo test` runs the lib target's unit tests (`test = true`).
    lib_test: bool,
    /// Whether the lib target has doctests enabled.
    lib_doctest: bool,
    /// Bin targets (with satisfied required-features): (bin_name, has_test_flag, target_graph).
    bins: Vec<(String, bool, TargetGraph)>,
    /// Example targets with `test = true` and satisfied required-features: (example_name, target_graph).
    examples: Vec<(String, TargetGraph)>,
    /// Bench targets with `test = true` and satisfied required-features: (bench_name, target_graph).
    benches: Vec<(String, TargetGraph)>,
    /// Integration test targets with `test = true` and satisfied required-features: (test_name, target_graph).
    tests: Vec<(String, TargetGraph)>,
    /// Build script target graph, if any.
    build_script: Option<TargetGraph>,
    /// Workspace path dependencies: imported crate name -> index in workspace packages.
    ws_deps: BTreeMap<String, usize>,
}

/// The features of `pkg` that default features and `cli` (`[test_select]
/// rust_args`) switch on, expanded transitively through `pkg.features`.
fn enabled_features<'a>(pkg: &'a MetaPackage, cli: &CargoFeatures) -> BTreeSet<&'a str> {
    if cli.all {
        return pkg.features.keys().map(String::as_str).collect();
    }

    let optional_deps: BTreeSet<&str> = pkg
        .dependencies
        .iter()
        .filter(|dep| dep.optional)
        .map(|dep| dep.rename.as_deref().unwrap_or(dep.name.as_str()))
        .collect();

    let mut active: BTreeSet<&'a str> = BTreeSet::new();
    let mut queue: VecDeque<&'a str> = VecDeque::new();
    let activate = |name: &str, active: &mut BTreeSet<&'a str>, queue: &mut VecDeque<&'a str>| {
        if let Some((key, _)) = pkg.features.get_key_value(name)
            && active.insert(key.as_str())
        {
            queue.push_back(key.as_str());
        }
    };

    if !cli.no_default {
        activate("default", &mut active, &mut queue);
    }

    for named in &cli.named {
        if let Some((prefix, feat)) = named.split_once('/') {
            if !prefix.ends_with('?') {
                if prefix == pkg.name {
                    activate(feat, &mut active, &mut queue);
                }
                if optional_deps.contains(prefix) {
                    activate(prefix, &mut active, &mut queue);
                }
            }
        } else {
            activate(named, &mut active, &mut queue);
        }
    }

    while let Some(feat) = queue.pop_front() {
        let Some(enables) = pkg.features.get(feat) else {
            continue;
        };
        for item in enables {
            if item.starts_with("dep:") {
                continue;
            }
            if let Some((prefix, _)) = item.split_once('/') {
                if !prefix.ends_with('?') && optional_deps.contains(prefix) {
                    activate(prefix, &mut active, &mut queue);
                }
            } else {
                activate(item, &mut active, &mut queue);
            }
        }
    }

    active
}

/// The features of `pkg` that are on when cargo builds its tests, also those
/// that a package in reach turns on (a dev-dependency of `pkg` on itself, or a
/// helper crate that depends on `pkg`). Empty when `cargo tree` does not tell,
/// such as without a `Cargo.lock` or with packages that are not downloaded.
fn features_from_cargo<'a>(
    ws_root: &Path,
    pkg: &'a MetaPackage,
    rust_args: &[String],
) -> BTreeSet<&'a str> {
    // The id names exactly this package, also when another one in the tree has
    // the same name. Cargo before 1.77 writes ids that `-p` does not take.
    let spec = if pkg.id.starts_with("path+") {
        &pkg.id
    } else {
        &pkg.name
    };
    // Without these edges cargo does not also print the copy of the package
    // that build scripts and proc macros use: its features are not the tests'.
    let output = new_command("cargo", ws_root)
        .args(["tree", "-p", spec, "--depth", "0", "--prefix", "none"])
        .args(["--format", "{f}", "--edges", "no-build,no-proc-macro"])
        .args(["--locked", "--offline"])
        .args(tree_args(rust_args))
        .output();
    let Ok(output) = output else {
        return BTreeSet::new();
    };
    if !output.status.success() {
        return BTreeSet::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split([',', '\n'])
        .filter_map(|name| pkg.features.get_key_value(name.trim()))
        .map(|(name, _)| name.as_str())
        .collect()
}

/// What `cargo test --workspace` turns on in the members of a workspace.
#[derive(Debug, Default)]
struct WorkspaceFeatures<'a> {
    /// Package name -> [`Project::workspace_features`] of the package.
    by_package: BTreeMap<&'a str, BTreeSet<&'a str>>,
    /// Package name -> what [`features_from_cargo`] said, where it was asked.
    own: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

impl<'a> WorkspaceFeatures<'a> {
    /// Asks cargo for the features of `members`. Asks nothing when no other
    /// package can turn on more: one member, or every feature is on already.
    /// The error is the reason why cargo does not tell.
    fn ask(
        ws_root: &Path,
        members: &[&'a MetaPackage],
        cli: &CargoFeatures,
        rust_args: &[String],
    ) -> Result<Self, String> {
        let mut found = Self::default();
        let is_all_on = |pkg: &&MetaPackage| enabled_features(pkg, cli).len() == pkg.features.len();
        if members.len() < 2 || members.iter().all(is_all_on) {
            return Ok(found);
        }
        let built = workspace_tree(ws_root, members, &[], rust_args)?;
        // A package that proc macros use too has a line for each of its two
        // copies. Only the tests' copy counts, but the lines do not say which
        // one that is.
        let without_macros = if built.values().any(|copies| copies.len() > 1) {
            let macros: Vec<&str> = members
                .iter()
                .filter(|pkg| {
                    pkg.targets
                        .iter()
                        .any(|target| target.kind.iter().any(|kind| kind == "proc-macro"))
                })
                .map(|pkg| pkg.name.as_str())
                .collect();
            workspace_tree(ws_root, members, &macros, rust_args).ok()
        } else {
            None
        };
        for pkg in members {
            let name = pkg.name.as_str();
            let Some(copies) = built.get(name) else {
                continue;
            };
            let certain = without_macros
                .as_ref()
                .and_then(|tree| tree.get(name))
                .and_then(|copies| copies.first());
            let mut more = tests_copy(copies, certain);
            for feature in enabled_features(pkg, cli) {
                more.remove(feature);
            }
            if more.is_empty() {
                continue;
            }
            // A dev-dependency of the package on itself is no work of the
            // workspace: `cargo test -p` turns its features on too. Only a local
            // dev-dependency can lead back to the package, and in a large
            // workspace each question takes cargo a second.
            let is_local_dev =
                |dep: &MetaDependency| dep.path.is_some() && dep.kind.as_deref() == Some("dev");
            if pkg.dependencies.iter().any(is_local_dev) {
                let own = features_from_cargo(ws_root, pkg, rust_args);
                more.retain(|feature| !own.contains(feature));
                found.own.insert(name, own);
            }
            if !more.is_empty() {
                found.by_package.insert(name, more);
            }
        }
        Ok(found)
    }
}

/// The features of the copy of a package that its tests use. `certain` holds the
/// features the tests' copy has without the proc macros of the workspace.
///
/// A proc macro turns on its features in both copies. So the other copy either
/// lacks one of `certain`, or it has all features of the tests' copy and those of
/// build scripts on top. Without `certain` every feature counts: a test too many
/// is better than one left out.
fn tests_copy<'a>(
    copies: &[BTreeSet<&'a str>],
    certain: Option<&BTreeSet<&'a str>>,
) -> BTreeSet<&'a str> {
    certain
        .and_then(|certain| {
            copies
                .iter()
                .filter(|copy| certain.is_subset(copy))
                .min_by_key(|copy| copy.len())
        })
        .cloned()
        .unwrap_or_else(|| copies.iter().flatten().copied().collect())
}

/// Package name -> the features of each copy of the package that cargo builds
/// for the tests of the workspace without the members `excluded`. The error is
/// the first line of cargo's error.
fn workspace_tree<'a>(
    ws_root: &Path,
    members: &[&'a MetaPackage],
    excluded: &[&str],
    rust_args: &[String],
) -> Result<BTreeMap<&'a str, Vec<BTreeSet<&'a str>>>, String> {
    let output = new_command("cargo", ws_root)
        .args(["tree", "--workspace", "--depth", "0", "--prefix", "none"])
        .args(["--format", "{p}|{f}", "--edges", "no-build,no-proc-macro"])
        .args(["--locked", "--offline"])
        .args(excluded.iter().flat_map(|name| ["--exclude", *name]))
        .args(tree_args(rust_args))
        .output()
        .map_err(|err| format!("could not start `cargo tree`: {err}"))?;
    if !output.status.success() {
        return Err(first_error_line(&String::from_utf8_lossy(&output.stderr)));
    }
    let mut tree: BTreeMap<&str, Vec<BTreeSet<&str>>> = BTreeMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        // A folder may have a `|` in its name, a feature may not.
        let Some((package, features)) = line.rsplit_once('|') else {
            continue;
        };
        let name = package.split_whitespace().next().unwrap_or_default();
        let Some(pkg) = members.iter().find(|pkg| pkg.name == name) else {
            continue;
        };
        // Cargo marks a package it has shown before with ` (*)`.
        let features = features.trim().trim_end_matches("(*)");
        let copy = features
            .split(',')
            .filter_map(|feature| pkg.features.get_key_value(feature.trim()))
            .map(|(feature, _)| feature.as_str())
            .collect();
        let copies = tree.entry(pkg.name.as_str()).or_default();
        if !copies.contains(&copy) {
            copies.push(copy);
        }
    }
    Ok(tree)
}

/// The first line of cargo's error output that is an error. Warnings and lines
/// about waiting for a lock may come before it.
fn first_error_line(stderr: &str) -> String {
    let mut lines = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    lines
        .clone()
        .find(|line| line.starts_with("error"))
        .or_else(|| lines.next())
        .unwrap_or("`cargo tree` failed without a message")
        .to_string()
}

/// True when a member depends on another member by path.
fn has_member_dependency(
    root: &Path,
    members: &[&MetaPackage],
    dir_to_idx: &BTreeMap<String, usize>,
) -> bool {
    members.iter().enumerate().any(|(idx, pkg)| {
        pkg.dependencies
            .iter()
            .filter_map(|dep| relativize(root, Path::new(dep.path.as_deref()?)))
            .filter_map(|dir| dir_to_idx.get(&normalize_dir(&dir)))
            .any(|&target| target != idx)
    })
}

/// True when every feature in `target.required_features` is in `enabled`. A
/// feature written as `dep/feature` cannot be judged from the package's own
/// feature table, so it counts as switched on: the target gets a unit and cargo
/// itself reports when the feature is off.
fn has_required_features(target: &MetaTarget, enabled: &BTreeSet<&str>) -> bool {
    target
        .required_features
        .iter()
        .all(|feat| feat.contains('/') || enabled.contains(feat.as_str()))
}

/// The required features of `target` that are not in `enabled`, without the
/// `dep/feature` ones that [`has_required_features`] counts as switched on.
fn missing_features(target: &MetaTarget, enabled: &BTreeSet<&str>) -> Vec<String> {
    target
        .required_features
        .iter()
        .filter(|feat| !feat.contains('/') && !enabled.contains(feat.as_str()))
        .cloned()
        .collect()
}

fn analyze_workspace(
    root: &Path,
    ws_dir: &str,
    metadata: &CargoMetadata,
    universe: &FileUniverse,
    toolchain: &str,
    rust_args: &[String],
    include_untested: bool,
) -> Result<Project, PhaseError> {
    let features = CargoFeatures::of(rust_args);
    let member_ids: BTreeSet<&str> = metadata
        .workspace_members
        .iter()
        .map(String::as_str)
        .collect();

    let member_pkgs: Vec<&MetaPackage> = metadata
        .packages
        .iter()
        .filter(|pkg| member_ids.contains(pkg.id.as_str()))
        .collect();

    // Map canonical/relative package dir -> index in member_pkgs for path dep resolution.
    let mut dir_to_idx: BTreeMap<String, usize> = BTreeMap::new();
    let mut global_files: BTreeSet<String> = BTreeSet::new();

    collect_workspace_global_files(ws_dir, universe, &mut global_files);

    for (idx, pkg) in member_pkgs.iter().enumerate() {
        if let Some(manifest_rel) = relativize(root, Path::new(&pkg.manifest_path)) {
            if universe.contains(&manifest_rel) {
                global_files.insert(manifest_rel.clone());
            }
            dir_to_idx.insert(parent_dir(&manifest_rel), idx);
        }
    }

    // Determine each package's lib crate name first so path deps can resolve crate names.
    let lib_crate_names: Vec<Option<String>> = member_pkgs
        .iter()
        .map(|pkg| {
            pkg.targets
                .iter()
                .find(|t| is_lib_target(t))
                .map(|t| t.name.replace('-', "_"))
        })
        .collect();

    let ws_root = Path::new(&metadata.workspace_root);
    let (from_workspace, workspace_features_unknown) =
        match WorkspaceFeatures::ask(ws_root, &member_pkgs, &features, rust_args) {
            Ok(found) => (found, None),
            Err(reason) => (
                WorkspaceFeatures::default(),
                has_member_dependency(root, &member_pkgs, &dir_to_idx).then_some(reason),
            ),
        };

    // Build PackageGraph for each member.
    let mut pkg_graphs: Vec<PackageGraph> = Vec::with_capacity(member_pkgs.len());
    let mut left_out_targets: Vec<LeftOutTarget> = Vec::new();
    for (idx, pkg) in member_pkgs.iter().enumerate() {
        let mut ws_deps: BTreeMap<String, usize> = BTreeMap::new();
        for dep in &pkg.dependencies {
            let Some(dep_path) = &dep.path else {
                continue;
            };
            let Some(dep_rel_dir) =
                relativize(root, Path::new(dep_path)).map(|p| normalize_dir(&p))
            else {
                continue;
            };
            let Some(&target_idx) = dir_to_idx.get(&dep_rel_dir) else {
                continue;
            };
            let imported_name = if let Some(rename) = &dep.rename {
                rename.replace('-', "_")
            } else if let Some(lib_name) = &lib_crate_names[target_idx] {
                lib_name.clone()
            } else {
                dep.name.replace('-', "_")
            };
            ws_deps.insert(imported_name, target_idx);
        }

        let mut lib: Option<TargetGraph> = None;
        let mut lib_test = false;
        let mut lib_doctest = false;
        let mut bins: Vec<(String, bool, TargetGraph)> = Vec::new();
        let mut examples: Vec<(String, TargetGraph)> = Vec::new();
        let mut benches: Vec<(String, TargetGraph)> = Vec::new();
        let mut tests: Vec<(String, TargetGraph)> = Vec::new();
        let mut build_script: Option<TargetGraph> = None;

        let mut enabled = enabled_features(pkg, &features);
        if let Some(more) = from_workspace.by_package.get(pkg.name.as_str()) {
            enabled.extend(more);
        }
        // Another package in reach may turn on more features. Only cargo knows
        // those rules, and only a target that would be left out needs them. A
        // bin without tests of its own counts too: other tests may start it.
        if pkg.targets.iter().any(|target| {
            (target.test || target.kind.iter().any(|k| k == "bin"))
                && !has_required_features(target, &enabled)
        }) {
            match from_workspace.own.get(pkg.name.as_str()) {
                Some(own) => enabled.extend(own),
                None => enabled.extend(features_from_cargo(ws_root, pkg, rust_args)),
            }
        }
        for target in &pkg.targets {
            let Some(src_rel) = relativize(root, Path::new(&target.src_path)) else {
                continue;
            };
            let has_unit_kind = target
                .kind
                .iter()
                .any(|k| matches!(k.as_str(), "bin" | "example" | "bench" | "test"));
            if has_unit_kind && target.test && !has_required_features(target, &enabled) {
                left_out_targets.push(LeftOutTarget {
                    package: pkg.name.clone(),
                    target: target.name.clone(),
                    features: missing_features(target, &enabled),
                });
            }
            if is_lib_target(target) {
                lib_test = target.test;
                lib_doctest = target.doctest;
                lib = Some(walk_target(root, &src_rel, universe, true));
            } else if target.kind.iter().any(|k| k == "bin") {
                if has_required_features(target, &enabled) {
                    let graph = walk_target(root, &src_rel, universe, false);
                    bins.push((target.name.clone(), target.test, graph));
                }
            } else if target.kind.iter().any(|k| k == "example") {
                if target.test && has_required_features(target, &enabled) {
                    let graph = walk_target(root, &src_rel, universe, false);
                    examples.push((target.name.clone(), graph));
                }
            } else if target.kind.iter().any(|k| k == "bench") {
                if target.test && has_required_features(target, &enabled) {
                    let graph = walk_target(root, &src_rel, universe, false);
                    benches.push((target.name.clone(), graph));
                }
            } else if target.kind.iter().any(|k| k == "test") {
                if target.test && has_required_features(target, &enabled) {
                    let graph = walk_target(root, &src_rel, universe, false);
                    tests.push((target.name.clone(), graph));
                }
            } else if target.kind.iter().any(|k| k == "custom-build") {
                build_script = Some(walk_target(root, &src_rel, universe, false));
            }
        }

        pkg_graphs.push(PackageGraph {
            name: pkg.name.clone(),
            lib_crate_name: lib_crate_names[idx].clone(),
            lib,
            lib_test,
            lib_doctest,
            bins,
            examples,
            benches,
            tests,
            build_script,
            ws_deps,
        });
    }

    collect_unreached_files(
        root,
        universe,
        &member_pkgs,
        &dir_to_idx,
        &pkg_graphs,
        &mut global_files,
    );

    // Precompute full closures for bin targets (used when a test runs a binary).
    let mut bin_closures: Vec<Vec<(String, Deps)>> = Vec::with_capacity(pkg_graphs.len());
    for (pkg_idx, pkg) in pkg_graphs.iter().enumerate() {
        let mut closures = Vec::with_capacity(pkg.bins.len());
        for (bin_name, _, bin_graph) in &pkg.bins {
            let deps = resolve_target_full_closure(&pkg_graphs, pkg_idx, bin_graph);
            closures.push((bin_name.clone(), deps));
        }
        bin_closures.push(closures);
    }

    // Emit TestUnits for every package in the workspace.
    let mut units: Vec<TestUnit> = Vec::new();
    for (pkg_idx, pkg) in pkg_graphs.iter().enumerate() {
        let pkg_id = id_path(&pkg.name);

        // 1. Integration test targets: `rust:<pkg>:test:<name>`
        for (test_name, test_graph) in &pkg.tests {
            let deps = resolve_test_target(&pkg_graphs, &bin_closures, pkg_idx, test_graph);
            units.push(TestUnit {
                id: format!("rust:{pkg_id}:test:{}", id_path(test_name)),
                stack: Stack::Rust,
                project_dir: ws_dir.to_string(),
                run: RunSpec {
                    kind: "test".to_string(),
                    package: pkg.name.clone(),
                    target: test_name.clone(),
                    args: Vec::new(),
                },
                deps,
            });
        }

        // 2. Bin targets with test = true: `rust:<pkg>:bin:<name>`
        for (bin_idx, (bin_name, test_enabled, bin_graph)) in pkg.bins.iter().enumerate() {
            if *test_enabled && (include_untested || bin_graph.has_tests) {
                let deps = bin_closures[pkg_idx][bin_idx].1.clone();
                units.push(TestUnit {
                    id: format!("rust:{pkg_id}:bin:{}", id_path(bin_name)),
                    stack: Stack::Rust,
                    project_dir: ws_dir.to_string(),
                    run: RunSpec {
                        kind: "bin".to_string(),
                        package: pkg.name.clone(),
                        target: bin_name.clone(),
                        args: Vec::new(),
                    },
                    deps,
                });
            }
        }

        // 3. Example targets with test = true: `rust:<pkg>:example:<name>`
        for (example_name, example_graph) in &pkg.examples {
            let deps = resolve_target_full_closure(&pkg_graphs, pkg_idx, example_graph);
            units.push(TestUnit {
                id: format!("rust:{pkg_id}:example:{}", id_path(example_name)),
                stack: Stack::Rust,
                project_dir: ws_dir.to_string(),
                run: RunSpec {
                    kind: "example".to_string(),
                    package: pkg.name.clone(),
                    target: example_name.clone(),
                    args: Vec::new(),
                },
                deps,
            });
        }

        // 4. Bench targets with test = true: `rust:<pkg>:bench:<name>`
        for (bench_name, bench_graph) in &pkg.benches {
            let deps = resolve_test_target(&pkg_graphs, &bin_closures, pkg_idx, bench_graph);
            units.push(TestUnit {
                id: format!("rust:{pkg_id}:bench:{}", id_path(bench_name)),
                stack: Stack::Rust,
                project_dir: ws_dir.to_string(),
                run: RunSpec {
                    kind: "bench".to_string(),
                    package: pkg.name.clone(),
                    target: bench_name.clone(),
                    args: Vec::new(),
                },
                deps,
            });
        }

        // 5. Doc tests of a lib: `rust:<pkg>:doc`
        if let Some(lib_graph) = &pkg.lib
            && pkg.lib_doctest
        {
            let deps = resolve_lib_doc(&pkg_graphs, pkg_idx, lib_graph);
            units.push(TestUnit {
                id: format!("rust:{pkg_id}:doc"),
                stack: Stack::Rust,
                project_dir: ws_dir.to_string(),
                run: RunSpec {
                    kind: "doc".to_string(),
                    package: pkg.name.clone(),
                    target: String::new(),
                    args: Vec::new(),
                },
                deps,
            });
        }

        // 4. Lib unit tests: the rest unit `rust:<pkg>:lib` and one unit per module
        // with #[cfg(test)], `rust:<pkg>:lib:<module::path>`. The rest unit runs every
        // test that belongs to no module unit, such as the tests of a module that a
        // macro declares. The source does not show those, so any file may matter.
        if let Some(lib_graph) = &pkg.lib
            && pkg.lib_test
            && (include_untested || lib_graph.has_tests)
        {
            units.push(TestUnit {
                id: format!("rust:{pkg_id}:lib"),
                stack: Stack::Rust,
                project_dir: ws_dir.to_string(),
                run: RunSpec {
                    kind: "lib".to_string(),
                    package: pkg.name.clone(),
                    target: String::new(),
                    args: Vec::new(),
                },
                deps: Deps::Global,
            });
            let mut seen_mod_paths: BTreeSet<String> = BTreeSet::new();
            for test_mod in &lib_graph.lib_test_mods {
                // Top-level tests of the crate root belong to the rest unit.
                if test_mod.mod_path.is_empty() || !seen_mod_paths.insert(test_mod.mod_path.clone())
                {
                    continue;
                }
                let deps = resolve_lib_unit_test(
                    &pkg_graphs,
                    &bin_closures,
                    pkg_idx,
                    lib_graph,
                    &test_mod.root_files,
                );
                units.push(TestUnit {
                    id: format!("rust:{pkg_id}:lib:{}", id_path(&test_mod.mod_path)),
                    stack: Stack::Rust,
                    project_dir: ws_dir.to_string(),
                    run: RunSpec {
                        kind: "lib".to_string(),
                        package: pkg.name.clone(),
                        target: test_mod.mod_path.clone(),
                        args: Vec::new(),
                    },
                    deps,
                });
            }
        }
    }

    units.sort_by(|a, b| a.id.cmp(&b.id));
    left_out_targets.sort_by(|a, b| (&a.package, &a.target).cmp(&(&b.package, &b.target)));

    let workspace_features: BTreeMap<String, Vec<String>> = from_workspace
        .by_package
        .iter()
        .map(|(name, more)| {
            let more = more.iter().map(ToString::to_string).collect();
            (name.to_string(), more)
        })
        .collect();
    // Other features build other tests: they make every old pass record of the
    // project invalid. Without such features the line is unchanged.
    let mut toolchain = toolchain.to_string();
    if !workspace_features.is_empty() {
        let named: Vec<String> = workspace_features
            .iter()
            .map(|(name, more)| format!("{name} ({})", more.join(", ")))
            .collect();
        toolchain.push_str(&format!(" workspace features {}", named.join(", ")));
    }

    Ok(Project {
        dir: ws_dir.to_string(),
        stack: Stack::Rust,
        units,
        global_files,
        toolchain,
        left_out_targets,
        workspace_features,
        workspace_features_unknown,
    })
}

/// Adds to `out` every `.rs` file of a member package that no target reaches:
/// it is in no walked module tree and no include, and is no target's root. The
/// source does not show who uses it, so it may matter to any unit.
fn collect_unreached_files(
    root: &Path,
    universe: &FileUniverse,
    member_pkgs: &[&MetaPackage],
    member_dirs: &BTreeMap<String, usize>,
    pkg_graphs: &[PackageGraph],
    out: &mut BTreeSet<String>,
) {
    // Targets without a unit have no graph, but their root is still a known file.
    let mut reached: BTreeSet<String> = member_pkgs
        .iter()
        .flat_map(|pkg| &pkg.targets)
        .filter_map(|target| relativize(root, Path::new(&target.src_path)))
        .collect();
    for pkg in pkg_graphs {
        let graphs = pkg
            .lib
            .iter()
            .chain(pkg.bins.iter().map(|(_, _, graph)| graph))
            .chain(pkg.examples.iter().map(|(_, graph)| graph))
            .chain(pkg.benches.iter().map(|(_, graph)| graph))
            .chain(pkg.tests.iter().map(|(_, graph)| graph))
            .chain(pkg.build_script.iter());
        for graph in graphs {
            for (file, analysis) in &graph.files {
                reached.insert(file.clone());
                reached.extend(analysis.included_files.iter().cloned());
            }
        }
    }

    let package_dirs: BTreeSet<String> = universe
        .iter()
        .map(|(path, _)| path)
        .filter(|path| *path == "Cargo.toml" || path.ends_with("/Cargo.toml"))
        .map(parent_dir)
        .collect();

    for (path, _) in universe.iter() {
        if !path.ends_with(".rs") || reached.contains(path) {
            continue;
        }
        // The nearest folder with a `Cargo.toml` owns the file.
        let mut dir = parent_dir(path);
        while !dir.is_empty() && !package_dirs.contains(&dir) {
            dir = parent_dir(&dir);
        }
        if member_dirs.contains_key(&dir) {
            out.insert(path.to_string());
        }
    }
}

fn is_lib_target(target: &MetaTarget) -> bool {
    target.kind.iter().any(|k| {
        matches!(
            k.as_str(),
            "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro"
        )
    })
}

fn collect_workspace_global_files(
    ws_dir: &str,
    universe: &FileUniverse,
    out: &mut BTreeSet<String>,
) {
    let candidates = [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain",
        "rust-toolchain.toml",
        ".cargo/config",
        ".cargo/config.toml",
    ];
    for name in candidates {
        let ws_path = join_rel(ws_dir, name);
        if universe.contains(&ws_path) {
            out.insert(ws_path);
        }
        // Also check repo root for toolchain / cargo config when workspace is nested.
        if !ws_dir.is_empty()
            && matches!(
                name,
                "rust-toolchain" | "rust-toolchain.toml" | ".cargo/config" | ".cargo/config.toml"
            )
            && universe.contains(name)
        {
            out.insert(name.to_string());
        }
    }
}

// ---------------------------------------------------------------------------
// Dependency closure resolution
// ---------------------------------------------------------------------------

/// Worklist item during closure resolution.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum WorkItem {
    /// A file inside the starting non-lib target (test or bin target).
    LocalTargetFile(String),
    /// A file inside `pkg_idx`'s lib target.
    LibFile { pkg_idx: usize, file: String },
}

fn resolve_test_target(
    pkgs: &[PackageGraph],
    bin_closures: &[Vec<(String, Deps)>],
    pkg_idx: usize,
    test_graph: &TargetGraph,
) -> Deps {
    if test_graph.any_global {
        return Deps::Global;
    }

    let mut visited: BTreeSet<WorkItem> = BTreeSet::new();
    let mut queue: VecDeque<WorkItem> = VecDeque::new();
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut visited_crates: BTreeSet<usize> = BTreeSet::new();

    // All files in the test target's own module tree are compiled together.
    for file in test_graph.files.keys() {
        let item = WorkItem::LocalTargetFile(file.clone());
        if visited.insert(item.clone()) {
            queue.push_back(item);
        }
    }

    // Add crate root (lib.rs) and build.rs of this package.
    if !enter_package_crate(
        pkgs,
        pkg_idx,
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
    ) {
        return Deps::Global;
    }

    let mut bin_refs: Vec<BinRef> = Vec::new();
    if !run_closure(
        pkgs,
        pkg_idx,
        Some(test_graph),
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
        &mut bin_refs,
    ) {
        return Deps::Global;
    }

    if !apply_bin_refs(bin_closures, pkg_idx, &bin_refs, &mut files) {
        return Deps::Global;
    }

    Deps::Files(files)
}

fn resolve_target_full_closure(
    pkgs: &[PackageGraph],
    pkg_idx: usize,
    target_graph: &TargetGraph,
) -> Deps {
    if target_graph.any_global {
        return Deps::Global;
    }

    let mut visited: BTreeSet<WorkItem> = BTreeSet::new();
    let mut queue: VecDeque<WorkItem> = VecDeque::new();
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut visited_crates: BTreeSet<usize> = BTreeSet::new();

    for file in target_graph.files.keys() {
        let item = WorkItem::LocalTargetFile(file.clone());
        if visited.insert(item.clone()) {
            queue.push_back(item);
        }
    }

    if !enter_package_crate(
        pkgs,
        pkg_idx,
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
    ) {
        return Deps::Global;
    }

    let mut bin_refs = Vec::new();
    if !run_closure(
        pkgs,
        pkg_idx,
        Some(target_graph),
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
        &mut bin_refs,
    ) {
        return Deps::Global;
    }

    Deps::Files(files)
}

fn resolve_lib_doc(pkgs: &[PackageGraph], pkg_idx: usize, lib_graph: &TargetGraph) -> Deps {
    if lib_graph.any_global {
        return Deps::Global;
    }

    let mut visited: BTreeSet<WorkItem> = BTreeSet::new();
    let mut queue: VecDeque<WorkItem> = VecDeque::new();
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut visited_crates: BTreeSet<usize> = BTreeSet::new();

    if !enter_package_crate(
        pkgs,
        pkg_idx,
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
    ) {
        return Deps::Global;
    }

    for file in lib_graph.files.keys() {
        let item = WorkItem::LibFile {
            pkg_idx,
            file: file.clone(),
        };
        if visited.insert(item.clone()) {
            queue.push_back(item);
        }
    }

    let mut bin_refs = Vec::new();
    if !run_closure(
        pkgs,
        pkg_idx,
        None,
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
        &mut bin_refs,
    ) {
        return Deps::Global;
    }

    Deps::Files(files)
}

fn resolve_lib_unit_test(
    pkgs: &[PackageGraph],
    bin_closures: &[Vec<(String, Deps)>],
    pkg_idx: usize,
    lib_graph: &TargetGraph,
    root_files: &[String],
) -> Deps {
    if lib_graph.any_global {
        return Deps::Global;
    }

    let mut visited: BTreeSet<WorkItem> = BTreeSet::new();
    let mut queue: VecDeque<WorkItem> = VecDeque::new();
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut visited_crates: BTreeSet<usize> = BTreeSet::new();

    if !enter_package_crate(
        pkgs,
        pkg_idx,
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
    ) {
        return Deps::Global;
    }

    for file in root_files {
        let item = WorkItem::LibFile {
            pkg_idx,
            file: file.clone(),
        };
        if visited.insert(item.clone()) {
            queue.push_back(item);
        }
    }

    let mut bin_refs = Vec::new();
    if !run_closure(
        pkgs,
        pkg_idx,
        None,
        &mut visited_crates,
        &mut visited,
        &mut queue,
        &mut files,
        &mut bin_refs,
    ) {
        return Deps::Global;
    }

    if !apply_bin_refs(bin_closures, pkg_idx, &bin_refs, &mut files) {
        return Deps::Global;
    }

    Deps::Files(files)
}

/// Enters a package's crate: checks `any_global`, adds its `build.rs`, `lib.rs`,
/// and any crate-wide files (macros / foreign impls). Returns `false` if Global.
fn enter_package_crate(
    pkgs: &[PackageGraph],
    pkg_idx: usize,
    visited_crates: &mut BTreeSet<usize>,
    visited: &mut BTreeSet<WorkItem>,
    queue: &mut VecDeque<WorkItem>,
    files: &mut BTreeSet<String>,
) -> bool {
    if !visited_crates.insert(pkg_idx) {
        return true;
    }
    let pkg = &pkgs[pkg_idx];
    if let Some(build) = &pkg.build_script {
        if build.any_global {
            return false;
        }
        for (path, analysis) in &build.files {
            files.insert(path.clone());
            files.extend(analysis.included_files.iter().cloned());
        }
    }
    if let Some(lib) = &pkg.lib {
        if lib.any_global {
            return false;
        }
        if !lib.root_file.is_empty() {
            let item = WorkItem::LibFile {
                pkg_idx,
                file: lib.root_file.clone(),
            };
            if visited.insert(item.clone()) {
                queue.push_back(item);
            }
        }
        for wide in &lib.crate_wide_files {
            let item = WorkItem::LibFile {
                pkg_idx,
                file: wide.clone(),
            };
            if visited.insert(item.clone()) {
                queue.push_back(item);
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn run_closure(
    pkgs: &[PackageGraph],
    root_pkg_idx: usize,
    local_target: Option<&TargetGraph>,
    visited_crates: &mut BTreeSet<usize>,
    visited: &mut BTreeSet<WorkItem>,
    queue: &mut VecDeque<WorkItem>,
    files: &mut BTreeSet<String>,
    bin_refs: &mut Vec<BinRef>,
) -> bool {
    while let Some(item) = queue.pop_front() {
        let (owner_pkg_idx, current_target, analysis, is_local_target) = match &item {
            WorkItem::LocalTargetFile(path) => {
                files.insert(path.clone());
                let Some(target) = local_target else {
                    continue;
                };
                let Some(analysis) = target.files.get(path) else {
                    continue;
                };
                (root_pkg_idx, target, analysis, true)
            }
            WorkItem::LibFile { pkg_idx, file } => {
                files.insert(file.clone());
                let Some(lib) = &pkgs[*pkg_idx].lib else {
                    continue;
                };
                let Some(analysis) = lib.files.get(file) else {
                    continue;
                };
                (*pkg_idx, lib, analysis, false)
            }
        };

        if analysis.triggers_global {
            return false;
        }

        files.extend(analysis.included_files.iter().cloned());
        bin_refs.extend(analysis.bin_refs.iter().cloned());

        let owner_pkg = &pkgs[owner_pkg_idx];

        for path_ref in &analysis.refs {
            match &path_ref.anchor {
                PathAnchor::Crate => {
                    enqueue_resolved(
                        current_target,
                        owner_pkg_idx,
                        is_local_target,
                        &path_ref.segments,
                        visited,
                        queue,
                    );
                }
                PathAnchor::SelfMod => {
                    let mut full = path_ref.from_mod.clone();
                    full.extend(path_ref.segments.iter().cloned());
                    enqueue_resolved(
                        current_target,
                        owner_pkg_idx,
                        is_local_target,
                        &full,
                        visited,
                        queue,
                    );
                }
                PathAnchor::Super(count) => {
                    let keep = path_ref.from_mod.len().saturating_sub(*count);
                    let mut full: Vec<String> = path_ref.from_mod[..keep].to_vec();
                    full.extend(path_ref.segments.iter().cloned());
                    enqueue_resolved(
                        current_target,
                        owner_pkg_idx,
                        is_local_target,
                        &full,
                        visited,
                        queue,
                    );
                }
                PathAnchor::Ident {
                    name,
                    leading_colon,
                } => {
                    // 1. Direct child module declared in this module (only without leading `::`).
                    if !leading_colon && path_ref.child_mods.contains(name) {
                        let mut full = path_ref.from_mod.clone();
                        full.push(name.clone());
                        full.extend(path_ref.segments.iter().cloned());
                        enqueue_resolved(
                            current_target,
                            owner_pkg_idx,
                            is_local_target,
                            &full,
                            visited,
                            queue,
                        );
                    }

                    // 2. Reference to this package's own lib crate (e.g. `mycrate::a` in tests/main).
                    if owner_pkg.lib_crate_name.as_deref() == Some(name.as_str())
                        && let Some(lib) = &owner_pkg.lib
                    {
                        if !enter_package_crate(
                            pkgs,
                            owner_pkg_idx,
                            visited_crates,
                            visited,
                            queue,
                            files,
                        ) {
                            return false;
                        }
                        enqueue_resolved(
                            lib,
                            owner_pkg_idx,
                            false,
                            &path_ref.segments,
                            visited,
                            queue,
                        );
                    }

                    // 3. Reference to a workspace member path dependency.
                    if let Some(&dep_idx) = owner_pkg.ws_deps.get(name) {
                        if !enter_package_crate(
                            pkgs,
                            dep_idx,
                            visited_crates,
                            visited,
                            queue,
                            files,
                        ) {
                            return false;
                        }
                        if let Some(dep_lib) = &pkgs[dep_idx].lib {
                            enqueue_resolved(
                                dep_lib,
                                dep_idx,
                                false,
                                &path_ref.segments,
                                visited,
                                queue,
                            );
                        }
                    }
                }
            }
        }
    }
    true
}

/// Maps `segments` to the longest matching module file in `target` (plus
/// intermediate parent module files along the path) and enqueues them.
fn enqueue_resolved(
    target: &TargetGraph,
    pkg_idx: usize,
    is_local_target: bool,
    segments: &[String],
    visited: &mut BTreeSet<WorkItem>,
    queue: &mut VecDeque<WorkItem>,
) {
    let mut longest_match = 0usize;
    for len in (0..=segments.len()).rev() {
        if target.mod_files.contains_key(&segments[..len]) {
            longest_match = len;
            break;
        }
    }
    for len in 0..=longest_match {
        if let Some(file) = target.mod_files.get(&segments[..len]) {
            let item = if is_local_target {
                WorkItem::LocalTargetFile(file.clone())
            } else {
                WorkItem::LibFile {
                    pkg_idx,
                    file: file.clone(),
                }
            };
            if visited.insert(item.clone()) {
                queue.push_back(item);
            }
        }
    }
}

fn apply_bin_refs(
    bin_closures: &[Vec<(String, Deps)>],
    pkg_idx: usize,
    bin_refs: &[BinRef],
    files: &mut BTreeSet<String>,
) -> bool {
    let bins = &bin_closures[pkg_idx];
    for bin_ref in bin_refs {
        match bin_ref {
            BinRef::Named(name) => {
                let norm = name.replace('-', "_");
                let mut matched = false;
                for (bin_name, deps) in bins {
                    if bin_name == name || bin_name.replace('-', "_") == norm {
                        matched = true;
                        match deps {
                            Deps::Global => return false,
                            Deps::Files(bin_files) => files.extend(bin_files.iter().cloned()),
                        }
                    }
                }
                if !matched {
                    // Conservative fallback: add all bins of the package.
                    for (_, deps) in bins {
                        match deps {
                            Deps::Global => return false,
                            Deps::Files(bin_files) => files.extend(bin_files.iter().cloned()),
                        }
                    }
                }
            }
            BinRef::Any => {
                for (_, deps) in bins {
                    match deps {
                        Deps::Global => return false,
                        Deps::Files(bin_files) => files.extend(bin_files.iter().cloned()),
                    }
                }
            }
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Module tree walker
// ---------------------------------------------------------------------------

fn walk_target(root: &Path, src_rel: &str, universe: &FileUniverse, is_lib: bool) -> TargetGraph {
    let mut graph = TargetGraph {
        root_file: src_rel.to_string(),
        ..TargetGraph::default()
    };
    let mut visited_files: BTreeSet<String> = BTreeSet::new();
    walk_module_file(
        root,
        src_rel,
        &[],
        true,
        universe,
        is_lib,
        &mut visited_files,
        &mut graph,
    );
    graph
}

#[allow(clippy::too_many_arguments)]
fn walk_module_file(
    root: &Path,
    file_rel: &str,
    mod_path: &[String],
    is_crate_root: bool,
    universe: &FileUniverse,
    is_lib: bool,
    visited_files: &mut BTreeSet<String>,
    graph: &mut TargetGraph,
) {
    graph
        .mod_files
        .insert(mod_path.to_vec(), file_rel.to_string());
    if !visited_files.insert(file_rel.to_string()) {
        return;
    }

    let abs_path = root.join(file_rel);
    let Ok(source) = fs::read_to_string(&abs_path) else {
        let analysis = FileAnalysis {
            triggers_global: true,
            ..FileAnalysis::default()
        };
        graph.any_global = true;
        graph.files.insert(file_rel.to_string(), analysis);
        return;
    };

    let Ok(tokens) = tokenize(&source) else {
        let analysis = FileAnalysis {
            triggers_global: true,
            ..FileAnalysis::default()
        };
        graph.any_global = true;
        graph.files.insert(file_rel.to_string(), analysis);
        return;
    };

    let mut analysis = FileAnalysis::default();
    let mut out_of_line_mods: Vec<OutOfLineMod> = Vec::new();
    let mut lib_test_mods: Vec<LibTestMod> = Vec::new();

    let file_dir = parent_dir(file_rel);
    let is_mod_rs_like = is_crate_root || file_rel == "mod.rs" || file_rel.ends_with("/mod.rs");

    analyze_scope(
        &tokens,
        file_rel,
        &file_dir,
        mod_path,
        &[],
        is_lib,
        &mut analysis,
        &mut out_of_line_mods,
        &mut lib_test_mods,
        &mut graph.mod_files,
    );

    if analysis.has_tests {
        graph.has_tests = true;
    }
    if analysis.crate_wide_dep {
        graph.crate_wide_files.insert(file_rel.to_string());
    }
    if analysis.triggers_global {
        graph.any_global = true;
    }
    graph.files.insert(file_rel.to_string(), analysis);
    graph.lib_test_mods.extend(lib_test_mods);

    for child in out_of_line_mods {
        let child_file = resolve_mod_file(
            root,
            file_rel,
            &file_dir,
            is_mod_rs_like,
            &child.inline_mods,
            &child.name,
            child.path_attr.as_deref(),
            universe,
        );
        let Some(child_rel) = child_file else {
            continue;
        };
        let mut child_mod_path = child.parent_mod_path.clone();
        child_mod_path.push(child.name.clone());

        if is_lib && child.is_cfg_test {
            graph.lib_test_mods.push(LibTestMod {
                mod_path: child_mod_path.join("::"),
                root_files: vec![child_rel.clone(), file_rel.to_string()],
            });
        }

        walk_module_file(
            root,
            &child_rel,
            &child_mod_path,
            false,
            universe,
            is_lib,
            visited_files,
            graph,
        );
    }
}

#[derive(Debug)]
struct OutOfLineMod {
    name: String,
    parent_mod_path: Vec<String>,
    inline_mods: Vec<String>,
    path_attr: Option<String>,
    is_cfg_test: bool,
}

#[allow(clippy::too_many_arguments)]
fn resolve_mod_file(
    root: &Path,
    file_rel: &str,
    file_dir: &str,
    is_mod_rs_like: bool,
    inline_mods: &[String],
    mod_name: &str,
    path_attr: Option<&str>,
    universe: &FileUniverse,
) -> Option<String> {
    let mut base_dir = if is_mod_rs_like {
        file_dir.to_string()
    } else {
        let stem = file_stem(file_rel);
        join_rel(file_dir, stem)
    };
    for inline in inline_mods {
        base_dir = join_rel(&base_dir, inline);
    }

    if let Some(attr) = path_attr {
        let candidate = normalize_rel_path(&join_rel(&base_dir, attr));
        if exists_in_repo(root, universe, &candidate) {
            return Some(candidate);
        }
        // Fallback: relative to the file's own directory.
        let fallback = normalize_rel_path(&join_rel(file_dir, attr));
        if exists_in_repo(root, universe, &fallback) {
            return Some(fallback);
        }
        return None;
    }

    let direct = normalize_rel_path(&join_rel(&base_dir, &format!("{mod_name}.rs")));
    if exists_in_repo(root, universe, &direct) {
        return Some(direct);
    }
    let nested = normalize_rel_path(&join_rel(&base_dir, &format!("{mod_name}/mod.rs")));
    if exists_in_repo(root, universe, &nested) {
        return Some(nested);
    }
    None
}

fn exists_in_repo(root: &Path, universe: &FileUniverse, rel: &str) -> bool {
    universe.contains(rel) || root.join(rel).is_file()
}

// ---------------------------------------------------------------------------
// Token-stream analyzer
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct PendingAttrs {
    is_cfg_test: bool,
    is_test_attr: bool,
    path_attr: Option<String>,
    non_literal_path_attr: bool,
}

#[allow(clippy::too_many_arguments)]
fn analyze_scope(
    tokens: &[Token],
    file_rel: &str,
    file_dir: &str,
    mod_path: &[String],
    inline_mods: &[String],
    is_lib: bool,
    analysis: &mut FileAnalysis,
    out_of_line_mods: &mut Vec<OutOfLineMod>,
    lib_test_mods: &mut Vec<LibTestMod>,
    mod_files: &mut BTreeMap<Vec<String>, String>,
) {
    // First pass in this scope: collect defined types and direct child module names
    // so `impl` checks and child-mod path resolution have complete information.
    let mut defined_types: BTreeSet<String> = BTreeSet::new();
    let mut child_mods: BTreeSet<String> = BTreeSet::new();
    collect_scope_decls(tokens, &mut defined_types, &mut child_mods);

    let mut attrs = PendingAttrs::default();
    let mut has_top_level_test = false;
    let mut i = 0usize;

    while i < tokens.len() {
        // Check string literals anywhere for `CARGO_BIN_EXE_`.
        if let Token::Str(s) = &tokens[i] {
            check_bin_exe_literal(s, &mut analysis.bin_refs);
        }

        // Attributes: `#[...]` or `#![...]`
        if tokens[i] == Token::Punct('#') {
            let next_idx = if tokens.get(i + 1) == Some(&Token::Punct('!')) {
                i + 2
            } else {
                i + 1
            };
            if let Some(Token::Group(Delim::Bracket, inner)) = tokens.get(next_idx) {
                inspect_attribute(inner, file_dir, &mut attrs, analysis);
                i = next_idx + 1;
                continue;
            }
        }

        // `mod <ident>;` or `mod <ident> { ... }`
        if is_kw(&tokens[i], "mod")
            && let Some(Token::Ident { name: mod_name, .. }) = tokens.get(i + 1)
        {
            if tokens.get(i + 2) == Some(&Token::Punct(';')) {
                if attrs.non_literal_path_attr {
                    analysis.triggers_global = true;
                }
                if attrs.is_cfg_test {
                    analysis.has_tests = true;
                }
                out_of_line_mods.push(OutOfLineMod {
                    name: mod_name.clone(),
                    parent_mod_path: mod_path.to_vec(),
                    inline_mods: inline_mods.to_vec(),
                    path_attr: attrs.path_attr.take(),
                    is_cfg_test: attrs.is_cfg_test,
                });
                attrs = PendingAttrs::default();
                i += 3;
                continue;
            } else if let Some(Token::Group(Delim::Brace, body)) = tokens.get(i + 2) {
                let mut next_mod_path = mod_path.to_vec();
                next_mod_path.push(mod_name.clone());
                let mut next_inline = inline_mods.to_vec();
                next_inline.push(mod_name.clone());

                mod_files.insert(next_mod_path.clone(), file_rel.to_string());
                if attrs.is_cfg_test {
                    analysis.has_tests = true;
                    if is_lib {
                        lib_test_mods.push(LibTestMod {
                            mod_path: next_mod_path.join("::"),
                            root_files: vec![file_rel.to_string()],
                        });
                    }
                }
                attrs = PendingAttrs::default();

                analyze_scope(
                    body,
                    file_rel,
                    file_dir,
                    &next_mod_path,
                    &next_inline,
                    is_lib,
                    analysis,
                    out_of_line_mods,
                    lib_test_mods,
                    mod_files,
                );
                i += 3;
                continue;
            }
        }

        // `#[test]` on a top-level `fn` (not inside a `#[cfg(test)] mod`).
        if is_kw(&tokens[i], "fn") && attrs.is_test_attr {
            analysis.has_tests = true;
            has_top_level_test = true;
        }

        // `macro_rules!`
        if is_kw(&tokens[i], "macro_rules") && tokens.get(i + 1) == Some(&Token::Punct('!')) {
            analysis.crate_wide_dep = true;
        }

        // `use ...;`
        if is_kw(&tokens[i], "use") {
            let end = find_semicolon(tokens, i + 1);
            let slice = &tokens[i + 1..end];
            if slice
                .iter()
                .any(|t| matches!(t, Token::Ident { name, .. } if name == "linkme"))
            {
                analysis.triggers_global = true;
            }
            extract_use_tree(slice, mod_path, &child_mods, &mut analysis.refs);
            attrs = PendingAttrs::default();
            i = if end < tokens.len() { end + 1 } else { end };
            continue;
        }

        // `impl ... { ... }` item (not `impl Trait` in type position).
        if is_kw(&tokens[i], "impl")
            && is_impl_item_position(tokens, i)
            && let Some(brace_idx) = find_impl_body(tokens, i + 1)
        {
            let header = &tokens[i + 1..brace_idx];
            check_impl_header(header, &defined_types, analysis);
            // Also scan the header for path references!
            scan_expr_tokens(
                header,
                file_dir,
                mod_path,
                &child_mods,
                &defined_types,
                analysis,
            );
            if let Some(Token::Group(Delim::Brace, body)) = tokens.get(brace_idx) {
                scan_expr_tokens(
                    body,
                    file_dir,
                    mod_path,
                    &child_mods,
                    &defined_types,
                    analysis,
                );
            }
            attrs = PendingAttrs::default();
            i = brace_idx + 1;
            continue;
        }

        // Reset pending attrs on item-starting keywords or semicolons/braces.
        if is_item_keyword(&tokens[i])
            || tokens[i] == Token::Punct(';')
            || matches!(tokens[i], Token::Group(Delim::Brace, _))
        {
            attrs = PendingAttrs::default();
        }

        // Scan the current token (and any nested group) for paths, includes, macros, etc.
        i = scan_one_token(
            tokens,
            i,
            file_dir,
            mod_path,
            &child_mods,
            &defined_types,
            analysis,
        );
    }

    if is_lib && has_top_level_test && lib_test_mods.is_empty() {
        lib_test_mods.push(LibTestMod {
            mod_path: mod_path.join("::"),
            root_files: vec![file_rel.to_string()],
        });
    }
}

/// Scans a flat slice of tokens inside an expression/item body for path
/// references, `include*!`, `inventory::`, `linkme::`, `cargo_bin(`,
/// `CARGO_BIN_EXE_`, `macro_rules!`, `impl` items, and attributes.
fn scan_expr_tokens(
    tokens: &[Token],
    file_dir: &str,
    mod_path: &[String],
    child_mods: &BTreeSet<String>,
    defined_types: &BTreeSet<String>,
    analysis: &mut FileAnalysis,
) {
    let mut i = 0usize;
    while i < tokens.len() {
        if let Token::Str(s) = &tokens[i] {
            check_bin_exe_literal(s, &mut analysis.bin_refs);
        }
        if tokens[i] == Token::Punct('#') {
            let next_idx = if tokens.get(i + 1) == Some(&Token::Punct('!')) {
                i + 2
            } else {
                i + 1
            };
            if let Some(Token::Group(Delim::Bracket, inner)) = tokens.get(next_idx) {
                let mut dummy_attrs = PendingAttrs::default();
                inspect_attribute(inner, file_dir, &mut dummy_attrs, analysis);
                i = next_idx + 1;
                continue;
            }
        }
        if is_kw(&tokens[i], "macro_rules") && tokens.get(i + 1) == Some(&Token::Punct('!')) {
            analysis.crate_wide_dep = true;
        }
        if is_kw(&tokens[i], "use") {
            let end = find_semicolon(tokens, i + 1);
            let slice = &tokens[i + 1..end];
            if slice
                .iter()
                .any(|t| matches!(t, Token::Ident { name, .. } if name == "linkme"))
            {
                analysis.triggers_global = true;
            }
            extract_use_tree(slice, mod_path, child_mods, &mut analysis.refs);
            i = if end < tokens.len() { end + 1 } else { end };
            continue;
        }
        if is_kw(&tokens[i], "impl")
            && is_impl_item_position(tokens, i)
            && let Some(brace_idx) = find_impl_body(tokens, i + 1)
        {
            let header = &tokens[i + 1..brace_idx];
            check_impl_header(header, defined_types, analysis);
            scan_expr_tokens(
                header,
                file_dir,
                mod_path,
                child_mods,
                defined_types,
                analysis,
            );
            if let Some(Token::Group(Delim::Brace, body)) = tokens.get(brace_idx) {
                scan_expr_tokens(
                    body,
                    file_dir,
                    mod_path,
                    child_mods,
                    defined_types,
                    analysis,
                );
            }
            i = brace_idx + 1;
            continue;
        }
        i = scan_one_token(
            tokens,
            i,
            file_dir,
            mod_path,
            child_mods,
            defined_types,
            analysis,
        );
    }
}

/// Processes token at `i` for path expressions, `include*!`, `cargo_bin(`,
/// `inventory::`, `linkme::`, and recurses into nested token groups.
/// Returns the next token index to inspect.
#[allow(clippy::too_many_arguments)]
fn scan_one_token(
    tokens: &[Token],
    i: usize,
    file_dir: &str,
    mod_path: &[String],
    child_mods: &BTreeSet<String>,
    defined_types: &BTreeSet<String>,
    analysis: &mut FileAnalysis,
) -> usize {
    // Recurse into any delimited group.
    if let Token::Group(_, inner) = &tokens[i] {
        scan_expr_tokens(
            inner,
            file_dir,
            mod_path,
            child_mods,
            defined_types,
            analysis,
        );
        return i + 1;
    }

    // `cargo_bin(...)`
    if let Token::Ident { name, .. } = &tokens[i]
        && name == "cargo_bin"
        && let Some(Token::Group(Delim::Paren, args)) = tokens.get(i + 1)
    {
        if args.len() == 1
            && let Token::Str(bin_name) = &args[0]
        {
            analysis.bin_refs.push(BinRef::Named(bin_name.clone()));
        } else {
            analysis.bin_refs.push(BinRef::Any);
        }
        scan_expr_tokens(
            args,
            file_dir,
            mod_path,
            child_mods,
            defined_types,
            analysis,
        );
        return i + 2;
    }

    // `include!`, `include_str!`, `include_bytes!`
    if let Token::Ident { name, .. } = &tokens[i]
        && matches!(name.as_str(), "include" | "include_str" | "include_bytes")
        && tokens.get(i + 1) == Some(&Token::Punct('!'))
        && let Some(Token::Group(_, args)) = tokens.get(i + 2)
    {
        handle_include_macro(args, file_dir, analysis);
        return i + 3;
    }

    // Path starting with `::` or an identifier followed by `::`.
    let leading_colon = tokens[i] == Token::ColonColon;
    let start_ident_idx = if leading_colon { i + 1 } else { i };
    if let Some(Token::Ident { name: first, .. }) = tokens.get(start_ident_idx)
        && tokens.get(start_ident_idx + 1) == Some(&Token::ColonColon)
    {
        // Collect all `::ident` segments.
        let mut segs = vec![first.clone()];
        let mut pos = start_ident_idx + 1;
        while tokens.get(pos) == Some(&Token::ColonColon) {
            if let Some(Token::Ident { name: seg, .. }) = tokens.get(pos + 1) {
                segs.push(seg.clone());
                pos += 2;
            } else {
                break;
            }
        }

        // Check `inventory::` and `linkme::`.
        if matches!(first.as_str(), "inventory" | "linkme") {
            analysis.triggers_global = true;
        }

        // Check qualified `std::include_str!` / `core::include_bytes!` / `std::include!`.
        if let Some(last) = segs.last()
            && matches!(last.as_str(), "include" | "include_str" | "include_bytes")
            && tokens.get(pos) == Some(&Token::Punct('!'))
            && let Some(Token::Group(_, args)) = tokens.get(pos + 1)
        {
            handle_include_macro(args, file_dir, analysis);
            return pos + 2;
        }

        // Check qualified `...::cargo_bin(...)`.
        if segs.last().map(String::as_str) == Some("cargo_bin")
            && let Some(Token::Group(Delim::Paren, args)) = tokens.get(pos)
        {
            if args.len() == 1
                && let Token::Str(bin_name) = &args[0]
            {
                analysis.bin_refs.push(BinRef::Named(bin_name.clone()));
            } else {
                analysis.bin_refs.push(BinRef::Any);
            }
            scan_expr_tokens(
                args,
                file_dir,
                mod_path,
                child_mods,
                defined_types,
                analysis,
            );
            return pos + 1;
        }

        if let Some(path_ref) = build_path_ref(&segs, leading_colon, mod_path, child_mods) {
            analysis.refs.push(path_ref);
        }
        return pos;
    }

    i + 1
}

fn handle_include_macro(args: &[Token], file_dir: &str, analysis: &mut FileAnalysis) {
    if args.len() == 1
        && let Token::Str(rel) = &args[0]
    {
        let resolved = normalize_rel_path(&join_rel(file_dir, rel));
        analysis.included_files.insert(resolved);
    } else {
        analysis.triggers_global = true;
    }
}

fn check_bin_exe_literal(s: &str, bin_refs: &mut Vec<BinRef>) {
    if let Some(rest) = s.strip_prefix("CARGO_BIN_EXE_") {
        if rest.is_empty() {
            bin_refs.push(BinRef::Any);
        } else {
            bin_refs.push(BinRef::Named(rest.to_string()));
        }
    } else if s.contains("CARGO_BIN_EXE_") {
        bin_refs.push(BinRef::Any);
    }
}

fn inspect_attribute(
    inner: &[Token],
    file_dir: &str,
    attrs: &mut PendingAttrs,
    analysis: &mut FileAnalysis,
) {
    // Also scan inside attributes for `#[doc = include_str!("...")]` or `CARGO_BIN_EXE_`.
    let empty_set = BTreeSet::new();
    scan_expr_tokens(inner, file_dir, &[], &empty_set, &empty_set, analysis);

    let Some(Token::Ident { name: first, .. }) = inner.first() else {
        return;
    };

    // Collect attribute path segments (e.g. `ctor::ctor`, `tokio::test`, `linkme::distributed_slice`).
    let mut attr_path = vec![first.as_str()];
    let mut pos = 1usize;
    while inner.get(pos) == Some(&Token::ColonColon) {
        if let Some(Token::Ident { name, .. }) = inner.get(pos + 1) {
            attr_path.push(name.as_str());
            pos += 2;
        } else {
            break;
        }
    }

    match attr_path.as_slice() {
        ["macro_export"] => {
            analysis.crate_wide_dep = true;
        }
        ["ctor"] | ["dtor"] | [.., "ctor"] | [.., "dtor"] => {
            analysis.triggers_global = true;
        }
        ["distributed_slice"] | ["linkme", ..] => {
            analysis.triggers_global = true;
        }
        ["test"] | [.., "test"] => {
            attrs.is_test_attr = true;
            analysis.has_tests = true;
        }
        ["cfg"] => {
            if let Some(Token::Group(Delim::Paren, cfg_tokens)) = inner.get(pos)
                && cfg_mentions_test(cfg_tokens)
            {
                attrs.is_cfg_test = true;
                analysis.has_tests = true;
            }
        }
        ["path"] if inner.get(pos) == Some(&Token::Punct('=')) => {
            if inner.len() == pos + 2
                && let Some(Token::Str(path)) = inner.get(pos + 1)
            {
                attrs.path_attr = Some(path.clone());
            } else {
                attrs.non_literal_path_attr = true;
            }
        }
        _ => {}
    }
}

/// True if a `cfg(...)` predicate enables `test` (e.g. `cfg(test)`, `cfg(all(test, unix))`),
/// ignoring `not(test)`.
fn cfg_mentions_test(tokens: &[Token]) -> bool {
    let mut i = 0usize;
    while i < tokens.len() {
        if is_kw(&tokens[i], "not")
            && matches!(tokens.get(i + 1), Some(Token::Group(Delim::Paren, _)))
        {
            i += 2;
            continue;
        }
        if is_kw(&tokens[i], "test") {
            return true;
        }
        if let Token::Group(Delim::Paren, inner) = &tokens[i]
            && cfg_mentions_test(inner)
        {
            return true;
        }
        i += 1;
    }
    false
}

/// First-pass scan of a scope to collect `struct`/`enum`/`union`/`trait`/`type`
/// definitions and direct `mod <name>` declarations.
fn collect_scope_decls(
    tokens: &[Token],
    defined_types: &mut BTreeSet<String>,
    child_mods: &mut BTreeSet<String>,
) {
    let mut i = 0usize;
    while i < tokens.len() {
        if is_kw(&tokens[i], "struct")
            || is_kw(&tokens[i], "enum")
            || is_kw(&tokens[i], "union")
            || is_kw(&tokens[i], "trait")
        {
            if let Some(Token::Ident { name, .. }) = tokens.get(i + 1) {
                defined_types.insert(name.clone());
            }
        } else if is_kw(&tokens[i], "type")
            && let Some(Token::Ident { name, .. }) = tokens.get(i + 1)
        {
            defined_types.insert(name.clone());
        } else if is_kw(&tokens[i], "mod")
            && let Some(Token::Ident { name, .. }) = tokens.get(i + 1)
            && matches!(
                tokens.get(i + 2),
                Some(Token::Punct(';')) | Some(Token::Group(Delim::Brace, _))
            )
        {
            child_mods.insert(name.clone());
        }
        i += 1;
    }
}

/// True when `impl` at `tokens[idx]` starts an `impl` item rather than an
/// `impl Trait` type in a function signature or type alias.
fn is_impl_item_position(tokens: &[Token], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    match &tokens[idx - 1] {
        Token::Punct(';') => true,
        Token::Group(Delim::Brace | Delim::Bracket, _) => true,
        Token::Ident {
            name,
            is_raw: false,
        } => matches!(name.as_str(), "unsafe" | "default"),
        _ => false,
    }
}

/// Finds the index of the `{ ... }` body of an `impl` item starting at `start`.
fn find_impl_body(tokens: &[Token], start: usize) -> Option<usize> {
    for (offset, tok) in tokens[start..].iter().enumerate() {
        match tok {
            Token::Group(Delim::Brace, _) => return Some(start + offset),
            Token::Punct(';') => return None,
            _ => {}
        }
    }
    None
}

/// Checks an `impl` header (tokens between `impl` and `{`):
/// - inherent `impl T`: if `T` is not in `defined_types` -> `crate_wide_dep = true`
/// - `impl Trait for T`: if neither `Trait` nor `T` is in `defined_types` -> `crate_wide_dep = true`
fn check_impl_header(
    header: &[Token],
    defined_types: &BTreeSet<String>,
    analysis: &mut FileAnalysis,
) {
    let mut pos = 0usize;

    // Skip optional generic parameters `<...>`.
    if header.get(pos) == Some(&Token::Punct('<')) {
        pos = skip_angle_brackets(header, pos);
    }

    // Skip optional `const` or `!`.
    while let Some(tok) = header.get(pos) {
        if is_kw(tok, "const") || *tok == Token::Punct('!') {
            pos += 1;
        } else {
            break;
        }
    }

    // Split at `for` (at angle-bracket depth 0) or `where`.
    let mut depth = 0usize;
    let mut for_pos: Option<usize> = None;
    let mut where_pos: usize = header.len();
    for (idx, tok) in header.iter().enumerate().skip(pos) {
        match tok {
            Token::Punct('<') => depth += 1,
            Token::Punct('>') => depth = depth.saturating_sub(1),
            t if depth == 0 && is_kw(t, "for") && for_pos.is_none() => {
                for_pos = Some(idx);
            }
            t if depth == 0 && is_kw(t, "where") => {
                where_pos = idx;
                break;
            }
            _ => {}
        }
    }

    if let Some(fpos) = for_pos {
        let trait_slice = &header[pos..fpos];
        let target_slice = &header[fpos + 1..where_pos];
        let trait_name = extract_primary_type_ident(trait_slice);
        let target_name = extract_primary_type_ident(target_slice);

        let trait_local = trait_name
            .as_deref()
            .is_some_and(|n| defined_types.contains(n));
        let target_local = target_name
            .as_deref()
            .is_some_and(|n| defined_types.contains(n));

        if !trait_local && !target_local {
            analysis.crate_wide_dep = true;
        }
    } else {
        let target_slice = &header[pos..where_pos];
        let target_name = extract_primary_type_ident(target_slice);
        let target_local = target_name
            .as_deref()
            .is_some_and(|n| defined_types.contains(n));
        if !target_local {
            analysis.crate_wide_dep = true;
        }
    }
}

fn skip_angle_brackets(tokens: &[Token], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Punct('<') => depth += 1,
            Token::Punct('>') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    tokens.len()
}

/// Extracts the primary type/trait identifier from a type slice such as
/// `&'a mut crate::foo::Bar<T>` -> `Some("Bar")`.
fn extract_primary_type_ident(tokens: &[Token]) -> Option<String> {
    let mut i = 0usize;
    // Skip leading `&`, `*`, `'lifetime`, `mut`, `const`, `dyn`, `::`.
    while let Some(tok) = tokens.get(i) {
        match tok {
            Token::Punct('&' | '*') | Token::Lifetime(_) | Token::ColonColon => i += 1,
            t if is_kw(t, "mut") || is_kw(t, "const") || is_kw(t, "dyn") => i += 1,
            _ => break,
        }
    }
    // Walk `ident (:: ident)*` stopping before `<` or anything else.
    let mut last_ident: Option<String> = None;
    while let Some(tok) = tokens.get(i) {
        match tok {
            Token::Ident { name, .. } => {
                last_ident = Some(name.clone());
                i += 1;
                if tokens.get(i) == Some(&Token::ColonColon) {
                    i += 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    last_ident
}

/// Expands a `use` tree (everything between `use` and `;`) into `PathRef`s.
fn extract_use_tree(
    tokens: &[Token],
    mod_path: &[String],
    child_mods: &BTreeSet<String>,
    out: &mut Vec<PathRef>,
) {
    let leading_colon = tokens.first() == Some(&Token::ColonColon);
    let slice = if leading_colon { &tokens[1..] } else { tokens };
    expand_use_tree(slice, &[], leading_colon, mod_path, child_mods, out);
}

fn expand_use_tree(
    tokens: &[Token],
    prefix: &[String],
    leading_colon: bool,
    mod_path: &[String],
    child_mods: &BTreeSet<String>,
    out: &mut Vec<PathRef>,
) {
    // Split top-level comma-separated entries (inside `{ ... }` groups).
    for part in split_top_level_commas(tokens) {
        if part.is_empty() {
            continue;
        }
        let mut current = prefix.to_vec();
        let mut i = 0usize;
        let mut part_leading_colon = leading_colon;

        if prefix.is_empty() && part.first() == Some(&Token::ColonColon) {
            part_leading_colon = true;
            i = 1;
        }

        let mut expanded_group = false;
        while i < part.len() {
            match &part[i] {
                Token::Ident { name, .. } => {
                    if is_kw(&part[i], "as") {
                        break;
                    }
                    if name == "self" && !current.is_empty() {
                        // `use a::b::{self}` refers to `a::b`.
                        i += 1;
                        continue;
                    }
                    current.push(name.clone());
                    i += 1;
                }
                Token::ColonColon => {
                    i += 1;
                }
                Token::Punct('*') => {
                    break;
                }
                Token::Group(Delim::Brace, inner) => {
                    expand_use_tree(
                        inner,
                        &current,
                        part_leading_colon,
                        mod_path,
                        child_mods,
                        out,
                    );
                    expanded_group = true;
                    break;
                }
                _ => break,
            }
        }

        if !expanded_group
            && !current.is_empty()
            && let Some(path_ref) =
                build_path_ref(&current, part_leading_colon, mod_path, child_mods)
        {
            out.push(path_ref);
        }
    }
}

fn split_top_level_commas(tokens: &[Token]) -> Vec<&[Token]> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if *tok == Token::Punct(',') {
            parts.push(&tokens[start..idx]);
            start = idx + 1;
        }
    }
    if start <= tokens.len() {
        parts.push(&tokens[start..]);
    }
    parts
}

fn build_path_ref(
    segs: &[String],
    leading_colon: bool,
    mod_path: &[String],
    child_mods: &BTreeSet<String>,
) -> Option<PathRef> {
    let first = segs.first()?;
    if !leading_colon && first == "crate" {
        return Some(PathRef {
            from_mod: mod_path.to_vec(),
            child_mods: child_mods.clone(),
            anchor: PathAnchor::Crate,
            segments: segs[1..].to_vec(),
        });
    }
    if !leading_colon && first == "self" {
        return Some(PathRef {
            from_mod: mod_path.to_vec(),
            child_mods: child_mods.clone(),
            anchor: PathAnchor::SelfMod,
            segments: segs[1..].to_vec(),
        });
    }
    if !leading_colon && first == "super" {
        let count = segs.iter().take_while(|s| s.as_str() == "super").count();
        return Some(PathRef {
            from_mod: mod_path.to_vec(),
            child_mods: child_mods.clone(),
            anchor: PathAnchor::Super(count),
            segments: segs[count..].to_vec(),
        });
    }
    Some(PathRef {
        from_mod: mod_path.to_vec(),
        child_mods: child_mods.clone(),
        anchor: PathAnchor::Ident {
            name: first.clone(),
            leading_colon,
        },
        segments: segs[1..].to_vec(),
    })
}

fn find_semicolon(tokens: &[Token], start: usize) -> usize {
    for (offset, tok) in tokens[start..].iter().enumerate() {
        if *tok == Token::Punct(';') {
            return start + offset;
        }
    }
    tokens.len()
}

fn is_kw(tok: &Token, kw: &str) -> bool {
    matches!(tok, Token::Ident { name, is_raw: false } if name == kw)
}

fn is_item_keyword(tok: &Token) -> bool {
    matches!(
        tok,
        Token::Ident { name, is_raw: false }
            if matches!(
                name.as_str(),
                "fn" | "struct" | "enum" | "union" | "trait" | "type" | "const" | "static" | "extern"
            )
    )
}

// ---------------------------------------------------------------------------
// Rust lexer (comments, strings, raw strings, char/lifetimes, balanced groups)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delim {
    Paren,
    Bracket,
    Brace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ident { name: String, is_raw: bool },
    Str(String),
    Lifetime(String),
    ColonColon,
    Arrow,
    Punct(char),
    Group(Delim, Vec<Token>),
}

#[derive(Debug)]
struct LexError;

fn tokenize(src: &str) -> Result<Vec<Token>, LexError> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<(Delim, Vec<Token>)> = Vec::new();
    let mut current: Vec<Token> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment `//...`
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Nested block comment `/* ... */`
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return Err(LexError);
            }
            continue;
        }

        // Raw strings: `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`
        if let Some((content, next_i)) = try_lex_raw_string(src, i)? {
            current.push(Token::Str(content));
            i = next_i;
            continue;
        }

        // Byte / C string literals: `b"..."`, `c"..."`
        if (b == b'b' || b == b'c') && bytes.get(i + 1) == Some(&b'"') {
            let (content, next_i) = lex_quoted_string(src, i + 1)?;
            current.push(Token::Str(content));
            i = next_i;
            continue;
        }

        // Byte char literal: `b'...'`
        if b == b'b' && bytes.get(i + 1) == Some(&b'\'') {
            i = lex_char_literal(src, i + 1)?;
            continue;
        }

        // Normal string literal: `"..."`
        if b == b'"' {
            let (content, next_i) = lex_quoted_string(src, i)?;
            current.push(Token::Str(content));
            i = next_i;
            continue;
        }

        // Raw identifier: `r#ident`
        if b == b'r'
            && bytes.get(i + 1) == Some(&b'#')
            && bytes.get(i + 2).is_some_and(|c| is_ident_start_byte(*c))
        {
            let start = i + 2;
            let mut end = start;
            while end < bytes.len() && is_ident_continue_byte(bytes[end]) {
                end += 1;
            }
            current.push(Token::Ident {
                name: src[start..end].to_string(),
                is_raw: true,
            });
            i = end;
            continue;
        }

        // Char literal vs lifetime starting with `'`
        if b == b'\'' {
            if let Some(next_i) = try_lex_char_literal(src, i) {
                i = next_i;
                continue;
            }
            // Lifetime `'ident` or `'_`
            if bytes.get(i + 1).is_some_and(|c| is_ident_start_byte(*c)) {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && is_ident_continue_byte(bytes[end]) {
                    end += 1;
                }
                current.push(Token::Lifetime(src[start..end].to_string()));
                i = end;
                continue;
            }
            return Err(LexError);
        }

        // Identifiers (ASCII or UTF-8)
        if is_ident_start_byte(b) {
            let start = i;
            let mut end = start;
            while end < bytes.len() && is_ident_continue_byte(bytes[end]) {
                end += 1;
            }
            current.push(Token::Ident {
                name: src[start..end].to_string(),
                is_raw: false,
            });
            i = end;
            continue;
        }

        // Numbers (skip cleanly so `1e-5` or `0x1f` don't confuse ident scanning)
        if b.is_ascii_digit() {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            continue;
        }

        // Opening delimiters
        if let Some(delim) = match b {
            b'(' => Some(Delim::Paren),
            b'[' => Some(Delim::Bracket),
            b'{' => Some(Delim::Brace),
            _ => None,
        } {
            stack.push((delim, std::mem::take(&mut current)));
            i += 1;
            continue;
        }

        // Closing delimiters
        if let Some(delim) = match b {
            b')' => Some(Delim::Paren),
            b']' => Some(Delim::Bracket),
            b'}' => Some(Delim::Brace),
            _ => None,
        } {
            let Some((open_delim, mut parent)) = stack.pop() else {
                return Err(LexError);
            };
            if open_delim != delim {
                return Err(LexError);
            }
            let group_tokens = std::mem::take(&mut current);
            parent.push(Token::Group(delim, group_tokens));
            current = parent;
            i += 1;
            continue;
        }

        // Multi-char punctuation: `::` and `->`
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            current.push(Token::ColonColon);
            i += 2;
            continue;
        }
        if b == b'-' && bytes.get(i + 1) == Some(&b'>') {
            current.push(Token::Arrow);
            i += 2;
            continue;
        }

        // Single-char punctuation
        if let Some(ch) = src[i..].chars().next() {
            current.push(Token::Punct(ch));
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    if !stack.is_empty() {
        return Err(LexError);
    }

    Ok(current)
}

fn is_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_ident_continue_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Attempts to lex `r"..."`, `r#"..."#`, `br#"..."#`, or `cr#"..."#`.
fn try_lex_raw_string(src: &str, start: usize) -> Result<Option<(String, usize)>, LexError> {
    let bytes = src.as_bytes();
    let r_pos = if bytes[start] == b'r' {
        start
    } else if (bytes[start] == b'b' || bytes[start] == b'c') && bytes.get(start + 1) == Some(&b'r')
    {
        start + 1
    } else {
        return Ok(None);
    };

    let mut pos = r_pos + 1;
    let mut hashes = 0usize;
    while bytes.get(pos) == Some(&b'#') {
        hashes += 1;
        pos += 1;
    }
    if bytes.get(pos) != Some(&b'"') {
        return Ok(None);
    }
    let content_start = pos + 1;
    let mut i = content_start;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut end_hashes = 0usize;
            while end_hashes < hashes && bytes.get(i + 1 + end_hashes) == Some(&b'#') {
                end_hashes += 1;
            }
            if end_hashes == hashes {
                let content = src[content_start..i].to_string();
                return Ok(Some((content, i + 1 + hashes)));
            }
        }
        i += 1;
    }
    Err(LexError)
}

/// Lexes a double-quoted string starting at `start` (pointing at `"`).
fn lex_quoted_string(src: &str, start: usize) -> Result<(String, usize), LexError> {
    let mut out = String::new();
    let mut chars = src[start + 1..].char_indices();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, start + 1 + offset + 1)),
            '\\' => {
                let Some((_, esc)) = chars.next() else {
                    return Err(LexError);
                };
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    '0' => out.push('\0'),
                    '\n' | '\r' => {
                        // Line continuation escape: skip following whitespace.
                        while let Some((_, next_ch)) = chars.clone().next() {
                            if next_ch.is_whitespace() {
                                chars.next();
                            } else {
                                break;
                            }
                        }
                    }
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    Err(LexError)
}

/// Lexes a char literal starting at `start` (pointing at `'`).
fn lex_char_literal(src: &str, start: usize) -> Result<usize, LexError> {
    try_lex_char_literal(src, start).ok_or(LexError)
}

/// Returns `Some(next_index)` if `src[start..]` starts with a valid char literal,
/// or `None` if it is a lifetime.
fn try_lex_char_literal(src: &str, start: usize) -> Option<usize> {
    let rest = &src[start + 1..];
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first == '\'' || first == '\n' || first == '\r' {
        return None;
    }
    if first == '\\' {
        let (_, esc) = chars.next()?;
        match esc {
            'x' => {
                chars.next()?;
                chars.next()?;
            }
            'u' => {
                let (_, brace) = chars.next()?;
                if brace != '{' {
                    return None;
                }
                loop {
                    let (_, c) = chars.next()?;
                    if c == '}' {
                        break;
                    }
                }
            }
            _ => {}
        }
        let (end_off, close) = chars.next()?;
        if close == '\'' {
            return Some(start + 1 + end_off + 1);
        }
        return None;
    }
    let (end_off, close) = chars.next()?;
    if close == '\'' {
        Some(start + 1 + end_off + 1)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Path helpers
// ---------------------------------------------------------------------------

/// Converts an absolute `path` to a repository-relative `/` path under `root`.
fn relativize(root: &Path, path: &Path) -> Option<String> {
    if let Ok(rel) = path.strip_prefix(root) {
        return Some(path_to_slash(rel));
    }
    let canon_root = fs::canonicalize(root).ok()?;
    let canon_path = fs::canonicalize(path).ok()?;
    let rel = canon_path.strip_prefix(&canon_root).ok()?;
    Some(path_to_slash(rel))
}

fn path_to_slash(path: &Path) -> String {
    let mut parts = Vec::new();
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    parts.join("/")
}

fn parent_dir(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn file_stem(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.strip_suffix(".rs").unwrap_or(name)
}

fn join_rel(dir: &str, child: &str) -> String {
    let child = child.replace('\\', "/");
    let child = child.trim_start_matches("./");
    if dir.is_empty() {
        child.to_string()
    } else if child.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{child}")
    }
}

fn normalize_rel_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let pb: PathBuf = out.iter().collect();
    path_to_slash(&pb)
}
