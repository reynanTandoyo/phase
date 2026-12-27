//! Dart and Flutter import graph for `phase test-changed` (T-184).
//!
//! Discovers packages at every `pubspec.yaml`, parses `import`, `export`,
//! `part`, `part of` directives (including conditional imports and `deferred
//! as`) and `matchesGoldenFile(...)` literals without running Dart, and builds
//! the file dependency set of each `*_test.dart` unit.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

use crate::error::PhaseError;
use crate::select::engine::unit_test_file;
use crate::select::{
    Deps, FileUniverse, Project, RunSpec, Stack, StackGraph, TestUnit, id_path, in_dir,
    normalize_dir,
};

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Cached `pubspec.yaml` and Dart file parses for one work tree root, keyed by
/// `(path, blob)`, so on-demand `import_path` queries reuse files read during
/// `discover`.
#[derive(Debug, Default)]
struct ParseCache {
    root: Option<PathBuf>,
    files: BTreeMap<(String, String), ParsedDartFile>,
    pubspecs: BTreeMap<(String, String), Pubspec>,
}

impl ParseCache {
    fn reset_for(&mut self, root: &Path) {
        if self.root.as_deref() != Some(root) {
            self.root = Some(root.to_path_buf());
            self.files.clear();
            self.pubspecs.clear();
        }
    }

    fn parsed_file(&mut self, path: &str, universe: &FileUniverse, root: &Path) -> ParsedDartFile {
        self.reset_for(root);
        let Some(blob) = universe.blob(path) else {
            return ParsedDartFile::default();
        };
        let key = (path.to_string(), blob.to_string());
        if let Some(cached) = self.files.get(&key) {
            return cached.clone();
        }
        let parsed = fs::read_to_string(root.join(path))
            .map(|src| parse_dart_file(&src))
            .unwrap_or_default();
        self.files.insert(key, parsed.clone());
        parsed
    }

    fn packages(&mut self, universe: &FileUniverse, root: &Path) -> Vec<Pubspec> {
        self.reset_for(root);
        let mut packages = Vec::new();
        for (path, blob) in universe.iter() {
            let is_pubspec = path == "pubspec.yaml" || path.ends_with("/pubspec.yaml");
            if !is_pubspec {
                continue;
            }
            let key = (path.to_string(), blob.to_string());
            if let Some(cached) = self.pubspecs.get(&key) {
                packages.push(cached.clone());
                continue;
            }
            let dir = parent_dir(path);
            let Ok(content) = fs::read_to_string(root.join(path)) else {
                continue;
            };
            let pkg = parse_pubspec(&content, &dir);
            self.pubspecs.insert(key, pkg.clone());
            packages.push(pkg);
        }
        packages
    }
}

/// Discovers Dart and Flutter packages and their test units.
#[derive(Debug, Default)]
pub struct DartGraph {
    /// When true, `integration_test/**/*_test.dart` files are included as test units.
    pub integration_tests: bool,
    /// Optional toolchain overrides for testing (`(dart_version, flutter_version)`).
    toolchain_override: Option<(String, String)>,
    /// Cached parses shared between `discover` and on-demand `import_path` calls.
    cache: Mutex<ParseCache>,
}

impl Clone for DartGraph {
    fn clone(&self) -> Self {
        Self {
            integration_tests: self.integration_tests,
            toolchain_override: self.toolchain_override.clone(),
            cache: Mutex::new(ParseCache::default()),
        }
    }
}

impl DartGraph {
    /// Creates a `DartGraph` with the given `dart_integration_tests` setting.
    pub fn new(integration_tests: bool) -> Self {
        Self {
            integration_tests,
            toolchain_override: None,
            cache: Mutex::new(ParseCache::default()),
        }
    }

    /// Creates a `DartGraph` with fixed toolchain strings instead of spawning
    /// `dart --version` / `flutter --version`.
    pub fn with_toolchains(
        integration_tests: bool,
        dart_toolchain: impl Into<String>,
        flutter_toolchain: impl Into<String>,
    ) -> Self {
        Self {
            integration_tests,
            toolchain_override: Some((dart_toolchain.into(), flutter_toolchain.into())),
            cache: Mutex::new(ParseCache::default()),
        }
    }
}

