//! Built-in stack presets (DEC-004) and the edit-tool lists used by the guard
//! (DEC-005, DEC-009).
//!
//! DEC-020 sets the CODE rule: presets block test runners and builds but never
//! static checks such as `cargo check`, `cargo clippy` or `cargo fmt`. The
//! patterns match command text, so they guard against accidental test and build
//! runs; they do not sandbox the shell.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use regex::{Regex, RegexBuilder};
use serde::Serialize;

use crate::error::PhaseError;
use crate::git::is_clean_ignored;

/// Edit tools of Claude Code that the guard blocks in LIVE_TEST.
pub const CLAUDE_CODE_EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// Edit tools of Antigravity that the guard blocks in LIVE_TEST.
pub const ANTIGRAVITY_EDIT_TOOLS: &[&str] = &["edit_file", "write_file"];

/// Paths that may still change during LIVE_TEST. An entry without a trailing
/// slash names one file; an entry with a trailing slash names a directory.
pub const LIVE_TEST_EDIT_ALLOWLIST: &[&str] = &["TODO.md", "TODO-archive.md", "DOSSIER/"];

/// Patterns that every preset blocks in CODE, whatever the stack.
const SHARED_BLOCKED_IN_CODE: &[&str] = &[
    r"\bdev\s+check(?:[\s;&|):]|$)",
    r"\bdev\s+build(?:[\s;&|):]|$)",
];

/// Whether a set of changed repository-relative paths can affect a preset's
/// built-in land check (DEC-070).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandCheckDependency {
    /// None of the changed paths can affect the built-in check.
    Independent(SkipReason),
    /// At least one changed path can affect the built-in check.
    Affected(Vec<String>),
    /// No changed path belongs to the check's own files, but Rust files of the
    /// packages name these ones.
    Referenced(Vec<ReferencedPath>),
    /// The manifests or layout could not be proven safe, so the check must run.
    Unsure(String),
}

/// A changed path outside every Cargo package that a Rust file names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferencedPath {
    /// The changed path, relative to the repository root.
    pub path: String,
    /// The Rust file that names it, relative to the repository root.
    pub named_by: String,
}

/// Why a set of changed paths does not affect the built-in land check (DEC-070).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// No files changed.
    NoFiles,
    /// Every changed file matched `clean_ignore`.
    CleanIgnoreOnly(Vec<String>),
    /// Every non-ignored changed file lies outside every Cargo package and
    /// workspace file set.
    OutsideRustPackages(Vec<String>),
}

/// A stack whose default command patterns ship with phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackPreset {
    /// Python projects: pytest and packaging.
    Python,
    /// Rust projects: cargo test, nextest and build.
    Rust,
    /// Flutter projects: flutter test and build.
    Flutter,
    /// Node projects: npm test, vitest, jest and npm run build.
    Node,
}

impl StackPreset {
    /// Every built-in preset, in phase.toml order.
    pub const ALL: [Self; 4] = [Self::Python, Self::Rust, Self::Flutter, Self::Node];