/// Metadata parsed from a single `pubspec.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pubspec {
    /// Package directory, repo-relative with `/` and no trailing slash (empty for root).
    pub dir: String,
    /// Package `name` from `pubspec.yaml`.
    pub name: String,
    /// Path dependencies: dependency package name -> repo-relative target directory.
    pub path_deps: BTreeMap<String, String>,
    /// True when `dependencies` or `dev_dependencies` includes `flutter` or `flutter_test`.
    pub is_flutter: bool,
}

impl StackGraph for DartGraph {
    fn discover(&self, universe: &FileUniverse, root: &Path) -> Result<Vec<Project>, PhaseError> {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let packages = cache.packages(universe, root);
        if packages.is_empty() {
            return Ok(Vec::new());
        }

        let by_dir: BTreeMap<String, &Pubspec> =
            packages.iter().map(|p| (p.dir.clone(), p)).collect();

        let mut dart_tc: Option<String> = None;
        let mut flutter_tc: Option<String> = None;
        let mut projects = Vec::with_capacity(packages.len());

        for pkg in &packages {
            let test_files = find_test_files(universe, &pkg.dir, self.integration_tests);
            let global_files = collect_global_files(universe, root, pkg, &by_dir);
            let pkg_map = build_package_map(pkg, &by_dir);

            let mut units = Vec::with_capacity(test_files.len());
            for test_path in test_files {
                let deps = collect_unit_deps(&test_path, pkg, &pkg_map, universe, root, &mut cache);
                let target = strip_pkg_prefix(&test_path, &pkg.dir).to_string();
                units.push(TestUnit {
                    id: format!("dart:{}", id_path(&test_path)),
                    stack: Stack::Dart,
                    project_dir: pkg.dir.clone(),
                    run: RunSpec {
                        kind: "file".to_string(),
                        package: pkg.name.clone(),
                        target,
                        args: Vec::new(),
                    },
                    deps: Deps::Files(deps),
                });
            }

            let toolchain = if pkg.is_flutter {
                if let Some((_, ref fl)) = self.toolchain_override {
                    fl.clone()
                } else {
                    flutter_tc
                        .get_or_insert_with(|| detect_toolchain(root, true))
                        .clone()
                }
            } else if let Some((ref dt, _)) = self.toolchain_override {
                dt.clone()
            } else {
                dart_tc
                    .get_or_insert_with(|| detect_toolchain(root, false))
                    .clone()
            };

            projects.push(Project {
                dir: pkg.dir.clone(),
                stack: Stack::Dart,
                units,
                global_files,
                toolchain,
                left_out_targets: Vec::new(),
                workspace_features: Default::default(),
                workspace_features_unknown: None,
            });
        }

        Ok(projects)
    }

    fn import_path(
        &self,
        universe: &FileUniverse,
        root: &Path,
        unit: &TestUnit,
        target: &str,
    ) -> Option<Vec<String>> {
        if unit.stack != Stack::Dart {
            return None;
        }
        if let Deps::Files(files) = &unit.deps
            && !files.contains(target)
        {
            return None;
        }
        let test_path = unit_test_file(unit)?;
        if target == test_path {
            return None;
        }
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let packages = cache.packages(universe, root);
        let by_dir: BTreeMap<String, &Pubspec> =
            packages.iter().map(|p| (p.dir.clone(), p)).collect();
        let pkg_dir = normalize_dir(&unit.project_dir);
        let pkg = by_dir.get(&pkg_dir)?;
        let pkg_map = build_package_map(pkg, &by_dir);

        let mut roots = Vec::new();
        roots.push(test_path.clone());
        roots.extend(flutter_test_config_chain(&test_path, &pkg.dir));
        shortest_path_from_roots(&roots, target, false, &pkg_map, universe, root, &mut cache)
    }
}

/// True when `path` is a `flutter_test_config.dart` file at any depth.
pub fn is_flutter_test_config(path: &str) -> bool {
    path == "flutter_test_config.dart" || path.ends_with("/flutter_test_config.dart")
}

/// If at least one unit in `units` (all from one Dart package at `project_dir`)
/// reaches `target` only through `flutter_test_config.dart` and not through its
/// own imports, returns the shortest import path from that config file to
/// `target` (`[config, direct_import, ..., target]`).
pub fn flutter_config_only_path(
    universe: &FileUniverse,
    root: &Path,
    project_dir: &str,
    units: &[TestUnit],
    target: &str,
) -> Option<Vec<String>> {
    if is_flutter_test_config(target) || units.is_empty() {
        return None;
    }
    let mut cache = ParseCache::default();
    let packages = cache.packages(universe, root);
    let by_dir: BTreeMap<String, &Pubspec> = packages.iter().map(|p| (p.dir.clone(), p)).collect();
    let pkg_dir = normalize_dir(project_dir);
    let pkg = by_dir.get(&pkg_dir)?;
    let pkg_map = build_package_map(pkg, &by_dir);

    for unit in units {
        if unit.stack != Stack::Dart {
            continue;
        }
        if let Deps::Files(files) = &unit.deps
            && !files.contains(target)
        {
            continue;
        }
        let Some(test_path) = unit_test_file(unit) else {
            continue;
        };
        if test_path == target {
            continue;
        }
        // Reachable without `flutter_test_config.dart`: not a config-only link.
        if shortest_path_from_roots(
            std::slice::from_ref(&test_path),
            target,
            true,
            &pkg_map,
            universe,
            root,
            &mut cache,
        )
        .is_some()
        {
            continue;
        }
        let configs = flutter_test_config_chain(&test_path, &pkg.dir);
        if let Some(path) = shortest_path_from_roots(
            &configs, target, false, &pkg_map, universe, root, &mut cache,
        ) && path.len() >= 2
        {
            return Some(path);
        }
    }

    None
}

/// Discovers every `pubspec.yaml` in `universe` and parses its metadata.
pub fn discover_packages(universe: &FileUniverse, root: &Path) -> Result<Vec<Pubspec>, PhaseError> {
    let mut packages = Vec::new();
    for (path, _) in universe.iter() {
        let is_pubspec = path == "pubspec.yaml" || path.ends_with("/pubspec.yaml");
        if !is_pubspec {
            continue;
        }
        let dir = parent_dir(path);
        let full = root.join(path);
        let Ok(content) = fs::read_to_string(&full) else {
            continue;
        };
        packages.push(parse_pubspec(&content, &dir));
    }
    Ok(packages)
}

/// Parses `name`, path dependencies, and Flutter usage from `pubspec.yaml` text.
pub fn parse_pubspec(content: &str, pkg_dir: &str) -> Pubspec {
    let dir = normalize_dir(pkg_dir);
    let mut name = String::new();
    let mut path_deps = BTreeMap::new();
    let mut is_flutter = false;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        None,
        Deps,
        DevDeps,
        Overrides,
    }

    let mut section = Section::None;
    let mut current_dep: Option<(String, usize)> = None;

    for raw_line in content.lines() {
        let line = strip_yaml_comment(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        if indent == 0 {
            current_dep = None;
            if let Some((key, val)) = split_yaml_kv(trimmed) {
                match key {
                    "name" => {
                        name = unquote_yaml(val).to_string();
                        section = Section::None;
                    }
                    "dependencies" => section = Section::Deps,
                    "dev_dependencies" => section = Section::DevDeps,
                    "dependency_overrides" => section = Section::Overrides,
                    _ => section = Section::None,
                }
            } else {
                section = Section::None;
            }
            continue;
        }

        if section == Section::None {
            continue;
        }

        // Inside dependencies / dev_dependencies / dependency_overrides
        if let Some((ref dep_name, dep_indent)) = current_dep
            && indent > dep_indent
        {
            if let Some((key, val)) = split_yaml_kv(trimmed)
                && key == "path"
            {
                let rel = unquote_yaml(val);
                if !rel.is_empty()
                    && let Some(resolved) = resolve_rel_path(&dir, rel)
                {
                    path_deps.insert(dep_name.clone(), resolved);
                }
            }
            continue;
        }

        // New dependency entry
        current_dep = None;
        if let Some((key, val)) = split_yaml_kv(trimmed) {
            let dep_name = unquote_yaml(key).to_string();
            if matches!(section, Section::Deps | Section::DevDeps)
                && (dep_name == "flutter" || dep_name == "flutter_test")
            {
                is_flutter = true;
            }
            // Handle inline map: `foo: { path: ../foo }`
            if let Some(inline_path) = extract_inline_path(val)
                && let Some(resolved) = resolve_rel_path(&dir, &inline_path)
            {
                path_deps.insert(dep_name.clone(), resolved);
            }
            current_dep = Some((dep_name, indent));
        }
    }

    Pubspec {
        dir,
        name,
        path_deps,
        is_flutter,
    }
}