    /// The name used in phase.toml, such as `rust`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Rust => "rust",
            Self::Flutter => "flutter",
            Self::Node => "node",
        }
    }

    /// The preset with this phase.toml name, if there is one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    /// Regexes that block this stack's test runners and builds during CODE,
    /// followed by the patterns shared by every preset. Static checks are never
    /// listed (DEC-020).
    pub fn blocked_in_code(self) -> Vec<&'static str> {
        self.stack_blocked_in_code()
            .iter()
            .chain(SHARED_BLOCKED_IN_CODE)
            .copied()
            .collect()
    }

    /// Regexes that block release and app builds during TEST. Test runners stay
    /// allowed there.
    pub fn blocked_in_test(self) -> &'static [&'static str] {
        match self {
            Self::Python => &[
                r"\bpython\s+-m\s+build(?:[\s;&|):]|$)",
                r"\buv\s+build(?:[\s;&|):]|$)",
                r"\bpyinstaller(?:[\s;&|):]|$)",
            ],
            Self::Rust => &[r"\bcargo\s+build\b.*(?:--release|\s-r)(?:[\s;&|):]|$)"],
            Self::Flutter => &[
                r"\bflutter\s+build\s+(?:apk|appbundle|ios|ipa|web|macos|windows|linux)(?:[\s;&|):]|$)",
                r"\bflutter\s+build\b.*--release(?:[\s;&|):]|$)",
            ],
            Self::Node => &[r"\bnpm\s+run\s+build(?:[\s;&|):]|$)"],
        }
    }

    /// The default `clean_cmd` of this stack (DEC-024), or `None` when the stack
    /// has no clean command. Rust keeps the release build so the LIVE_TEST
    /// binary survives.
    pub fn default_clean_cmd(self) -> Option<&'static str> {
        match self {
            Self::Rust => Some("cargo clean --profile dev"),
            Self::Flutter => Some("flutter clean"),
            Self::Python | Self::Node => None,
        }
    }

    /// The default `land_check_cmd` of this stack (DEC-037), or `None` when the
    /// stack has no land check. `phase land` runs it in the worktree after rebasing.
    pub fn default_land_check_cmd(self) -> Option<&'static str> {
        match self {
            Self::Rust => Some("cargo check --all-targets"),
            Self::Flutter => Some("flutter analyze"),
            Self::Python | Self::Node => None,
        }
    }

    /// Checks whether `changed` (repository-relative `/` paths) can affect this
    /// preset's built-in land check in `root`, ignoring `clean_ignore` (DEC-070).
    ///
    /// For Rust, a file does not matter only when it matches `clean_ignore` or
    /// lies outside every Cargo package and workspace file set and no Rust file
    /// of the packages names it there; whenever the
    /// manifests or layout cannot be proven safe, [`LandCheckDependency::Unsure`]
    /// is returned so the caller runs the check.
    pub fn land_check_dependency(
        self,
        root: &Path,
        changed: &[String],
        clean_ignore: &[String],
    ) -> LandCheckDependency {
        if changed.is_empty() {
            return LandCheckDependency::Independent(SkipReason::NoFiles);
        }
        let mut non_ignored = Vec::new();
        let mut ignored = Vec::new();
        for path in changed {
            if is_clean_ignored(path, clean_ignore) {
                ignored.push(path.clone());
            } else {
                non_ignored.push(path.clone());
            }
        }
        if non_ignored.is_empty() {
            return LandCheckDependency::Independent(SkipReason::CleanIgnoreOnly(ignored));
        }
        match self {
            Self::Rust => rust_land_check_dependency(root, &non_ignored),
            Self::Flutter | Self::Python | Self::Node => LandCheckDependency::Affected(non_ignored),
        }
    }

    /// Build-cache folders of this stack (DEC-024), relative to a checkout root.
    /// `phase status` sums their sizes across the repository and its linked
    /// worktrees.
    pub fn build_cache_dirs(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["target"],
            Self::Flutter => &["build", ".dart_tool"],
            Self::Python | Self::Node => &[],
        }
    }

    /// The CODE patterns compiled and ready to match a command.
    pub fn compile_blocked_in_code(self) -> Result<Vec<Regex>, PhaseError> {
        compile(self, &self.blocked_in_code())
    }

    /// The TEST patterns compiled and ready to match a command.
    pub fn compile_blocked_in_test(self) -> Result<Vec<Regex>, PhaseError> {
        compile(self, self.blocked_in_test())
    }

    /// Regexes matching this stack's test runners at a command start (DEC-076).
    /// `phase run probe` refuses commands that start any of these, while build
    /// commands stay allowed unless they contain `build_cmd`.
    pub fn test_runners(self) -> &'static [&'static str] {
        match self {
            Self::Python => &[
                r"\b(?:uv\s+run\s+)?pytest(?:[\s;&|):]|$)",
                r"\b(?:py\.test|unittest|tox|nox)(?:[\s;&|):]|$)",
            ],
            Self::Rust => {
                &[r"\bcargo\s+(?:\+\S+\s+)?(?:-\S+\s+)*(?:test|t|nextest)(?:[\s;&|):]|$)"]
            }
            Self::Flutter => &[
                r"\bflutter\s+test(?:[\s;&|):]|$)",
                r"\bdart\s+test(?:[\s;&|):]|$)",
            ],
            Self::Node => &[
                r"\b(?:npm|pnpm|yarn|bun)\s+(?:run\s+)?(?:test|t)(?:[\s;&|):]|$)",
                r"\b(?:pnpm|yarn|bun)\s+(?:vitest|jest|mocha|playwright)(?:[\s;&|):]|$)",
                r"\b(?:vitest|jest|mocha|ava|tap|playwright)(?:[\s;&|):]|$)",
                r"\bnode\s+(?:-\S+\s+)*--test(?:[\s;&|):]|$)",
            ],
        }
    }

    /// The test-runner patterns compiled and ready to match a command start
    /// (DEC-076).
    pub fn compile_test_runners(self) -> Result<Vec<Regex>, PhaseError> {
        compile(self, self.test_runners())
    }

    /// The stack-specific CODE patterns, without the shared ones.
    fn stack_blocked_in_code(self) -> &'static [&'static str] {
        match self {
            Self::Python => &[r"\b(?:uv\s+run\s+)?pytest(?:[\s;&|):]|$)"],
            Self::Rust => &[
                r"\bcargo\s+test(?:[\s;&|):]|$)",
                r"\bcargo\s+nextest(?:[\s;&|):]|$)",
                r"\bcargo\s+build(?:[\s;&|):]|$)",
            ],
            Self::Flutter => &[
                r"\bflutter\s+test(?:[\s;&|):]|$)",
                r"\bflutter\s+build(?:[\s;&|):]|$)",
            ],
            Self::Node => &[
                r"\bnpm\s+(?:run\s+)?test(?:[\s;&|):]|$)",
                r"\b(?:vitest|jest)(?:[\s;&|):]|$)",
                r"\bnpm\s+run\s+build(?:[\s;&|):]|$)",
            ],
        }
    }
}

/// Compiles one `blocked_in_code` or `blocked_in_test` pattern. On Windows the
/// pattern ignores case, because cmd and PowerShell run `CARGO TEST` like
/// `cargo test` (DEC-052); elsewhere it is case-sensitive.
pub(crate) fn block_regex(pattern: &str) -> Result<Regex, regex::Error> {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(cfg!(windows))
        .build()
}

/// Compiles every pattern of `preset`. A failure means a built-in pattern is
/// wrong, so it is reported as a configuration error naming the pattern.
fn compile(preset: StackPreset, patterns: &[&str]) -> Result<Vec<Regex>, PhaseError> {
    patterns
        .iter()
        .map(|pattern| {
            block_regex(pattern).map_err(|err| {
                PhaseError::config_error(format!(
                    "built-in {} preset pattern `{pattern}` does not compile: {err}",
                    preset.name()
                ))
            })
        })
        .collect()
}

/// Workspace-level files that affect `cargo check --all-targets` alongside
/// `Cargo.toml` and `Cargo.lock`. Cargo walks ancestor directories for these.
const CARGO_ANCESTOR_FILES: [&str; 4] = [
    ".cargo/config",
    ".cargo/config.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
];

/// Folders skipped while walking for Cargo manifests.
const WALK_SKIP_DIRS: [&str; 3] = [".git", "target", "node_modules"];

/// Compiled member/exclude rules of one Cargo `[workspace]`.
struct WorkspaceSpec {
    /// Workspace root directory relative to the repository root (`""` for root).
    dir: String,
    members: Vec<Regex>,
    excludes: Vec<Regex>,
}

impl WorkspaceSpec {
    /// True when `rel` (relative to `self.dir`) or any of its ancestor
    /// directories matches an `[workspace] exclude` pattern.
    fn is_excluded(&self, rel: &str) -> bool {
        if self.excludes.is_empty() {
            return false;
        }
        let mut current = rel;
        loop {
            if self.excludes.iter().any(|re| re.is_match(current)) {
                return true;
            }
            match current.rfind('/') {
                Some(idx) => current = &current[..idx],
                None => return false,
            }
        }
    }
}