/// Finds test files belonging to `pkg_dir`.
fn find_test_files(
    universe: &FileUniverse,
    pkg_dir: &str,
    include_integration: bool,
) -> Vec<String> {
    let mut tests = Vec::new();
    for (path, _) in universe.under(pkg_dir) {
        let rel = strip_pkg_prefix(path, pkg_dir);
        if !rel.ends_with("_test.dart") {
            continue;
        }
        let in_test = rel.starts_with("test/");
        let in_integration = include_integration && rel.starts_with("integration_test/");
        if in_test || in_integration {
            tests.push(path.to_string());
        }
    }
    tests
}

/// Builds a map from package name -> package directory for `pkg` and all its
/// transitive path dependencies.
fn build_package_map(
    pkg: &Pubspec,
    by_dir: &BTreeMap<String, &Pubspec>,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut queue = VecDeque::new();
    let mut visited = BTreeSet::new();

    if !pkg.name.is_empty() {
        map.insert(pkg.name.clone(), pkg.dir.clone());
    }
    visited.insert(pkg.dir.clone());
    queue.push_back(pkg);

    while let Some(curr) = queue.pop_front() {
        for (dep_name, dep_dir) in &curr.path_deps {
            map.entry(dep_name.clone())
                .or_insert_with(|| dep_dir.clone());
            if visited.insert(dep_dir.clone())
                && let Some(dep_pkg) = by_dir.get(dep_dir)
            {
                if !dep_pkg.name.is_empty() {
                    map.entry(dep_pkg.name.clone())
                        .or_insert_with(|| dep_pkg.dir.clone());
                }
                queue.push_back(dep_pkg);
            }
        }
    }

    map
}

/// Collects `global_files` for a package:
/// - `pubspec.yaml` and `pubspec.lock` of the package and its transitive path deps
/// - `analysis_options.yaml`
/// - `l10n.yaml` and generated l10n `.arb` files folder when present
fn collect_global_files(
    universe: &FileUniverse,
    root: &Path,
    pkg: &Pubspec,
    by_dir: &BTreeMap<String, &Pubspec>,
) -> BTreeSet<String> {
    let mut globals = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();

    visited.insert(pkg.dir.clone());
    queue.push_back(pkg);

    while let Some(curr) = queue.pop_front() {
        for name in ["pubspec.yaml", "pubspec.lock"] {
            let p = join_rel(&curr.dir, name);
            if universe.contains(&p) {
                globals.insert(p);
            }
        }
        for dep_dir in curr.path_deps.values() {
            if visited.insert(dep_dir.clone()) {
                for name in ["pubspec.yaml", "pubspec.lock"] {
                    let p = join_rel(dep_dir, name);
                    if universe.contains(&p) {
                        globals.insert(p);
                    }
                }
                if let Some(dep_pkg) = by_dir.get(dep_dir) {
                    queue.push_back(dep_pkg);
                }
            }
        }
    }

    let analysis = join_rel(&pkg.dir, "analysis_options.yaml");
    if universe.contains(&analysis) {
        globals.insert(analysis);
    }

    let l10n_path = join_rel(&pkg.dir, "l10n.yaml");
    let mut arb_dir = "lib/l10n".to_string();
    if universe.contains(&l10n_path) {
        globals.insert(l10n_path.clone());
        if let Ok(text) = fs::read_to_string(root.join(&l10n_path))
            && let Some(configured) = parse_l10n_arb_dir(&text)
        {
            arb_dir = configured;
        }
    }

    let arb_prefix = normalize_dir(&join_rel(&pkg.dir, &arb_dir));
    for (path, _) in universe.under(&arb_prefix) {
        if path.ends_with(".arb") {
            globals.insert(path.to_string());
        }
    }

    globals
}