/// The packages, workspace files and member globs that the built-in Rust check
/// (`cargo check --all-targets`) depends on (DEC-070).
#[derive(Default)]
struct CargoFileSet {
    /// Package root directories relative to the repository root (`""` covers
    /// the whole repository).
    package_dirs: BTreeSet<String>,
    /// Exact repository-relative files outside `package_dirs` that affect
    /// `cargo check` (workspace manifests, lockfiles, `.cargo/config.toml`,
    /// `rust-toolchain.toml`, external build scripts).
    exact_files: BTreeSet<String>,
    /// Build scripts, each with the directory of the package it belongs to.
    build_scripts: BTreeSet<(String, String)>,
    /// Directories of the packages whose library is a procedural macro.
    macro_packages: BTreeSet<String>,
    /// Directories of targets outside their package, each with the directory of
    /// that package, which is `CARGO_MANIFEST_DIR` for their code.
    external_target_dirs: BTreeSet<(String, String)>,
    /// Workspace member and exclude patterns, used to catch deleted or newly
    /// added member crates whose `Cargo.toml` may no longer be on disk.
    workspaces: Vec<WorkspaceSpec>,
}

impl CargoFileSet {
    /// True when `path` (repository-relative) lies inside any Cargo package or
    /// workspace file set.
    fn affects(&self, root: &Path, path: &str) -> bool {
        let path = normalize_rel(path);
        if path.is_empty() {
            return true;
        }
        if self
            .package_dirs
            .iter()
            .any(|dir| path_under_dir(&path, dir))
        {
            return true;
        }
        if self.exact_files.iter().any(|file| paths_equal(&path, file)) {
            return true;
        }
        for ws in &self.workspaces {
            if let Some(rel) = strip_dir(&path, &ws.dir) {
                let mut current = parent_dir(rel);
                loop {
                    if !current.is_empty()
                        && !ws.is_excluded(current)
                        && ws.members.iter().any(|re| re.is_match(current))
                    {
                        let abs = join_path(root, &join_rel(&ws.dir, current));
                        // Cargo expands member globs against `<glob>/Cargo.toml`: an
                        // existing folder without a Cargo.toml is not a package, while
                        // a folder that disappeared (deleted crate) must still run the check.
                        if !abs.is_dir() || abs.join("Cargo.toml").is_file() {
                            return true;
                        }
                    }
                    if current.is_empty() {
                        break;
                    }
                    current = parent_dir(current);
                }
            }
        }
        is_cargo_special_file(&path) && !self.is_excluded_by_all_containing_workspaces(&path)
    }

    fn is_excluded_by_all_containing_workspaces(&self, path: &str) -> bool {
        let mut found_workspace = false;
        for ws in &self.workspaces {
            if let Some(rel) = strip_dir(path, &ws.dir) {
                found_workspace = true;
                if !ws.is_excluded(rel) {
                    return false;
                }
            }
        }
        found_workspace
    }
}

/// Evaluates whether `non_ignored` paths (already filtered by `clean_ignore`)
/// can affect `cargo check --all-targets` in `root` (DEC-070).
fn rust_land_check_dependency(root: &Path, non_ignored: &[String]) -> LandCheckDependency {
    let file_set = match build_cargo_file_set(root) {
        Ok(set) => set,
        Err(detail) => return LandCheckDependency::Unsure(detail),
    };
    let affected: Vec<String> = non_ignored
        .iter()
        .filter(|path| file_set.affects(root, path))
        .cloned()
        .collect();
    if !affected.is_empty() {
        return LandCheckDependency::Affected(affected);
    }
    match referenced_from_packages(root, &file_set, non_ignored) {
        Err(detail) => LandCheckDependency::Unsure(detail),
        Ok(referenced) if referenced.is_empty() => {
            LandCheckDependency::Independent(SkipReason::OutsideRustPackages(non_ignored.to_vec()))
        }
        Ok(referenced) => LandCheckDependency::Referenced(referenced),
    }
}

/// How Rust code reaches files outside its own package, for example
/// `include_str!("../../README.md")`, `#[path = "../../shared/mod.rs"]` or a
/// build script that climbs with `.parent()`. Only package files with one of
/// these are searched for references.
///
/// Paths put together with `.parent()` and `.join()` count only in code that
/// runs while cargo compiles: build scripts and macro crates. In any other Rust
/// file they are read when a program or a test runs, not by `cargo check`.
const ESCAPE_MARKERS: [&str; 4] = ["../", "..\\", ".parent()", ".ancestors()"];

/// What one Rust file that can leave its package names outside of it.
#[derive(Default)]
struct EscapingSource {
    /// The Rust file, relative to the repository root.
    file: String,
    /// The repository paths its string literals resolve to, and the folders of
    /// the modules that a named Rust file outside the packages can declare.
    targets: Vec<String>,
    /// Every path part of every string literal; filled only for code that runs
    /// while cargo compiles. A literal is left out when it names a path inside
    /// its own package (GitHub #84): it has a `/` between two names or starts
    /// with `./`, it holds no `..`, it resolves to an existing file or folder
    /// against the folder of the file or against a manifest folder (the
    /// repository root does not count there), and it resolves to nothing that
    /// exists against the repository root. So `PathBuf::from("./scripts/x.js")`
    /// in `vendor/tauri/build.rs` does not select the `scripts` folder at the
    /// root.
    parts: BTreeSet<String>,
    /// The folder of a build script, whose Rust files can be its modules.
    module_dir: Option<String>,
    /// True when it names a Rust file in the repository root, so the Rust files
    /// next to that one can be its modules.
    names_root_module: bool,
}

impl EscapingSource {
    /// True when the file names `path` or a folder above it. A build script can
    /// put a path together from parts, so there the file name or the first
    /// folder of `path` is enough. A folder in the middle, such as `src`, never
    /// counts on its own.
    fn names(&self, path: &str) -> bool {
        if self
            .targets
            .iter()
            .any(|target| path_under_dir(path, target))
        {
            return true;
        }
        if path.ends_with(".rs")
            && ((self.names_root_module && !path.contains('/'))
                || self
                    .module_dir
                    .as_ref()
                    .is_some_and(|dir| path_under_dir(path, dir)))
        {
            return true;
        }
        let first = path.split('/').next().unwrap_or(path);
        let name = path.rsplit('/').next().unwrap_or(path);
        self.parts
            .iter()
            .any(|part| paths_equal(part, first) || paths_equal(part, name))
    }
}

/// The `outside` paths that some Rust file of the packages names, each with the
/// first such file.
fn referenced_from_packages(
    root: &Path,
    file_set: &CargoFileSet,
    outside: &[String],
) -> Result<Vec<ReferencedPath>, String> {
    let mut search = SourceSearch {
        root,
        package_dirs: &file_set.package_dirs,
        sources: Vec::new(),
        pending: Vec::new(),
        seen_files: BTreeSet::new(),
    };
    for (script, package) in &file_set.build_scripts {
        let context = SourceContext {
            manifest_dirs: vec![package.clone()],
            runs_in_build: true,
        };
        let folder = parent_dir(script);
        let mut files = Vec::new();
        if path_under_dir(package, folder) {
            // The script lies next to the manifest or above it.
            if join_path(root, script).is_file() {
                files.push(script.clone());
            }
        } else {
            // The script has a folder of its own, which holds its modules too.
            if join_path(root, folder).is_dir() {
                collect_rust_files(root, folder, &|_| true, &mut files)?;
            }
            search.sources.push(EscapingSource {
                file: script.clone(),
                module_dir: Some(folder.to_owned()),
                ..EscapingSource::default()
            });
        }
        search.read_package_files(&files, &context)?;
    }
    for dir in &file_set.package_dirs {
        // A deleted package is caught by its manifest or workspace pattern.
        if join_path(root, dir).is_dir() {
            let mut manifest_dirs = vec![dir.clone()];
            manifest_dirs.extend(
                file_set
                    .external_target_dirs
                    .iter()
                    .filter(|(target_dir, _)| target_dir == dir)
                    .map(|(_, package)| package.clone()),
            );
            let context = SourceContext {
                runs_in_build: manifest_dirs
                    .iter()
                    .any(|package| file_set.macro_packages.contains(package)),
                manifest_dirs,
            };
            let mut files = Vec::new();
            collect_rust_files(root, dir, &|_| true, &mut files)?;
            search.read_package_files(&files, &context)?;
        }
    }
    search.follow_outside_files()?;
    Ok(outside
        .iter()
        .filter_map(|path| {
            let normalized = normalize_rel(path);
            let source = search
                .sources
                .iter()
                .find(|source| source.names(&normalized))?;
            Some(ReferencedPath {
                path: path.clone(),
                named_by: source.file.clone(),
            })
        })
        .collect())
}

/// How the code of a Rust file is compiled. A file outside the packages is
/// compiled as part of the file that names it, so it takes over its context.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SourceContext {
    /// The folders that `CARGO_MANIFEST_DIR` can stand for.
    manifest_dirs: Vec<String>,
    /// True for build scripts and macro crates: they run while cargo compiles
    /// and can read files whose path they put together from parts.
    runs_in_build: bool,
}

/// Reads the Rust files of the packages and those outside that they name.
struct SourceSearch<'a> {
    root: &'a Path,
    package_dirs: &'a BTreeSet<String>,
    sources: Vec<EscapingSource>,
    /// Named Rust files outside the packages that are still to be read.
    pending: Vec<(String, SourceContext)>,
    /// Outside files already read. A file is read once per context, so files
    /// that name each other end the search.
    seen_files: BTreeSet<(String, SourceContext)>,
}

impl SourceSearch<'_> {
    /// Reads `files` of one package or build script. Code that runs in the build
    /// can climb in one file and name the parts in another, so there one file
    /// that can leave the package is enough for all of them.
    fn read_package_files(
        &mut self,
        files: &[String],
        context: &SourceContext,
    ) -> Result<(), String> {
        let mut texts = Vec::with_capacity(files.len());
        let mut any_escapes = false;
        for file in files {
            let text = read_lossy(self.root, file)?;
            let escapes = ESCAPE_MARKERS.iter().any(|marker| text.contains(marker));
            any_escapes |= escapes;
            if escapes || context.runs_in_build {
                texts.push((file, text));
            }
        }
        if any_escapes {
            for (file, text) in texts {
                self.add_source(file, &text, context, false);
            }
        }
        Ok(())
    }

    /// Reads the pending outside files and the modules they can declare, until
    /// no new file is found.
    fn follow_outside_files(&mut self) -> Result<(), String> {
        let mut seen_targets = BTreeSet::new();
        while let Some((target, context)) = self.pending.pop() {
            if !seen_targets.insert((target.clone(), context.clone())) {
                continue;
            }
            let folder = parent_dir(&target);
            let mut files = Vec::new();
            if folder.is_empty() {
                let modules = target.trim_end_matches(".rs");
                let enter = |dir: &str| path_under_dir(dir, modules);
                collect_rust_files(self.root, "", &enter, &mut files)?;
            } else if join_path(self.root, folder).is_dir() {
                // The packages below the folder are read on their own.
                let enter = |dir: &str| !self.package_dirs.contains(dir);
                collect_rust_files(self.root, folder, &enter, &mut files)?;
            }
            for file in files {
                if self.seen_files.insert((file.clone(), context.clone())) {
                    let text = read_lossy(self.root, &file)?;
                    self.add_source(&file, &text, &context, true);
                }
            }
        }
        Ok(())
    }

    /// Adds what the Rust file `file` names. A literal is resolved against the
    /// folder of the file, as `include_str!` does, and against the manifest
    /// folders, because `concat!(env!("CARGO_MANIFEST_DIR"), "/../x")` starts
    /// there. A file outside the packages needs no `..` to name another one.
    fn add_source(&mut self, file: &str, text: &str, context: &SourceContext, is_outside: bool) {
        let mut source = EscapingSource {
            file: file.to_owned(),
            ..EscapingSource::default()
        };
        for literal in string_literals(text) {
            let literal = literal.replace('\\', "/");
            if context.runs_in_build && !self.names_own_package_path(file, &literal, context) {
                source.parts.extend(
                    literal
                        .split('/')
                        .filter(|part| !part.is_empty())
                        .map(str::to_owned),
                );
            }
            let climbs = literal.contains("..");
            if !climbs && !is_outside {
                continue;
            }
            let relative = literal.trim_start_matches('/');
            let manifest_dirs = context.manifest_dirs.iter().filter(|_| climbs);
            for base in std::iter::once(parent_dir(file)).chain(manifest_dirs.map(String::as_str)) {
                // The repository root would name every file.
                if let Some(target) = resolve_rel(base, relative).filter(|path| !path.is_empty()) {
                    self.add_target(&mut source, target, context);
                }
            }
        }
        if !source.targets.is_empty() || !source.parts.is_empty() {
            self.sources.push(source);
        }
    }

    /// True when `literal` names a path inside the package of `file` that the
    /// repository root does not have (GitHub #84). Its parts then name nothing
    /// outside the package, so a changed file of the root that shares a folder
    /// name with it is no reference. The folder of the file and the manifest
    /// folders are tried; the repository root is never one of them, because
    /// there it would be the same place as the root check.
    fn names_own_package_path(&self, file: &str, literal: &str, context: &SourceContext) -> bool {
        let is_name = |part: &str| !part.is_empty() && part != ".";
        let parts: Vec<&str> = literal.split('/').collect();
        let named = literal.starts_with("./")
            || parts
                .windows(2)
                .any(|pair| is_name(pair[0]) && is_name(pair[1]));
        if !named || literal.contains("..") {
            return false;
        }
        let relative = literal.trim_start_matches('/');
        let in_package = std::iter::once(parent_dir(file))
            .chain(context.manifest_dirs.iter().map(String::as_str))
            .filter(|base| !base.is_empty())
            .filter_map(|base| resolve_rel(base, relative))
            .filter(|target| !target.is_empty())
            .any(|target| join_path(self.root, &target).exists());
        let at_root = resolve_rel("", relative)
            .filter(|target| !target.is_empty())
            .is_some_and(|target| !join_path(self.root, &target).exists());
        in_package && at_root
    }

    /// Adds `target` to `source`. A Rust file outside the packages stands for
    /// its whole folder, because the modules it declares live there, and is read
    /// later. In the repository root only the Rust files next to it and the
    /// folder with its name count.
    fn add_target(&mut self, source: &mut EscapingSource, target: String, context: &SourceContext) {
        if let Some(modules) = target.strip_suffix(".rs")
            && !self
                .package_dirs
                .iter()
                .any(|dir| path_under_dir(&target, dir))
        {
            let folder = parent_dir(&target);
            if folder.is_empty() {
                source.names_root_module = true;
                source.targets.push(modules.to_owned());
            } else {
                source.targets.push(folder.to_owned());
            }
            self.pending.push((target.clone(), context.clone()));
        }
        source.targets.push(target);
    }
}