/// Parses `arb-dir` from `l10n.yaml`.
fn parse_l10n_arb_dir(content: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = strip_yaml_comment(raw_line).trim();
        if let Some((key, val)) = split_yaml_kv(line)
            && key == "arb-dir"
        {
            let v = unquote_yaml(val);
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Outgoing file edges of `file_path`: `(resolved_path, traverse_further)`.
/// Directives (`import`, `export`, `part`, `part of`) are traversed further;
/// `matchesGoldenFile` literals are leaf files.
fn file_edges(
    file_path: &str,
    pkg_map: &BTreeMap<String, String>,
    universe: &FileUniverse,
    root: &Path,
    cache: &mut ParseCache,
) -> Vec<(String, bool)> {
    let parsed = cache.parsed_file(file_path, universe, root);
    let file_dir = parent_dir(file_path);
    let mut edges = Vec::with_capacity(parsed.uris.len() + parsed.goldens.len());

    for uri in &parsed.uris {
        if let Some(resolved) = resolve_dart_uri(uri, &file_dir, pkg_map)
            && universe.contains(&resolved)
        {
            edges.push((resolved, true));
        }
    }

    for golden in &parsed.goldens {
        if let Some(resolved) = resolve_rel_path(&file_dir, golden)
            && universe.contains(&resolved)
        {
            edges.push((resolved, false));
        }
    }

    edges
}

/// Collects all file dependencies for a single test file.
fn collect_unit_deps(
    test_path: &str,
    pkg: &Pubspec,
    pkg_map: &BTreeMap<String, String>,
    universe: &FileUniverse,
    root: &Path,
    cache: &mut ParseCache,
) -> BTreeSet<String> {
    let mut deps = BTreeSet::new();
    let mut queue = VecDeque::new();

    if universe.contains(test_path) {
        deps.insert(test_path.to_string());
        queue.push_back(test_path.to_string());
    }

    // Add every `flutter_test_config.dart` from the test's folder up to the package root.
    for cfg in flutter_test_config_chain(test_path, &pkg.dir) {
        if universe.contains(&cfg) && deps.insert(cfg.clone()) {
            queue.push_back(cfg);
        }
    }

    while let Some(file_path) = queue.pop_front() {
        for (resolved, traverse) in file_edges(&file_path, pkg_map, universe, root, cache) {
            if deps.insert(resolved.clone()) && traverse {
                queue.push_back(resolved);
            }
        }
    }

    deps
}

/// Shortest path from any root in `roots` to `target` using the walk of
/// [`collect_unit_deps`]. When `skip_config` is true, any
/// `flutter_test_config.dart` file is ignored.
fn shortest_path_from_roots(
    roots: &[String],
    target: &str,
    skip_config: bool,
    pkg_map: &BTreeMap<String, String>,
    universe: &FileUniverse,
    root: &Path,
    cache: &mut ParseCache,
) -> Option<Vec<String>> {
    let mut parents: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut queue = VecDeque::new();

    for start in roots {
        if skip_config && is_flutter_test_config(start) {
            continue;
        }
        if universe.contains(start) && !parents.contains_key(start) {
            parents.insert(start.clone(), None);
            if start == target {
                return Some(vec![start.clone()]);
            }
            queue.push_back(start.clone());
        }
    }

    while let Some(file_path) = queue.pop_front() {
        for (resolved, traverse) in file_edges(&file_path, pkg_map, universe, root, cache) {
            if skip_config && is_flutter_test_config(&resolved) {
                continue;
            }
            if parents.contains_key(&resolved) {
                continue;
            }
            parents.insert(resolved.clone(), Some(file_path.clone()));
            if resolved == target {
                return Some(reconstruct_path(&parents, target));
            }
            if traverse {
                queue.push_back(resolved);
            }
        }
    }

    None
}

fn reconstruct_path(parents: &BTreeMap<String, Option<String>>, target: &str) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = Some(target);
    while let Some(node) = current {
        path.push(node.to_string());
        current = parents.get(node).and_then(|parent| parent.as_deref());
    }
    path.reverse();
    path
}

/// Returns candidate `flutter_test_config.dart` paths from `test_path`'s
/// directory up to `pkg_dir` (inclusive).
fn flutter_test_config_chain(test_path: &str, pkg_dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut dir = parent_dir(test_path);
    loop {
        out.push(join_rel(&dir, "flutter_test_config.dart"));
        if dir == pkg_dir || dir.is_empty() {
            break;
        }
        let next = parent_dir(&dir);
        if next == dir {
            break;
        }
        // Stop if we somehow stepped outside pkg_dir
        if !pkg_dir.is_empty() && next != pkg_dir && !in_dir(&next, pkg_dir) {
            break;
        }
        dir = next;
    }
    out
}

/// Resolves a Dart URI (`import`/`export`/`part`/`part of`) to a repo-relative path.
fn resolve_dart_uri(
    uri: &str,
    from_dir: &str,
    pkg_map: &BTreeMap<String, String>,
) -> Option<String> {
    if uri.starts_with("dart:") {
        return None;
    }
    if let Some(rest) = uri.strip_prefix("package:") {
        let (pkg_name, rel_in_lib) = rest.split_once('/')?;
        let pkg_dir = pkg_map.get(pkg_name)?;
        let lib_dir = join_rel(pkg_dir, "lib");
        return resolve_rel_path(&lib_dir, rel_in_lib);
    }
    // Other schemes (e.g. http:, file:) are ignored
    if uri.contains(':') {
        return None;
    }
    resolve_rel_path(from_dir, uri)
}

/// Extracted dependencies from a single Dart source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedDartFile {
    /// URIs from `import`, `export`, `part`, `part of` (including conditional branches).
    pub uris: Vec<String>,
    /// Literal paths from `matchesGoldenFile('...')`.
    pub goldens: Vec<String>,
}

/// Tokenizes and extracts directive URIs and `matchesGoldenFile` literals from Dart source,
/// skipping comments and non-directive string literals.
pub fn parse_dart_file(src: &str) -> ParsedDartFile {
    let tokens = tokenize_dart(src);
    let mut result = ParsedDartFile::default();
    let mut i = 0;

    while i < tokens.len() {
        match &tokens[i] {
            Tok::Ident(word) if word == "import" || word == "export" => {
                // Directive: `import 'uri' [if (...) 'uri']* [deferred as x] [show/hide ...] ;`
                if let Some(Tok::Str(uri)) = tokens.get(i + 1) {
                    result.uris.push(uri.clone());
                    i += 2;
                    // Scan until `;` for conditional `if (...) 'uri'` branches.
                    while i < tokens.len() {
                        match &tokens[i] {
                            Tok::Semi => {
                                i += 1;
                                break;
                            }
                            Tok::Ident(kw) if kw == "if" => {
                                i += 1;
                                if matches!(tokens.get(i), Some(Tok::LParen)) {
                                    i = skip_parens(&tokens, i);
                                    if let Some(Tok::Str(cond_uri)) = tokens.get(i) {
                                        result.uris.push(cond_uri.clone());
                                        i += 1;
                                    }
                                }
                            }
                            _ => i += 1,
                        }
                    }
                    continue;
                }
            }
            Tok::Ident(word) if word == "part" => {
                if let Some(Tok::Str(uri)) = tokens.get(i + 1) {
                    result.uris.push(uri.clone());
                    i += 2;
                    continue;
                }
                if let Some(Tok::Ident(of_kw)) = tokens.get(i + 1)
                    && of_kw == "of"
                    && let Some(Tok::Str(uri)) = tokens.get(i + 2)
                {
                    result.uris.push(uri.clone());
                    i += 3;
                    continue;
                }
            }
            Tok::Ident(word) if word == "matchesGoldenFile" => {
                if matches!(tokens.get(i + 1), Some(Tok::LParen))
                    && let Some(Tok::Str(golden)) = tokens.get(i + 2)
                {
                    result.goldens.push(golden.clone());
                    i += 3;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }

    result
}

fn skip_parens(tokens: &[Tok], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i] {
            Tok::LParen => depth += 1,
            Tok::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Str(String),
    LParen,
    RParen,
    Semi,
    Other,
}

/// Minimal Dart lexer that skips `//` and nested `/* ... */` comments and
/// recognizes single/double/triple-quoted and raw string literals.
fn tokenize_dart(src: &str) -> Vec<Tok> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment `//`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Block comment `/* ... */` (supports nesting in Dart)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Raw string `r'...'`, `r"..."`, `r'''...'''`, `r"""..."""`
        if b == b'r' && i + 1 < len && (bytes[i + 1] == b'\'' || bytes[i + 1] == b'"') {
            let (s, next) = read_dart_string(src, i + 1, true);
            out.push(Tok::Str(s));
            i = next;
            continue;
        }

        // Normal string `'...'`, `"..."`, `'''...'''`, `"""..."""`
        if b == b'\'' || b == b'"' {
            let (s, next) = read_dart_string(src, i, false);
            out.push(Tok::Str(s));
            i = next;
            continue;
        }

        // Identifier
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            out.push(Tok::Ident(src[start..i].to_string()));
            continue;
        }

        match b {
            b'(' => out.push(Tok::LParen),
            b')' => out.push(Tok::RParen),
            b';' => out.push(Tok::Semi),
            _ => out.push(Tok::Other),
        }
        i += 1;
    }

    out
}