/// Collects the Rust files in `root/rel` and in every folder below it that
/// `enter` accepts.
fn collect_rust_files(
    root: &Path,
    rel: &str,
    enter: &dyn Fn(&str) -> bool,
    out: &mut Vec<String>,
) -> Result<(), String> {
    let unreadable = |err| format!("cannot read directory {}: {err}", display_rel(rel));
    for entry in fs::read_dir(join_path(root, rel)).map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let child = join_rel(rel, name);
        let is_rust = name.ends_with(".rs");
        if !is_rust && !enter(&child) {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())
            .map_err(|err| format!("cannot read {child}: {err}"))?;
        if is_link_or_junction(&meta) {
            return Err(format!("{child} is a link"));
        }
        if meta.is_dir() {
            if !WALK_SKIP_DIRS.contains(&name) && enter(&child) {
                collect_rust_files(root, &child, enter, out)?;
            }
        } else if is_rust {
            out.push(child);
        }
    }
    Ok(())
}

fn read_lossy(root: &Path, rel: &str) -> Result<String, String> {
    let bytes =
        fs::read(join_path(root, rel)).map_err(|err| format!("cannot read {rel}: {err}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The contents of all normal and raw string literals of Rust source `text`, as
/// written (escapes are kept). Comments and character literals are skipped, so
/// a quote inside them does not start a string.
fn string_literals(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let is_word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_' || !byte.is_ascii();
    let mut literals = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let rest = &bytes[pos..];
        if rest.starts_with(b"//") {
            pos += rest
                .iter()
                .position(|byte| *byte == b'\n')
                .unwrap_or(rest.len());
        } else if rest.starts_with(b"/*") {
            pos += block_comment_len(rest);
        } else if rest[0] == b'"' {
            let mut len = 1;
            while len < rest.len() && rest[len] != b'"' {
                len += if rest[len] == b'\\' { 2 } else { 1 };
            }
            let end = (pos + len).min(bytes.len());
            literals.extend(text.get(pos + 1..end));
            pos = end + 1;
        } else if rest[0] == b'\'' {
            pos += char_literal_len(&text[pos..]);
        } else if is_word(&rest[0]) {
            let word_len = rest
                .iter()
                .position(|byte| !is_word(byte))
                .unwrap_or(rest.len());
            let word = &rest[..word_len];
            pos += word_len;
            if matches!(word, b"r" | b"br" | b"cr") {
                let hashes = bytes[pos..]
                    .iter()
                    .take_while(|byte| **byte == b'#')
                    .count();
                let start = pos + hashes + 1;
                if bytes.get(pos + hashes) == Some(&b'"')
                    && let Some(body) = text.get(start..)
                {
                    let close = format!("\"{}", "#".repeat(hashes));
                    let len = body.find(&close).unwrap_or(body.len());
                    literals.extend(body.get(..len));
                    pos = start + len + close.len();
                }
            }
        } else {
            pos += 1;
        }
    }
    literals
}

/// Length of the block comment at the start of `bytes`; block comments nest.
fn block_comment_len(bytes: &[u8]) -> usize {
    let mut depth = 0_usize;
    let mut len = 0;
    while len < bytes.len() {
        if bytes[len..].starts_with(b"/*") {
            depth += 1;
            len += 2;
        } else if bytes[len..].starts_with(b"*/") {
            depth -= 1;
            len += 2;
            if depth == 0 {
                break;
            }
        } else {
            len += 1;
        }
    }
    len
}

/// Length of the character literal at the start of `text`, or 1 when its quote
/// starts a lifetime or a label.
fn char_literal_len(text: &str) -> usize {
    let mut chars = text.char_indices().skip(1);
    match chars.next() {
        Some((_, '\\')) => {
            // The escaped character itself may be a quote.
            chars.next();
            chars
                .find(|(_, ch)| *ch == '\'')
                .map_or(text.len(), |(idx, _)| idx + 1)
        }
        Some(_) => match chars.next() {
            Some((idx, '\'')) => idx + 1,
            _ => 1,
        },
        None => 1,
    }
}

/// Builds the [`CargoFileSet`] for `root` by inspecting the Cargo manifests.
/// Returns `Err(reason)` whenever a manifest cannot be read, parsed or proven
/// complete, so the caller falls back to running the check.
fn build_cargo_file_set(root: &Path) -> Result<CargoFileSet, String> {
    let mut set = CargoFileSet::default();
    let mut visited = BTreeSet::new();
    let mut pending = Vec::new();

    if root.join("Cargo.toml").is_file() {
        pending.push(String::new());
    } else {
        find_top_level_manifests(root, "", &mut pending)?;
        if pending.is_empty() {
            return Err("no Cargo.toml found in repository".to_owned());
        }
    }

    while let Some(dir) = pending.pop() {
        inspect_cargo_manifest(root, &dir, &mut set, &mut visited, &mut pending)?;
        if set.package_dirs.contains("") {
            return Ok(set);
        }
    }

    if set.package_dirs.is_empty() {
        return Err("no Cargo packages found in workspace".to_owned());
    }
    Ok(set)
}

/// Walks `root/rel` to find top-level directories containing `Cargo.toml` when
/// there is no `Cargo.toml` at the repository root. Stops descending into a
/// directory that holds a `Cargo.toml` (manifest inspection follows its members).
fn find_top_level_manifests(root: &Path, rel: &str, out: &mut Vec<String>) -> Result<(), String> {
    let dir = join_path(root, rel);
    let entries = fs::read_dir(&dir)
        .map_err(|err| format!("cannot read directory {}: {err}", display_rel(rel)))?;
    let mut subdirs = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|err| format!("cannot read entry in {}: {err}", display_rel(rel)))?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if WALK_SKIP_DIRS.contains(&name_str) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link_or_junction(&meta) || !meta.is_dir() {
            continue;
        }
        let child_rel = join_rel(rel, name_str);
        if path.join("Cargo.toml").is_file() {
            out.push(child_rel);
        } else {
            subdirs.push(child_rel);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        find_top_level_manifests(root, &sub, out)?;
    }
    Ok(())
}

/// Inspects `<dir>/Cargo.toml` and queues any workspace members and path
/// dependencies it references.
fn inspect_cargo_manifest(
    root: &Path,
    dir: &str,
    set: &mut CargoFileSet,
    visited: &mut BTreeSet<String>,
    pending: &mut Vec<String>,
) -> Result<(), String> {
    let key = if cfg!(windows) {
        dir.to_ascii_lowercase()
    } else {
        dir.to_owned()
    };
    if !visited.insert(key) {
        return Ok(());
    }
    let manifest_rel = join_rel(dir, "Cargo.toml");
    let manifest_abs = join_path(root, &manifest_rel);
    let text = fs::read_to_string(&manifest_abs)
        .map_err(|err| format!("cannot read {manifest_rel}: {err}"))?;
    let table = toml::from_str::<toml::Table>(&text)
        .map_err(|err| format!("cannot parse {manifest_rel}: {err}"))?;

    if table.contains_key("replace") {
        return Err(format!("{manifest_rel} uses [replace]"));
    }

    let pkg_table = table.get("package").and_then(toml::Value::as_table);
    let ws_table = table.get("workspace").and_then(toml::Value::as_table);
    if pkg_table.is_none() && ws_table.is_none() {
        return Err(format!(
            "{manifest_rel} has neither [package] nor [workspace]"
        ));
    }

    add_workspace_files(set, dir);
    collect_patch_paths(&table, dir, &manifest_rel, pending)?;

    if let Some(pkg) = pkg_table {
        set.package_dirs.insert(dir.to_owned());
        if table.get("lib").is_some_and(is_macro_library) {
            set.macro_packages.insert(dir.to_owned());
        }
        set.build_scripts
            .insert((join_rel(dir, "build.rs"), dir.to_owned()));
        if dir.is_empty() {
            // The repository root is a Cargo package: every non-ignored file
            // sits inside it.
            return Ok(());
        }
        if let Some(build_val) = pkg.get("build")
            && let Some(build_str) = build_val.as_str()
        {
            let resolved = resolve_rel(dir, build_str).ok_or_else(|| {
                format!("{manifest_rel} sets package.build outside repository: {build_str}")
            })?;
            set.exact_files.insert(resolved.clone());
            set.build_scripts.insert((resolved, dir.to_owned()));
        }
        if let Some(ws_val) = pkg.get("workspace") {
            let ws_str = ws_val
                .as_str()
                .ok_or_else(|| format!("{manifest_rel} has non-string package.workspace"))?;
            let resolved = resolve_rel(dir, ws_str).ok_or_else(|| {
                format!("{manifest_rel} sets package.workspace outside repository: {ws_str}")
            })?;
            pending.push(resolved);
        }
        collect_external_targets(&table, dir, &manifest_rel, set)?;
        collect_package_dep_paths(&table, dir, &manifest_rel, pending)?;
    }

    if let Some(ws) = ws_table {
        if let Some(deps) = ws.get("dependencies") {
            collect_dep_table_paths(deps, dir, &manifest_rel, "workspace.dependencies", pending)?;
        }
        let excludes = read_glob_list(ws.get("exclude"), &manifest_rel, "workspace.exclude")?;
        let raw_members = match ws.get("members") {
            Some(value) => read_string_list(value, &manifest_rel, "workspace.members")?,
            None if pkg_table.is_some() => Vec::new(),
            None => {
                return Err(format!(
                    "{manifest_rel} has [workspace] without a members list"
                ));
            }
        };
        if pkg_table.is_none() && raw_members.is_empty() {
            return Err(format!(
                "{manifest_rel} has an empty [workspace] members list"
            ));
        }

        let mut compiled_members = Vec::with_capacity(raw_members.len());
        let mut has_glob_member = false;
        for entry in &raw_members {
            let re = compile_cargo_glob(entry).ok_or_else(|| {
                format!("{manifest_rel} has unsupported workspace.members pattern `{entry}`")
            })?;
            if is_glob_pattern(entry) {
                has_glob_member = true;
            } else {
                let resolved = resolve_rel(dir, entry).ok_or_else(|| {
                    format!("{manifest_rel} has workspace member outside repository: `{entry}`")
                })?;
                pending.push(resolved);
            }
            compiled_members.push(re);
        }

        let spec = WorkspaceSpec {
            dir: dir.to_owned(),
            members: compiled_members,
            excludes,
        };
        if has_glob_member {
            expand_workspace_globs(root, &spec, "", pending)?;
        }
        set.workspaces.push(spec);
    }

    Ok(())
}

/// True when the `[lib]` table `lib` describes a procedural macro crate.
fn is_macro_library(lib: &toml::Value) -> bool {
    ["proc-macro", "proc_macro"]
        .iter()
        .any(|key| lib.get(key).and_then(toml::Value::as_bool) == Some(true))
        || ["crate-type", "crate_type"].iter().any(|key| {
            lib.get(key)
                .and_then(toml::Value::as_array)
                .is_some_and(|types| types.iter().any(|kind| kind.as_str() == Some("proc-macro")))
        })
}

/// Adds `Cargo.toml`, `Cargo.lock` and ancestor `.cargo/config(.toml)` and
/// `rust-toolchain(.toml)` files for `dir`.
fn add_workspace_files(set: &mut CargoFileSet, dir: &str) {
    set.exact_files.insert(join_rel(dir, "Cargo.toml"));
    set.exact_files.insert(join_rel(dir, "Cargo.lock"));
    let mut anc = dir;
    loop {
        for name in CARGO_ANCESTOR_FILES {
            set.exact_files.insert(join_rel(anc, name));
        }
        if anc.is_empty() {
            break;
        }
        anc = parent_dir(anc);
    }
}

/// Collects `[patch.<registry>.<dep>] path = "..."` entries.
fn collect_patch_paths(
    table: &toml::Table,
    dir: &str,
    manifest_rel: &str,
    pending: &mut Vec<String>,
) -> Result<(), String> {
    let Some(patch_val) = table.get("patch") else {
        return Ok(());
    };
    let patch_table = patch_val
        .as_table()
        .ok_or_else(|| format!("{manifest_rel} has non-table [patch]"))?;
    for (registry, entries) in patch_table {
        collect_dep_table_paths(
            entries,
            dir,
            manifest_rel,
            &format!("patch.{registry}"),
            pending,
        )?;
    }
    Ok(())
}

/// Collects path dependencies from `[dependencies]`, `[dev-dependencies]`,
/// `[build-dependencies]` and `[target.<cfg>.*dependencies]`.
fn collect_package_dep_paths(
    table: &toml::Table,
    dir: &str,
    manifest_rel: &str,
    pending: &mut Vec<String>,
) -> Result<(), String> {
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(deps) = table.get(section) {
            collect_dep_table_paths(deps, dir, manifest_rel, section, pending)?;
        }
    }
    if let Some(target_val) = table.get("target")
        && let Some(target_table) = target_val.as_table()
    {
        for (cfg_name, cfg_val) in target_table {
            let Some(cfg_table) = cfg_val.as_table() else {
                continue;
            };
            for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(deps) = cfg_table.get(section) {
                    collect_dep_table_paths(
                        deps,
                        dir,
                        manifest_rel,
                        &format!("target.{cfg_name}.{section}"),
                        pending,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn collect_dep_table_paths(
    value: &toml::Value,
    dir: &str,
    manifest_rel: &str,
    section: &str,
    pending: &mut Vec<String>,
) -> Result<(), String> {
    let table = value
        .as_table()
        .ok_or_else(|| format!("{manifest_rel} has non-table [{section}]"))?;
    for (name, spec) in table {
        let Some(spec_table) = spec.as_table() else {
            continue;
        };
        let Some(path_val) = spec_table.get("path") else {
            continue;
        };
        let path_str = path_val
            .as_str()
            .ok_or_else(|| format!("{manifest_rel} [{section}].{name} has non-string path"))?;
        let resolved = resolve_rel(dir, path_str).ok_or_else(|| {
            format!("{manifest_rel} [{section}].{name} points outside repository: `{path_str}`")
        })?;
        pending.push(resolved);
    }
    Ok(())
}

/// Checks `[lib]`, `[[bin]]`, `[[test]]`, `[[bench]]`, `[[example]]` for `path`
/// attributes pointing outside `dir`.
fn collect_external_targets(
    table: &toml::Table,
    dir: &str,
    manifest_rel: &str,
    set: &mut CargoFileSet,
) -> Result<(), String> {
    if let Some(lib_val) = table.get("lib")
        && let Some(lib_table) = lib_val.as_table()
    {
        register_target_path(lib_table, dir, manifest_rel, set)?;
    }
    for key in ["bin", "test", "bench", "example"] {
        if let Some(arr) = table.get(key).and_then(toml::Value::as_array) {
            for item in arr {
                if let Some(item_table) = item.as_table() {
                    register_target_path(item_table, dir, manifest_rel, set)?;
                }
            }
        }
    }
    Ok(())
}

fn register_target_path(
    target_table: &toml::Table,
    dir: &str,
    manifest_rel: &str,
    set: &mut CargoFileSet,
) -> Result<(), String> {
    let Some(path_val) = target_table.get("path") else {
        return Ok(());
    };
    let path_str = path_val
        .as_str()
        .ok_or_else(|| format!("{manifest_rel} has non-string target path"))?;
    let resolved = resolve_rel(dir, path_str).ok_or_else(|| {
        format!("{manifest_rel} has target path outside repository: `{path_str}`")
    })?;
    if !path_under_dir(&resolved, dir) {
        let parent = parent_dir(&resolved);
        if parent.is_empty() {
            return Err(format!(
                "{manifest_rel} has target path `{resolved}` at repository root"
            ));
        }
        set.package_dirs.insert(parent.to_owned());
        set.external_target_dirs
            .insert((parent.to_owned(), dir.to_owned()));
    }
    Ok(())
}

/// Walks `root/<spec.dir>/<rel>` to find every subdirectory holding a
/// `Cargo.toml` that matches `spec.members` and is not excluded by `spec.excludes`.
fn expand_workspace_globs(
    root: &Path,
    spec: &WorkspaceSpec,
    rel: &str,
    pending: &mut Vec<String>,
) -> Result<(), String> {
    let ws_abs = join_path(root, &spec.dir);
    let current_abs = join_path(&ws_abs, rel);
    let entries = fs::read_dir(&current_abs).map_err(|err| {
        format!(
            "cannot read directory {}: {err}",
            display_rel(&join_rel(&spec.dir, rel))
        )
    })?;
    let mut subdirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            format!(
                "cannot read entry in {}: {err}",
                display_rel(&join_rel(&spec.dir, rel))
            )
        })?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if WALK_SKIP_DIRS.contains(&name_str) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link_or_junction(&meta) || !meta.is_dir() {
            continue;
        }
        let child_rel = join_rel(rel, name_str);
        if spec.is_excluded(&child_rel) {
            continue;
        }
        if path.join("Cargo.toml").is_file()
            && spec.members.iter().any(|re| re.is_match(&child_rel))
        {
            pending.push(join_rel(&spec.dir, &child_rel));
        }
        subdirs.push(child_rel);
    }
    subdirs.sort();
    for sub in subdirs {
        expand_workspace_globs(root, spec, &sub, pending)?;
    }
    Ok(())
}

fn read_string_list(
    value: &toml::Value,
    manifest_rel: &str,
    key: &str,
) -> Result<Vec<String>, String> {
    let arr = value
        .as_array()
        .ok_or_else(|| format!("{manifest_rel} has non-array {key}"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let text = item
            .as_str()
            .ok_or_else(|| format!("{manifest_rel} has non-string entry in {key}"))?;
        out.push(text.to_owned());
    }
    Ok(out)
}

fn read_glob_list(
    value: Option<&toml::Value>,
    manifest_rel: &str,
    key: &str,
) -> Result<Vec<Regex>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let entries = read_string_list(value, manifest_rel, key)?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let re = compile_cargo_glob(&entry)
            .ok_or_else(|| format!("{manifest_rel} has unsupported {key} pattern `{entry}`"))?;
        out.push(re);
    }
    Ok(out)
}

fn is_glob_pattern(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

/// Compiles a Cargo `[workspace]` glob pattern (`*`, `**`, `?`, `[...]`) into a
/// full-match regex on normalized `/`-separated paths. Returns `None` for
/// patterns that use `..`, absolute paths, or malformed character classes.
fn compile_cargo_glob(pattern: &str) -> Option<Regex> {
    let replaced = pattern.replace('\\', "/");
    if replaced.starts_with('/') || has_windows_drive(&replaced) {
        return None;
    }
    let mut trimmed = replaced.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed = trimmed.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return RegexBuilder::new("^$")
            .case_insensitive(cfg!(windows))
            .build()
            .ok();
    }
    if trimmed.split('/').any(|seg| seg == "..") {
        return None;
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let mut regex = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    i += 2;
                    if i < chars.len() && chars[i] == '/' {
                        i += 1;
                        regex.push_str("(?:.*/)?");
                    } else {
                        regex.push_str(".*");
                    }
                } else {
                    i += 1;
                    regex.push_str("[^/]*");
                }
            }
            '?' => {
                i += 1;
                regex.push_str("[^/]");
            }
            '[' => {
                i += 1;
                if i >= chars.len() {
                    return None;
                }
                let mut class = String::from("[");
                if chars[i] == '!' {
                    class.push('^');
                    i += 1;
                }
                let start = i;
                while i < chars.len() && chars[i] != ']' {
                    if chars[i] == '/' || chars[i] == '\\' {
                        return None;
                    }
                    class.push(chars[i]);
                    i += 1;
                }
                if i >= chars.len() || i == start {
                    return None;
                }
                i += 1; // skip ']'
                class.push(']');
                regex.push_str(&class);
            }
            c => {
                i += 1;
                regex.push_str(&regex::escape(&c.to_string()));
            }
        }
    }
    regex.push('$');
    RegexBuilder::new(&regex)
        .case_insensitive(cfg!(windows))
        .build()
        .ok()
}