fn read_dart_string(src: &str, start: usize, raw: bool) -> (String, usize) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let quote = bytes[start];
    let triple = start + 2 < len && bytes[start + 1] == quote && bytes[start + 2] == quote;
    let mut i = if triple { start + 3 } else { start + 1 };
    let mut out = String::new();

    while i < len {
        if triple {
            if i + 2 < len && bytes[i] == quote && bytes[i + 1] == quote && bytes[i + 2] == quote {
                return (out, i + 3);
            }
        } else if bytes[i] == quote {
            return (out, i + 1);
        }

        if !raw && bytes[i] == b'\\' && i + 1 < len {
            let esc = bytes[i + 1];
            match esc {
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'\\' => out.push('\\'),
                b'\'' => out.push('\''),
                b'"' => out.push('"'),
                _ => {
                    out.push('\\');
                    out.push(esc as char);
                }
            }
            i += 2;
            continue;
        }

        // Advance by one UTF-8 character safely
        if let Some(ch) = src[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    (out, i)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// Runs `flutter --version` or `dart --version` and returns the first non-empty line.
fn detect_toolchain(root: &Path, is_flutter: bool) -> String {
    let bin = if is_flutter { "flutter" } else { "dart" };
    let mut cmd = Command::new(bin);
    cmd.arg("--version")
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.output() {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            stdout
                .lines()
                .chain(stderr.lines())
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map_or_else(|| format!("{bin} (unknown)"), str::to_string)
        }
        _ => format!("{bin} (not found)"),
    }
}

/// Strips `# ...` comments outside single/double quotes in a YAML line.
fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single
                && !in_double
                && (idx == 0 || bytes[idx - 1].is_ascii_whitespace()) =>
            {
                return &line[..idx];
            }
            _ => {}
        }
    }
    line
}

fn split_yaml_kv(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once(':')?;
    let k = k.trim();
    if k.is_empty() {
        return None;
    }
    Some((k, v.trim()))
}

fn unquote_yaml(s: &str) -> &str {
    let s = s.trim();
    if (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
        || (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn extract_inline_path(val: &str) -> Option<String> {
    let inner = val.trim().strip_prefix('{')?.strip_suffix('}')?;
    for part in inner.split(',') {
        if let Some((k, v)) = split_yaml_kv(part.trim())
            && k == "path"
        {
            let p = unquote_yaml(v);
            if !p.is_empty() {
                return Some(p.to_string());
            }
        }
    }
    None
}

fn parent_dir(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn join_rel(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn strip_pkg_prefix<'a>(path: &'a str, pkg_dir: &str) -> &'a str {
    if pkg_dir.is_empty() {
        path
    } else {
        path.strip_prefix(pkg_dir)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(path)
    }
}

/// Resolves a relative POSIX path against `base_dir`, normalizing `.` and `..`.
/// Returns `None` if `..` would escape above the repository root.
fn resolve_rel_path(base_dir: &str, rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in rel.split('/') {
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