/// True when `path` is a Cargo manifest, lockfile, toolchain file, or `.cargo`
/// config file anywhere in the repository.
fn is_cargo_special_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(lower.as_str());
    matches!(
        name,
        "cargo.toml" | "cargo.lock" | "rust-toolchain" | "rust-toolchain.toml"
    ) || lower == ".cargo/config"
        || lower == ".cargo/config.toml"
        || lower.ends_with("/.cargo/config")
        || lower.ends_with("/.cargo/config.toml")
}

fn normalize_rel(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    replaced
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Resolves a relative path `rel` from repository-relative directory `base_dir`.
/// Returns `None` for absolute paths or paths that escape the repository root.
fn resolve_rel(base_dir: &str, rel: &str) -> Option<String> {
    let replaced = rel.replace('\\', "/");
    if replaced.starts_with('/') || has_windows_drive(&replaced) {
        return None;
    }
    let mut parts: Vec<&str> = base_dir
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

fn has_windows_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn join_rel(base: &str, child: &str) -> String {
    if base.is_empty() {
        child.to_owned()
    } else if child.is_empty() {
        base.to_owned()
    } else {
        format!("{base}/{child}")
    }
}

fn join_path(root: &Path, rel: &str) -> std::path::PathBuf {
    if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel)
    }
}

fn display_rel(rel: &str) -> &str {
    if rel.is_empty() { "." } else { rel }
}

fn parent_dir(path: &str) -> &str {
    match path.rfind('/') {
        Some(idx) => &path[..idx],
        None => "",
    }
}

fn paths_equal(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn path_under_dir(path: &str, dir: &str) -> bool {
    if dir.is_empty() || paths_equal(path, dir) {
        return true;
    }
    if cfg!(windows) {
        let p = path.to_ascii_lowercase();
        let d = dir.to_ascii_lowercase();
        p.strip_prefix(&d).is_some_and(|rest| rest.starts_with('/'))
    } else {
        path.strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Strips directory prefix `dir` from `path`, returning the relative remainder
/// (or `None` when `path` does not lie below `dir`).
fn strip_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        return Some(path);
    }
    let head = path.get(..dir.len())?;
    let tail = path.get(dir.len()..)?;
    if paths_equal(head, dir) {
        tail.strip_prefix('/')
    } else {
        None
    }
}

fn is_link_or_junction(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}
