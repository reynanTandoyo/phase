//! Python import graph for `phase test-changed` (T-182).
//!
//! Discovers Python projects and their pytest test files, then computes each
//! test file's file dependencies from its imports, `conftest.py` chain,
//! `pytest_plugins` declarations and dotted string literals — statically,
//! without running Python.
//!
//! Other test files (DEC-081): pytest may also collect doctests
//! (`--doctest-modules`, `--doctest-glob`) or files added by plugins.
//! `phase test-changed` asks each project of [`StackGraph::list_requests`];
//! every file in the last answer that does not already have a unit gets one,
//! with the import graph of a normal Python file (or [`Deps::Global`] for
//! non-Python files such as `.txt` doctests). When a doctest option is
//! configured in `addopts` (or the configured runner), the digest that decides
//! whether to ask again also holds the content of all `.py` files, because
//! adding a doctest changes no file name; that of the documents that may hold
//! doctests always counts. A project that shows no use of pytest is not asked.
//!
//! Whatever cannot be resolved statically (a non-literal `import_module` or
//! `__import__`, a dynamic `pytest_plugins`, or a local package whose
//! submodule cannot be found) marks the test unit [`Deps::Global`] so a needed
//! test is never skipped (DEC-043).
//!
//! Folders that pytest lists (T-375, DEC-085, refined by GitHub #78 / DEC-098):
//! pytest and the import system list the folders from the project folder to a
//! test file at every start. [`PytestListings`] digests such a folder without
//! the names of other test files, so a new test file does not change it. The
//! pytest plugin notes which folders other code actually listed; the word rule
//! ([`PytestListings::could_look_into_folders`]) is the fallback when the
//! plugin could not report or the pytest process read compiled code of the
//! repository ([`is_repo_compiled_code`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::error::PhaseError;
use crate::select::engine::unit_test_file;
use crate::select::store::listed_files;
use crate::select::trace::{self, DigestContext, Observation};
use crate::select::{
    Deps, FileUniverse, ListRequest, Project, RunSpec, Stack, StackGraph, TestUnit, id_path,
    in_dir, is_ignored, normalize_dir,
};

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The documents in which pytest looks for doctests when no `--doctest-glob` is
/// configured.
const DEFAULT_DOCTEST_GLOB: &str = "test*.txt";

/// The variable with options that pytest puts before those of its command line.
const PYTEST_ADDOPTS: &str = "PYTEST_ADDOPTS";

/// Filenames that mark a Python project root.
const PROJECT_MARKERS: [&str; 7] = [
    "pyproject.toml",
    "setup.cfg",
    "setup.py",
    "pytest.ini",
    ".pytest.ini",
    "pytest.toml",
    ".pytest.toml",
];

/// Exact filenames that belong to a Python project's `global_files`.
const GLOBAL_FILENAMES: [&str; 11] = [
    "pyproject.toml",
    "setup.cfg",
    "setup.py",
    "pytest.ini",
    ".pytest.ini",
    "pytest.toml",
    ".pytest.toml",
    "tox.ini",
    "uv.lock",
    "poetry.lock",
    "Pipfile.lock",
];

/// Fallback toolchain line when no Python executable is available.
const UNKNOWN_TOOLCHAIN: &str = "python unknown";

/// Discovers Python projects and their pytest test units with import-graph
/// dependencies.
#[derive(Debug, Clone, Default)]
pub struct PythonGraph {
    /// Extra import roots from `[test_select] python_roots`.
    pub python_roots: Vec<String>,
    /// Configured pytest runner from `[test_select] python_runner`.
    pub python_runner: Option<String>,
    /// Fixed toolchain line override (used by tests to avoid spawning Python).
    pub toolchain_override: Option<String>,
}

impl PythonGraph {
    /// Creates a graph configured with extra import roots and an optional
    /// pytest runner command.
    pub fn new(python_roots: Vec<String>, python_runner: Option<String>) -> Self {
        Self {
            python_roots,
            python_runner,
            toolchain_override: None,
        }
    }

    /// Sets a fixed toolchain version line instead of running `<python> --version`.
    pub fn with_toolchain(mut self, toolchain: impl Into<String>) -> Self {
        self.toolchain_override = Some(toolchain.into());
        self
    }

    fn project_toolchain(&self, universe: &FileUniverse, root: &Path, dir: &str) -> String {
        match &self.toolchain_override {
            Some(line) => line.clone(),
            None => {
                let has_uv_lock = universe.contains(&join_rel(dir, "uv.lock"));
                detect_toolchain(
                    &project_fs_dir(root, dir),
                    self.python_runner.as_deref(),
                    has_uv_lock,
                )
            }
        }
    }
}

impl StackGraph for PythonGraph {
    fn discover(&self, universe: &FileUniverse, root: &Path) -> Result<Vec<Project>, PhaseError> {
        let project_dirs = discover_project_dirs(universe);
        let mut configs: BTreeMap<String, PytestConfig> = BTreeMap::new();
        let mut tests_by_dir: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for dir in &project_dirs {
            let cfg = load_pytest_config(universe, root, dir);
            let tests: BTreeSet<String> = discover_test_files(universe, dir, &cfg)
                .into_iter()
                .collect();
            configs.insert(dir.clone(), cfg);
            tests_by_dir.insert(dir.clone(), tests);
        }

        // Merge files listed by pytest in the pass store (DEC-081) that do not
        // already have a unit from `python_files`.
        let known: BTreeSet<String> = tests_by_dir.values().flatten().cloned().collect();
        let dir_set: BTreeSet<&str> = project_dirs.iter().map(String::as_str).collect();
        let lists = if project_dirs.is_empty() {
            BTreeMap::new()
        } else {
            listed_files(root, Stack::Python)
        };
        let mut listed_owner: BTreeMap<String, String> = BTreeMap::new();
        for (dir, files) in &lists {
            if !dir_set.contains(dir.as_str()) {
                continue;
            }
            for file in files {
                if known.contains(file) || !universe.contains(file) {
                    continue;
                }
                let is_nearer = listed_owner.get(file).is_none_or(|other| {
                    in_dir(file, dir) && (!in_dir(file, other) || dir.len() > other.len())
                });
                if is_nearer {
                    listed_owner.insert(file.clone(), dir.clone());
                }
            }
        }
        for (file, dir) in listed_owner {
            tests_by_dir.entry(dir).or_default().insert(file);
        }

        let mut projects = Vec::with_capacity(project_dirs.len());
        for dir in project_dirs {
            let pytest_cfg = configs.remove(&dir).unwrap_or_default();
            let roots = collect_import_roots(&dir, &pytest_cfg.pythonpath, &self.python_roots);
            let test_files = tests_by_dir.remove(&dir).unwrap_or_default();
            let global_files = collect_global_files(universe, &dir);
            let toolchain = self.project_toolchain(universe, root, &dir);

            let resolver = ModuleResolver::new(universe, &dir, roots);
            let mut parse_cache: HashMap<String, ParsedFile> = HashMap::new();
            let mut units = Vec::with_capacity(test_files.len());

            for test_path in test_files {
                let deps = resolve_unit_deps(
                    &test_path,
                    &dir,
                    universe,
                    root,
                    &resolver,
                    &mut parse_cache,
                )?;
                let id = format!("python:{}", id_path(&test_path));
                units.push(TestUnit {
                    id,
                    stack: Stack::Python,
                    project_dir: dir.clone(),
                    // `target` is the repository-relative test file path.
                    run: RunSpec {
                        kind: "file".to_string(),
                        package: String::new(),
                        target: test_path,
                        args: Vec::new(),
                    },
                    deps,
                });
            }
            units.sort_by(|a, b| a.id.cmp(&b.id));

            projects.push(Project {
                dir,
                stack: Stack::Python,
                units,
                global_files,
                toolchain,
                left_out_targets: Vec::new(),
                workspace_features: Default::default(),
                workspace_features_unknown: None,
            });
        }

        projects.sort_by(|a, b| a.dir.cmp(&b.dir));
        Ok(projects)
    }

    fn list_requests(
        &self,
        universe: &FileUniverse,
        root: &Path,
    ) -> Result<Vec<ListRequest>, PhaseError> {
        let project_dirs = discover_project_dirs(universe);
        let runner = self.python_runner.as_deref().unwrap_or_default().trim();
        let env_options = std::env::var(PYTEST_ADDOPTS).unwrap_or_default();
        Ok(project_dirs
            .into_iter()
            .filter(|dir| !runner.is_empty() || uses_pytest(universe, root, dir))
            .map(|dir| {
                let toolchain = format!(
                    "{}\nrunner {runner}\noptions {env_options}",
                    self.project_toolchain(universe, root, &dir)
                );
                let doctest = collect_doctest_options(universe, root, &dir, runner, &env_options);
                ListRequest {
                    inputs: list_inputs(universe, &dir, &doctest),
                    document_patterns: doctest.document_patterns(),
                    toolchain,
                    dir,
                }
            })
            .collect())
    }
}

/// True when the project in `dir` shows that it uses pytest: a test file, a
/// `conftest.py`, a document pytest reads by default, a pytest config, or a
/// manifest that names pytest. Any other Python project is not asked, so a tool
/// folder without tests gives no warning about a missing pytest.
fn uses_pytest(universe: &FileUniverse, root: &Path, dir: &str) -> bool {
    let cfg = load_pytest_config(universe, root, dir);
    if !discover_test_files(universe, dir, &cfg).is_empty()
        || ancestor_dirs(dir)
            .iter()
            .any(|above| !read_all_pytest_configs(universe, root, above).is_empty())
    {
        return true;
    }
    let documents = [DEFAULT_DOCTEST_GLOB.to_string()];
    universe.under(dir).any(|(path, _)| {
        let name = basename(path);
        name == "conftest.py"
            || is_ignored(name, &documents)
            || (is_global_filename(name)
                && read_file_lossy(root, path).is_some_and(|text| text.contains("pytest")))
    })
}

/// Finds all Python project directories in `universe`. Outermost wins for
/// nested project markers.
fn discover_project_dirs(universe: &FileUniverse) -> Vec<String> {
    let mut candidates: BTreeSet<String> = BTreeSet::new();
    for (path, _) in universe.iter() {
        let name = basename(path);
        if PROJECT_MARKERS.contains(&name) {
            candidates.insert(parent_dir(path).to_string());
        }
    }

    // Sort by depth (number of segments, with `""` at depth 0) then path so
    // parents always come before descendants.
    let mut ordered: Vec<String> = candidates.into_iter().collect();
    ordered.sort_by(|a, b| dir_depth(a).cmp(&dir_depth(b)).then_with(|| a.cmp(b)));

    let mut kept: Vec<String> = Vec::new();
    for dir in ordered {
        let nested = kept.iter().any(|ancestor| is_ancestor_dir(ancestor, &dir));
        if !nested {
            kept.push(dir);
        }
    }
    kept.sort();
    kept
}

/// Extracted pytest configuration relevant to test discovery and imports.
#[derive(Debug, Default)]
struct PytestConfig {
    testpaths: Vec<String>,
    pythonpath: Vec<String>,
    python_files: Vec<String>,
    addopts: Vec<String>,
}

/// Doctest options found in pytest configuration or the configured runner.
#[derive(Debug, Default)]
struct DoctestOptions {
    /// True when any `--doctest-*` option is configured.
    enabled: bool,
    /// Patterns passed to `--doctest-glob=<pat>` or `--doctest-glob <pat>`.
    globs: Vec<String>,
}

impl DoctestOptions {
    /// The file names of the documents that may hold doctests. Only the last
    /// part of a pattern counts, so this matches at least what pytest matches.
    fn document_patterns(&self) -> Vec<String> {
        if self.globs.is_empty() {
            return vec![DEFAULT_DOCTEST_GLOB.to_string()];
        }
        self.globs
            .iter()
            .filter_map(|glob| glob.rsplit(['/', '\\']).next())
            .map(str::to_string)
            .collect()
    }
}

/// Loads pytest configuration for `project_dir` following pytest's precedence:
/// `pytest.toml` > `.pytest.toml` > `pytest.ini` > `.pytest.ini` >
/// `pyproject.toml` (`[tool.pytest.ini_options]` or `[tool.pytest]`) >
/// `tox.ini` (`[pytest]`) > `setup.cfg` (`[tool:pytest]`).
fn load_pytest_config(universe: &FileUniverse, root: &Path, project_dir: &str) -> PytestConfig {
    read_all_pytest_configs(universe, root, project_dir)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// Reads every pytest config file present in `project_dir` (in pytest's
/// precedence order).
fn read_all_pytest_configs(
    universe: &FileUniverse,
    root: &Path,
    project_dir: &str,
) -> Vec<PytestConfig> {
    let mut configs = Vec::new();
    for name in ["pytest.toml", ".pytest.toml"] {
        let path = join_rel(project_dir, name);
        if universe.contains(&path)
            && let Some(text) = read_file_lossy(root, &path)
            && let Some(cfg) = parse_pytest_toml(&text)
        {
            configs.push(cfg);
        }
    }
    for name in ["pytest.ini", ".pytest.ini"] {
        let path = join_rel(project_dir, name);
        if universe.contains(&path)
            && let Some(text) = read_file_lossy(root, &path)
            && let Some(cfg) = parse_ini_pytest(&text, "pytest")
        {
            configs.push(cfg);
        }
    }
    let pyproject = join_rel(project_dir, "pyproject.toml");
    if universe.contains(&pyproject)
        && let Some(text) = read_file_lossy(root, &pyproject)
        && let Some(cfg) = parse_pyproject_pytest(&text)
    {
        configs.push(cfg);
    }
    let tox_ini = join_rel(project_dir, "tox.ini");
    if universe.contains(&tox_ini)
        && let Some(text) = read_file_lossy(root, &tox_ini)
        && let Some(cfg) = parse_ini_pytest(&text, "pytest")
    {
        configs.push(cfg);
    }
    let setup_cfg = join_rel(project_dir, "setup.cfg");
    if universe.contains(&setup_cfg)
        && let Some(text) = read_file_lossy(root, &setup_cfg)
        && let Some(cfg) = parse_ini_pytest(&text, "tool:pytest")
    {
        configs.push(cfg);
    }
    configs
}

/// Collects doctest options from `addopts` in every pytest config file phase
/// reads in `project_dir` (and its ancestor directories) as well as from the
/// configured `[test_select] python_runner` and `PYTEST_ADDOPTS`.
fn collect_doctest_options(
    universe: &FileUniverse,
    root: &Path,
    project_dir: &str,
    runner: &str,
    env_options: &str,
) -> DoctestOptions {
    let mut opts = DoctestOptions::default();
    for dir in ancestor_dirs(project_dir) {
        for cfg in read_all_pytest_configs(universe, root, &dir) {
            scan_doctest_tokens(&cfg.addopts, &mut opts);
        }
    }
    scan_doctest_tokens(&split_command(runner), &mut opts);
    scan_doctest_tokens(&split_addopts(env_options), &mut opts);
    opts
}

fn scan_doctest_tokens(tokens: &[String], opts: &mut DoctestOptions) {
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        if tok == "--doctest-glob" {
            opts.enabled = true;
            if let Some(pat) = tokens.get(i + 1)
                && !pat.is_empty()
                && !pat.starts_with('-')
            {
                if !opts.globs.contains(pat) {
                    opts.globs.push(pat.clone());
                }
                i += 2;
                continue;
            }
        } else if let Some(pat) = tok.strip_prefix("--doctest-glob=") {
            opts.enabled = true;
            if !pat.is_empty() && !opts.globs.iter().any(|g| g == pat) {
                opts.globs.push(pat.to_string());
            }
        } else if tok.starts_with("--doctest-") {
            opts.enabled = true;
        }
        i += 1;
    }
}

/// Builds the [`ListRequest::inputs`] map for `project_dir`:
/// - every file under `project_dir` by name (`""`),
/// - the content (blob id) of every config, lock, requirements and
///   `conftest.py` file in `project_dir` and its ancestor directories,
/// - when a doctest option is configured, the content of every `.py` file
///   under `project_dir`, because a new doctest changes no file name,
/// - the content of every document that may hold doctests.
fn list_inputs(
    universe: &FileUniverse,
    project_dir: &str,
    doctest: &DoctestOptions,
) -> BTreeMap<String, String> {
    let documents = doctest.document_patterns();
    let mut inputs = BTreeMap::new();

    for (path, blob) in universe.under(project_dir) {
        let name = basename(path);
        let content_counts = is_global_filename(name)
            || name == "conftest.py"
            || (doctest.enabled && path.ends_with(".py"))
            || is_ignored(name, &documents);
        let value = if content_counts {
            blob.to_string()
        } else {
            String::new()
        };
        inputs.insert(path.to_string(), value);
    }

    // Config, lock and conftest files in strict ancestor directories above
    // `project_dir` can still shape collection.
    for ancestor in ancestor_dirs(project_dir).into_iter().skip(1) {
        for (path, blob) in universe.iter() {
            if parent_dir(path) != ancestor {
                continue;
            }
            let name = basename(path);
            if is_global_filename(name) || name == "conftest.py" {
                inputs.insert(path.to_string(), blob.to_string());
            }
        }
    }

    inputs
}

/// Parses `[pytest]` from `pytest.toml` / `.pytest.toml`.
fn parse_pytest_toml(text: &str) -> Option<PytestConfig> {
    let doc: toml::Value = toml::from_str(text).ok()?;
    let table = doc.get("pytest")?.as_table()?;
    Some(pytest_config_from_toml(table))
}

/// Parses `[tool.pytest.ini_options]` or native TOML `[tool.pytest]` from
/// `pyproject.toml`.
fn parse_pyproject_pytest(text: &str) -> Option<PytestConfig> {
    let doc: toml::Value = toml::from_str(text).ok()?;
    let pytest = doc.get("tool")?.get("pytest")?;
    if let Some(table) = pytest.get("ini_options").and_then(toml::Value::as_table) {
        return Some(pytest_config_from_toml(table));
    }
    let table = pytest.as_table()?;
    if table.keys().any(|key| key != "ini_options") {
        Some(pytest_config_from_toml(table))
    } else {
        None
    }
}

fn pytest_config_from_toml(table: &toml::map::Map<String, toml::Value>) -> PytestConfig {
    PytestConfig {
        testpaths: toml_string_list(table.get("testpaths")),
        pythonpath: toml_string_list(table.get("pythonpath")),
        python_files: toml_string_list(table.get("python_files")),
        addopts: toml_addopts(table.get("addopts")),
    }
}

fn toml_addopts(value: Option<&toml::Value>) -> Vec<String> {
    match value {
        Some(toml::Value::Array(items)) => items
            .iter()
            .filter_map(toml::Value::as_str)
            .flat_map(split_addopts)
            .collect(),
        Some(toml::Value::String(s)) => split_addopts(s),
        _ => Vec::new(),
    }
}

/// Splits a pytest `addopts` string into arguments, honoring single and double
/// quotes.
fn split_addopts(text: &str) -> Vec<String> {
    split_quoted(text, true)
}

/// Splits a configured command as `cmd.exe` does, where `'` is no quote and may
/// be part of a path.
fn split_command(command: &str) -> Vec<String> {
    split_quoted(command, false)
}

/// Splits `text` at white space outside of quotes. A backslash only escapes a
/// double quote, so Windows paths keep theirs.
fn split_quoted(text: &str, single_quotes: bool) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' && chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    current.push(ch);
                }
            }
            Some(_) => {}
            None => match ch {
                '"' => quote = Some(ch),
                '\'' if single_quotes => quote = Some(ch),
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            },
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn toml_string_list(value: Option<&toml::Value>) -> Vec<String> {
    match value {
        Some(toml::Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str())
            .flat_map(|s| s.split_whitespace())
            .map(str::to_string)
            .collect(),
        Some(toml::Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

/// Parses a `[<section>]` block from an INI-style file (`pytest.ini`,
/// `tox.ini`, `setup.cfg`), including indented multi-line values.
fn parse_ini_pytest(text: &str, target_section: &str) -> Option<PytestConfig> {
    let mut in_section = false;
    let mut found_section = false;
    let mut current_key: Option<String> = None;
    let mut entries: HashMap<String, String> = HashMap::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[')
            && let Some(section) = rest.strip_suffix(']')
        {
            in_section = section.trim().eq_ignore_ascii_case(target_section);
            if in_section {
                found_section = true;
            }
            current_key = None;
            continue;
        }
        if !in_section {
            continue;
        }
        if raw_line.starts_with([' ', '\t']) {
            if let Some(key) = &current_key {
                let entry = entries.entry(key.clone()).or_default();
                if !entry.is_empty() {
                    entry.push('\n');
                }
                entry.push_str(trimmed);
            }
            continue;
        }
        if let Some((key, val)) = split_ini_kv(raw_line) {
            let key = key.trim().to_ascii_lowercase();
            let val = val.trim().to_string();
            entries.insert(key.clone(), val);
            current_key = Some(key);
        } else {
            current_key = None;
        }
    }

    if !found_section {
        return None;
    }

    let split_list = |key: &str| -> Vec<String> {
        entries
            .get(key)
            .map(|v| v.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    };

    Some(PytestConfig {
        testpaths: split_list("testpaths"),
        pythonpath: split_list("pythonpath"),
        python_files: split_list("python_files"),
        addopts: split_addopts(entries.get("addopts").map(String::as_str).unwrap_or("")),
    })
}

fn split_ini_kv(line: &str) -> Option<(&str, &str)> {
    let eq = line.find('=');
    let colon = line.find(':');
    let idx = match (eq, colon) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    Some((&line[..idx], &line[idx + 1..]))
}

/// Builds the ordered, deduplicated list of repo-relative import roots for a
/// project: project dir, `src/`, `pythonpath` from pytest config, and
/// `[test_select] python_roots`.
fn collect_import_roots(
    project_dir: &str,
    pythonpath: &[String],
    extra_roots: &[String],
) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    let mut push_unique = |dir: String| {
        if !roots.contains(&dir) {
            roots.push(dir);
        }
    };

    push_unique(project_dir.to_string());
    push_unique(join_rel(project_dir, "src"));

    for entry in pythonpath {
        push_unique(resolve_root_entry(project_dir, entry));
    }
    for entry in extra_roots {
        let norm = normalize_dir(entry);
        // Accept both project-relative roots (`lib`) and already-repo-relative
        // roots inside this project (`backend/lib`).
        if !project_dir.is_empty() && (norm == project_dir || in_dir(&norm, project_dir)) {
            push_unique(norm);
        } else {
            push_unique(resolve_root_entry(project_dir, entry));
        }
    }

    roots
}

fn resolve_root_entry(project_dir: &str, entry: &str) -> String {
    let norm = normalize_dir(entry);
    if norm.is_empty() {
        project_dir.to_string()
    } else {
        join_rel(project_dir, &norm)
    }
}

/// Discovers test files under `project_dir` matching pytest's `python_files`
/// (defaulting to `test_*.py` and `*_test.py`), restricted to `testpaths` when
/// configured.
fn discover_test_files(
    universe: &FileUniverse,
    project_dir: &str,
    cfg: &PytestConfig,
) -> Vec<String> {
    let allowed_dirs: Vec<String> = cfg
        .testpaths
        .iter()
        .map(|p| resolve_root_entry(project_dir, p))
        .collect();

    let patterns: Vec<&str> = if cfg.python_files.is_empty() {
        vec!["test_*.py", "*_test.py"]
    } else {
        cfg.python_files.iter().map(String::as_str).collect()
    };

    let mut tests = Vec::new();
    for (path, _) in universe.under(project_dir) {
        let name = basename(path);
        if !patterns.iter().any(|pat| simple_glob_match(pat, name)) {
            continue;
        }
        if !allowed_dirs.is_empty()
            && !allowed_dirs
                .iter()
                .any(|dir| path == dir || in_dir(path, dir))
        {
            continue;
        }
        tests.push(path.to_string());
    }
    tests.sort();
    tests
}

/// Collects project-level global files: `pyproject.toml`, `setup.cfg`,
/// `setup.py`, `pytest.ini`, `.pytest.ini`, `pytest.toml`, `.pytest.toml`,
/// `tox.ini`, `requirements*.txt`, `uv.lock`, `poetry.lock`, `Pipfile.lock`.
fn collect_global_files(universe: &FileUniverse, project_dir: &str) -> BTreeSet<String> {
    let mut globals = BTreeSet::new();
    for (path, _) in universe.under(project_dir) {
        if is_global_filename(basename(path)) {
            globals.insert(path.to_string());
        }
    }
    globals
}

fn is_global_filename(name: &str) -> bool {
    GLOBAL_FILENAMES.contains(&name) || (name.starts_with("requirements") && name.ends_with(".txt"))
}

/// Builds the `<python> --version` argv for the configured runner (or default).
pub fn python_version_command(runner: Option<&str>, has_uv_lock: bool) -> Vec<String> {
    let Some(runner) = runner.map(str::trim).filter(|s| !s.is_empty()) else {
        return if has_uv_lock {
            vec![
                "uv".to_string(),
                "run".to_string(),
                "python".to_string(),
                "--version".to_string(),
            ]
        } else {
            vec!["python".to_string(), "--version".to_string()]
        };
    };

    let tokens = split_command(runner);
    if tokens.len() >= 2
        && matches!(tokens[0].as_str(), "uv" | "poetry" | "pipenv")
        && tokens[1] == "run"
    {
        return vec![
            tokens[0].clone(),
            "run".to_string(),
            "python".to_string(),
            "--version".to_string(),
        ];
    }

    if let Some(m_pos) = tokens.iter().position(|t| t == "-m")
        && m_pos > 0
    {
        let mut cmd: Vec<String> = tokens[..m_pos].to_vec();
        cmd.push("--version".to_string());
        return cmd;
    }

    if let Some(first) = tokens.first() {
        let name = basename(&first.replace('\\', "/")).to_ascii_lowercase();
        if name == "pytest" || name == "pytest.exe" {
            return vec!["python".to_string(), "--version".to_string()];
        }
        return vec![first.clone(), "--version".to_string()];
    }

    vec!["python".to_string(), "--version".to_string()]
}

fn detect_toolchain(cwd: &Path, runner: Option<&str>, has_uv_lock: bool) -> String {
    let argv = python_version_command(runner, has_uv_lock);
    if let Some(line) = run_version_cmd(cwd, &argv) {
        return line;
    }
    // Fall back to `python3 --version` when `python` is absent on Unix-like systems.
    if argv.first().is_some_and(|exe| exe == "python")
        && let Some(line) = run_version_cmd(cwd, &["python3".to_string(), "--version".to_string()])
    {
        return line;
    }
    UNKNOWN_TOOLCHAIN.to_string()
}

fn run_version_cmd(cwd: &Path, argv: &[String]) -> Option<String> {
    let (exe, args) = argv.split_first()?;
    let mut cmd = Command::new(exe);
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
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    first_nonempty_line(&output.stdout).or_else(|| first_nonempty_line(&output.stderr))
}

fn first_nonempty_line(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

// ============================================================================
// Dependency closure & module resolution
// ============================================================================

/// Resolves all file dependencies for a single pytest test file, including its
/// `conftest.py` chain, `pytest_plugins`, transitive imports, and dotted string
/// literals.
fn resolve_unit_deps(
    test_path: &str,
    project_dir: &str,
    universe: &FileUniverse,
    root: &Path,
    resolver: &ModuleResolver<'_>,
    parse_cache: &mut HashMap<String, ParsedFile>,
) -> Result<Deps, PhaseError> {
    // Non-Python test files (such as `.txt` doctests from `--doctest-glob` or
    // plugin-collected files) cannot have their Python imports resolved
    // statically, so mark them Global so no needed test is skipped (DEC-043).
    if !is_python_file(test_path) {
        return Ok(Deps::Global);
    }

    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();

    enqueue(&mut visited, &mut queue, test_path.to_string());

    // Every conftest.py from the test file's folder up to the project dir.
    for conftest in conftest_chain(test_path, project_dir, universe) {
        enqueue(&mut visited, &mut queue, conftest);
    }

    // Any enclosing package `__init__.py` files pytest loads when importing the
    // test module.
    for init_file in enclosing_init_chain(test_path, project_dir, universe) {
        enqueue(&mut visited, &mut queue, init_file);
    }

    while let Some(file_path) = queue.pop_front() {
        let parsed = get_or_parse_file(&file_path, root, parse_cache)?;
        if parsed.has_dynamic_import {
            return Ok(Deps::Global);
        }

        for import in &parsed.imports {
            match resolver.resolve_import(&file_path, import) {
                ResolveOutcome::Global => return Ok(Deps::Global),
                ResolveOutcome::Files(paths) => {
                    for p in paths {
                        enqueue(&mut visited, &mut queue, p);
                    }
                }
            }
        }

        for dotted in &parsed.dotted_strings {
            for p in resolver.resolve_dotted_string(dotted) {
                enqueue(&mut visited, &mut queue, p);
            }
        }
    }

    Ok(Deps::Files(visited))
}

fn enqueue(visited: &mut BTreeSet<String>, queue: &mut VecDeque<String>, path: String) {
    if visited.insert(path.clone()) {
        queue.push_back(path);
    }
}

/// Returns every `conftest.py` in `universe` from `test_path`'s directory up to
/// and including `project_dir`.
fn conftest_chain(test_path: &str, project_dir: &str, universe: &FileUniverse) -> Vec<String> {
    let mut out = Vec::new();
    let mut dir = parent_dir(test_path);
    loop {
        let candidate = join_rel(dir, "conftest.py");
        if universe.contains(&candidate) {
            out.push(candidate);
        }
        if dir == project_dir || dir.is_empty() {
            break;
        }
        let next = parent_dir(dir);
        if next == dir {
            break;
        }
        // Stop if we would step outside `project_dir`.
        if !project_dir.is_empty() && next != project_dir && !in_dir(next, project_dir) {
            break;
        }
        dir = next;
    }
    out
}

/// Walks up from `test_path`'s directory while `__init__.py` exists, stopping
/// at the first directory without `__init__.py` or at `project_dir`.
fn enclosing_init_chain(
    test_path: &str,
    project_dir: &str,
    universe: &FileUniverse,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut dir = parent_dir(test_path);
    loop {
        let candidate = join_rel(dir, "__init__.py");
        if universe.contains(&candidate) {
            out.push(candidate);
        } else {
            break;
        }
        if dir == project_dir || dir.is_empty() {
            break;
        }
        let next = parent_dir(dir);
        if next == dir {
            break;
        }
        if !project_dir.is_empty() && next != project_dir && !in_dir(next, project_dir) {
            break;
        }
        dir = next;
    }
    out
}

fn get_or_parse_file<'a>(
    file_path: &str,
    root: &Path,
    cache: &'a mut HashMap<String, ParsedFile>,
) -> Result<&'a ParsedFile, PhaseError> {
    if !cache.contains_key(file_path) {
        let full_path = root.join(file_path);
        let bytes = fs::read(&full_path)?;
        let text = String::from_utf8_lossy(&bytes);
        let parsed = parse_python_source(&text);
        cache.insert(file_path.to_string(), parsed);
    }
    cache
        .get(file_path)
        .ok_or_else(|| PhaseError::config_error(format!("missing parsed cache for {file_path}")))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolveOutcome {
    Files(Vec<String>),
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModuleHit {
    /// Resolved to a `.py`/`.pyi` file or `__init__.py`/`.pyi`.
    File,
    /// Resolved to a PEP 420 namespace directory (no `__init__.py`).
    Namespace,
}

struct ModuleResolver<'a> {
    universe: &'a FileUniverse,
    project_dir: &'a str,
    roots: Vec<String>,
    /// All repo-relative directories that contain at least one `.py` or `.pyi`
    /// file (including all ancestor directories up to the repo root), for fast
    /// namespace-package and local-top-package checks.
    py_dirs: BTreeSet<String>,
}

impl<'a> ModuleResolver<'a> {
    fn new(universe: &'a FileUniverse, project_dir: &'a str, roots: Vec<String>) -> Self {
        let mut py_dirs = BTreeSet::new();
        for (path, _) in universe.under(project_dir) {
            if is_python_file(path) {
                let mut dir = parent_dir(path);
                loop {
                    if !py_dirs.insert(dir.to_string()) {
                        break;
                    }
                    if dir.is_empty() {
                        break;
                    }
                    let next = parent_dir(dir);
                    if next == dir {
                        break;
                    }
                    dir = next;
                }
            }
        }
        Self {
            universe,
            project_dir,
            roots,
            py_dirs,
        }
    }

    fn resolve_import(&self, current_file: &str, import: &PyImport) -> ResolveOutcome {
        match import {
            PyImport::Absolute { module } => self.resolve_absolute(module, &[]),
            PyImport::From {
                level: 0,
                module,
                names,
            } => self.resolve_absolute(module, names),
            PyImport::From {
                level,
                module,
                names,
            } => self.resolve_relative(current_file, *level, module, names),
        }
    }

    fn resolve_absolute(&self, module: &str, names: &[String]) -> ResolveOutcome {
        let segments: Vec<&str> = module.split('.').filter(|s| !s.is_empty()).collect();
        let Some(&top) = segments.first() else {
            return ResolveOutcome::Files(Vec::new());
        };

        let mut collected = Vec::new();
        let mut found_hit: Option<(String, ModuleHit)> = None;

        for root in &self.roots {
            if let Some((hit, files)) = self.resolve_in_root(root, &segments) {
                collected.extend(files);
                found_hit = Some((root.clone(), hit));
                break;
            }
        }

        let Some((matched_root, hit)) = found_hit else {
            // If the top package exists locally under any root, an unresolved
            // submodule makes the unit Global. Otherwise it is stdlib/third-party.
            if self.top_package_is_local(top) {
                return ResolveOutcome::Global;
            }
            return ResolveOutcome::Files(Vec::new());
        };

        // For `from a import c, d`, also resolve `a.c`, `a.d` when they exist as
        // submodules/subpackages.
        if !names.is_empty() {
            let mut all_names_resolved = true;
            for name in names {
                if name == "*" {
                    continue;
                }
                let mut child_segments = segments.clone();
                child_segments.push(name.as_str());
                if let Some((_, child_files)) = self.resolve_in_root(&matched_root, &child_segments)
                {
                    collected.extend(child_files);
                } else {
                    all_names_resolved = false;
                }
            }
            // If `module` was only a namespace directory (no `module.py` or
            // `module/__init__.py`), then every imported name MUST be a
            // submodule/subpackage; otherwise it is unresolved.
            if hit == ModuleHit::Namespace && !all_names_resolved {
                return ResolveOutcome::Global;
            }
        }

        ResolveOutcome::Files(collected)
    }

    fn resolve_relative(
        &self,
        current_file: &str,
        level: usize,
        module: &str,
        names: &[String],
    ) -> ResolveOutcome {
        let Some(base_dir) = relative_base_dir(current_file, level, self.project_dir) else {
            return ResolveOutcome::Global;
        };

        let mut collected = Vec::new();
        let segments: Vec<&str> = module.split('.').filter(|s| !s.is_empty()).collect();

        if segments.is_empty() {
            // `from . import x, y` or `from .. import x`
            let init = self.find_init_in_dir(&base_dir);
            let has_init = init.is_some();
            if let Some(init_path) = init {
                collected.push(init_path);
            }
            self.collect_ancestor_inits(&base_dir, &mut collected);

            for name in names {
                if name == "*" {
                    if !has_init {
                        return ResolveOutcome::Global;
                    }
                    continue;
                }
                if let Some((_, child_files)) = self.resolve_in_root(&base_dir, &[name.as_str()]) {
                    collected.extend(child_files);
                } else if !has_init {
                    return ResolveOutcome::Global;
                }
            }
            return ResolveOutcome::Files(collected);
        }

        // `from ..a.b import c`
        let Some((hit, files)) = self.resolve_in_root(&base_dir, &segments) else {
            return ResolveOutcome::Global;
        };
        collected.extend(files);
        self.collect_ancestor_inits(&base_dir, &mut collected);

        if !names.is_empty() {
            let mut all_names_resolved = true;
            for name in names {
                if name == "*" {
                    continue;
                }
                let mut child_segments = segments.clone();
                child_segments.push(name.as_str());
                if let Some((_, child_files)) = self.resolve_in_root(&base_dir, &child_segments) {
                    collected.extend(child_files);
                } else {
                    all_names_resolved = false;
                }
            }
            if hit == ModuleHit::Namespace && !all_names_resolved {
                return ResolveOutcome::Global;
            }
        }

        ResolveOutcome::Files(collected)
    }

    /// Resolves a dotted string literal (such as `mock.patch("pkg.mod.func")`)
    /// by finding the longest prefix that resolves to a local Python module or
    /// package file. Never marks a unit Global.
    fn resolve_dotted_string(&self, dotted: &str) -> Vec<String> {
        let segments: Vec<&str> = dotted.split('.').collect();
        if segments.len() < 2 || !segments.iter().all(|s| is_valid_ident(s)) {
            return Vec::new();
        }
        // Try longest prefix down to 1 segment (e.g. `mod.func` -> `mod.py`).
        for len in (1..=segments.len()).rev() {
            let prefix = &segments[..len];
            for root in &self.roots {
                if let Some((ModuleHit::File, files)) = self.resolve_in_root(root, prefix) {
                    return files;
                }
            }
        }
        Vec::new()
    }

    /// Resolves `segments` under `root`. Returns the hit kind and all files
    /// (including every `__init__.py` along the way).
    fn resolve_in_root(&self, root: &str, segments: &[&str]) -> Option<(ModuleHit, Vec<String>)> {
        if segments.is_empty() {
            return None;
        }
        let rel = segments.join("/");
        let target = join_rel(root, &rel);

        let (hit, leaf_file) = if let Some(py) = self.find_module_file(&target) {
            (ModuleHit::File, Some(py))
        } else if let Some(init) = self.find_init_in_dir(&target) {
            (ModuleHit::File, Some(init))
        } else if self.py_dirs.contains(&target) {
            (ModuleHit::Namespace, None)
        } else {
            return None;
        };

        let mut files = Vec::new();
        // Add every `__init__.py` on the way from `root` to the parent of `target`.
        let mut cur = root.to_string();
        for seg in &segments[..segments.len() - 1] {
            cur = join_rel(&cur, seg);
            if let Some(init) = self.find_init_in_dir(&cur) {
                files.push(init);
            }
        }
        if let Some(leaf) = leaf_file {
            files.push(leaf);
        }
        Some((hit, files))
    }

    fn top_package_is_local(&self, top: &str) -> bool {
        self.roots.iter().any(|root| {
            let target = join_rel(root, top);
            self.find_module_file(&target).is_some()
                || self.find_init_in_dir(&target).is_some()
                || self.py_dirs.contains(&target)
        })
    }

    fn find_module_file(&self, base_without_ext: &str) -> Option<String> {
        let py = format!("{base_without_ext}.py");
        if self.universe.contains(&py) {
            return Some(py);
        }
        let pyi = format!("{base_without_ext}.pyi");
        if self.universe.contains(&pyi) {
            return Some(pyi);
        }
        None
    }

    fn find_init_in_dir(&self, dir: &str) -> Option<String> {
        let py = join_rel(dir, "__init__.py");
        if self.universe.contains(&py) {
            return Some(py);
        }
        let pyi = join_rel(dir, "__init__.pyi");
        if self.universe.contains(&pyi) {
            return Some(pyi);
        }
        None
    }

    /// Walks up from `dir` collecting enclosing `__init__.py` files up to the
    /// project directory.
    fn collect_ancestor_inits(&self, dir: &str, out: &mut Vec<String>) {
        let mut cur = dir;
        loop {
            if let Some(init) = self.find_init_in_dir(cur) {
                out.push(init);
            }
            if cur == self.project_dir || cur.is_empty() {
                break;
            }
            let next = parent_dir(cur);
            if next == cur {
                break;
            }
            if !self.project_dir.is_empty()
                && next != self.project_dir
                && !in_dir(next, self.project_dir)
            {
                break;
            }
            cur = next;
        }
    }
}

/// Computes the base directory for a relative import of `level` dots inside
/// `current_file`. Returns `None` if the relative import escapes above
/// `project_dir` (or the repository root).
fn relative_base_dir(current_file: &str, level: usize, project_dir: &str) -> Option<String> {
    if level == 0 {
        return None;
    }
    let mut dir = parent_dir(current_file);
    for _ in 1..level {
        if dir == project_dir || dir.is_empty() {
            return None;
        }
        let next = parent_dir(dir);
        if next == dir {
            return None;
        }
        if !project_dir.is_empty() && next != project_dir && !in_dir(next, project_dir) {
            return None;
        }
        dir = next;
    }
    Some(dir.to_string())
}

// ============================================================================
// Folders that pytest lists (T-375, DEC-085, refined by GitHub #78 / DEC-098)
// ============================================================================

/// Starts the digest of a folder without the names of other test files, see
/// [`PytestListings`]. The digest of a whole listing never starts so: a record
/// with one kind does not match the other. Records without this form come from
/// an older phase (or from a unit whose own code listed the folder), so each
/// such unit is selected once more by the next new file.
pub const WITHOUT_TESTS: &str = "without-tests:";

/// Code that has one of these words could look into a folder (DEC-085,
/// fallback rule under GitHub #78 / DEC-098 when the pytest plugin gave no
/// listings or compiled repository code ran in the pytest process).
const FOLDER_WORDS: [&str; 9] = [
    "listdir",
    "scandir",
    "iterdir",
    "glob",
    "rglob",
    "walk",
    "fwalk",
    "iter_modules",
    "walk_packages",
];

/// True when `path` (a normalized observation path, see
/// [`crate::select::trace::Normalizer`]) is a file of the repository that ends
/// in `.pyd` or `.dll` and lies outside a `site-packages` folder (DEC-085,
/// refined by GitHub #78 / DEC-098). Compiled code loaded into the pytest
/// process can list a folder without Python's audit hook noticing, so phase
/// falls back to the word rule of [`PytestListings::could_look_into_folders`].
pub fn is_repo_compiled_code(path: &str) -> bool {
    if path.starts_with(trace::ABS_PREFIX) {
        return false;
    }
    let is_compiled = path
        .as_bytes()
        .last_chunk::<4>()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(b".pyd") || ext.eq_ignore_ascii_case(b".dll"));
    if !is_compiled {
        return false;
    }
    !parent_dir(path)
        .split('/')
        .any(|part| part.eq_ignore_ascii_case("site-packages"))
}

/// Digests the folders that only pytest itself listed for a unit, without the
/// names of other test files (DEC-085, refined by GitHub #78 / DEC-098).
///
/// Such a listing says nothing about the test when the pytest plugin saw no
/// other code list the folder (or, as fallback when the plugin gave no notes or
/// the pytest process read repository compiled code, when the unit's own code
/// could not look into a folder, [`PytestListings::could_look_into_folders`]).
/// All other names count, since a new `conftest.py`, `__init__.py` or normal
/// module can change any test. So does the name of a test file that the code of
/// the unit names ([`PytestListings::named_tests`]): the import system finds
/// out from the listing alone that a module is missing.
pub struct PytestListings<'a> {
    root: &'a Path,
    universe: &'a FileUniverse,
    /// The test files that have a Python unit, written as by [`fold`].
    test_files: BTreeSet<String>,
    /// The module names of these files.
    test_modules: HashSet<String>,
    /// What the code says by file; each file is read once.
    code: RefCell<HashMap<String, CodeWords>>,
    /// The [`known_names`] by folder.
    known: RefCell<HashMap<String, HashSet<String>>>,
}

/// What the words of a Python file say.
#[derive(Debug, Clone, Default)]
struct CodeWords {
    /// It has one of [`FOLDER_WORDS`], or it cannot be read.
    looks_into_folders: bool,
    /// The modules of test files it names.
    tests: BTreeSet<String>,
}

/// The names in a folder that count in the digest of its listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedNames {
    /// The digest of the names that are no test file with a unit.
    others: String,
    /// The names of the test files with a unit.
    tests: BTreeSet<String>,
}

impl ListedNames {
    /// The digest of the folder for a unit whose code names the test modules
    /// `named` ([`PytestListings::named_tests`]).
    pub fn digest(&self, named: &BTreeSet<String>) -> String {
        let tests = self.tests.iter().map(String::as_str);
        let kept = tests.filter(|name| named.contains(module_name(name)));
        let names = names_digest(std::iter::once(self.others.as_str()).chain(kept));
        format!("{WITHOUT_TESTS}{names}")
    }
}

impl<'a> PytestListings<'a> {
    /// For the units of `projects` in the work tree at `root`.
    pub fn new(root: &'a Path, universe: &'a FileUniverse, projects: &[Project]) -> Self {
        let files: Vec<String> = projects
            .iter()
            .flat_map(|project| &project.units)
            .filter(|unit| unit.stack == Stack::Python)
            .filter_map(unit_test_file)
            .collect();
        Self {
            root,
            universe,
            test_files: files.iter().map(|file| fold(file)).collect(),
            test_modules: files
                .iter()
                .map(|file| module_name(basename(file)).to_string())
                .collect(),
            code: RefCell::default(),
            known: RefCell::default(),
        }
    }

    /// True when the own code of `unit` could look into a folder: one of
    /// [`FOLDER_WORDS`] stands in its test file, its `conftest.py` chain or a
    /// repository file it imports, or an import cannot be resolved.
    ///
    /// Under DEC-085 as refined by GitHub #78 (DEC-098), this word rule is the
    /// fallback used only when the pytest plugin could not report which folders
    /// other code listed or when the pytest process read compiled repository
    /// code ([`is_repo_compiled_code`]).
    ///
    /// `read` are the repository files that its pytest process read. The import
    /// graph does not find a module next to the test file, but the trace does.
    pub fn could_look_into_folders<'p>(
        &self,
        unit: &'p TestUnit,
        read: impl IntoIterator<Item = &'p str>,
    ) -> bool {
        unit.deps == Deps::Global
            || self
                .code_files(unit, read)
                .into_iter()
                .any(|file| self.words_of(file).looks_into_folders)
    }

    /// The modules of test files that the code of `unit` names anywhere; `read`
    /// are the repository files that its run read.
    pub fn named_tests<'p>(
        &self,
        unit: &'p TestUnit,
        read: impl IntoIterator<Item = &'p str>,
    ) -> BTreeSet<String> {
        self.code_files(unit, read)
            .into_iter()
            .flat_map(|file| self.words_of(file).tests)
            .collect()
    }

    /// True when [`ListedNames::digest`] with `named` leaves out the name of the
    /// repository file `path`.
    pub fn leaves_out(&self, path: &str, named: &BTreeSet<String>) -> bool {
        self.test_files.contains(&fold(path)) && !named.contains(module_name(basename(path)))
    }

    /// The names in each repository folder of `listed`, which has the digests
    /// of whole listings ([`trace::digest_all`]). A folder that cannot be read is
    /// left out.
    pub fn names_in(
        &self,
        listed: &BTreeMap<Observation, String>,
    ) -> Result<BTreeMap<String, ListedNames>, PhaseError> {
        let mut counted: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        let mut open: BTreeSet<Observation> = BTreeSet::new();
        for (observation, digest) in listed {
            let Observation::Listed(folder) = observation else {
                continue;
            };
            let Some(names) = entry_names(&self.root.join(folder)) else {
                continue;
            };
            let mut known = self.known.borrow_mut();
            let known = known
                .entry(folder.clone())
                .or_insert_with(|| known_names(self.universe, folder));
            let (names, unknown): (BTreeSet<String>, BTreeSet<String>) = names
                .into_iter()
                .partition(|name| known.contains(&fold(name)));
            // Git lists no file for the other names. They do not count when it
            // ignores them, and mostly it ignores all: then the digest is that of
            // the known names. Else a search for the name alone tells.
            if names_digest(names.iter().map(String::as_str)) != *digest {
                open.extend(unknown.into_iter().map(|pattern| Observation::Searched {
                    folder: folder.clone(),
                    pattern,
                }));
            }
            counted.insert(folder, names);
        }
        if !open.is_empty() {
            let nothing = names_digest([]);
            let context = DigestContext::new(self.root, self.universe);
            for (observation, digest) in trace::digest_all(&open, &context)? {
                if let Observation::Searched { folder, pattern } = observation
                    && digest != nothing
                    && let Some(names) = counted.get_mut(folder.as_str())
                {
                    names.insert(pattern);
                }
            }
        }
        let split = |(folder, names): (&str, BTreeSet<String>)| {
            let (tests, others): (BTreeSet<String>, BTreeSet<String>) = names
                .into_iter()
                .partition(|name| self.test_files.contains(&fold(&join_rel(folder, name))));
            let others = names_digest(others.iter().map(String::as_str));
            (folder.to_string(), ListedNames { others, tests })
        };
        Ok(counted.into_iter().map(split).collect())
    }

    /// The Python files of the repository among the dependencies of `unit` and
    /// `read`.
    fn code_files<'p>(
        &self,
        unit: &'p TestUnit,
        read: impl IntoIterator<Item = &'p str>,
    ) -> BTreeSet<&'p str> {
        let imported = match &unit.deps {
            Deps::Files(files) => Some(files.iter().map(String::as_str)),
            Deps::Global => None,
        };
        imported
            .into_iter()
            .flatten()
            .chain(read)
            .filter(|path| is_python_file(path) && self.universe.contains(path))
            .collect()
    }

    fn words_of(&self, file: &str) -> CodeWords {
        if let Some(known) = self.code.borrow().get(file) {
            return known.clone();
        }
        let words = match read_file_lossy(self.root, file) {
            Some(text) => self.words_in(&text),
            None => CodeWords {
                looks_into_folders: true,
                ..CodeWords::default()
            },
        };
        self.code
            .borrow_mut()
            .insert(file.to_string(), words.clone());
        words
    }

    /// Strings and comments count too: code in an f-string looks like a string.
    fn words_in(&self, text: &str) -> CodeWords {
        let mut found = CodeWords::default();
        for word in text.split(|ch| !is_ident_continue(ch)) {
            if word.is_empty() {
                continue;
            }
            found.looks_into_folders |= FOLDER_WORDS.contains(&word);
            if self.test_modules.contains(word) {
                found.tests.insert(word.to_string());
            }
        }
        found
    }
}

/// The folders from the project folder of `unit` to its test file, both
/// included; none when the file lies outside the project folder.
pub fn folders_to_test(unit: &TestUnit) -> Vec<String> {
    let project = normalize_dir(&unit.project_dir);
    let Some(file) = unit_test_file(unit).filter(|file| in_dir(file, &project)) else {
        return Vec::new();
    };
    ancestor_dirs(parent_dir(&file))
        .into_iter()
        .filter(|dir| *dir == project || in_dir(dir, &project))
        .collect()
}

/// The entry names of the folder `dir`, `None` when it cannot be listed.
fn entry_names(dir: &Path) -> Option<Vec<String>> {
    fs::read_dir(dir)
        .ok()?
        .map(|entry| Some(entry.ok()?.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// The entries of the folder `dir` that are files of `universe` or hold some,
/// written as by [`fold`], and `.git`, which git neither lists nor ignores.
fn known_names(universe: &FileUniverse, dir: &str) -> HashSet<String> {
    universe
        .under(dir)
        .filter_map(|(path, _)| {
            let rest = path.strip_prefix(dir)?.trim_start_matches('/');
            rest.split('/').next().map(fold)
        })
        .chain(std::iter::once(".git".to_string()))
        .collect()
}

/// SHA-256 over the sorted `names`, each ended by NUL, as [`trace::digest_all`]
/// digests a listing.
fn names_digest<'n>(names: impl IntoIterator<Item = &'n str>) -> String {
    let sorted: BTreeSet<&str> = names.into_iter().collect();
    let mut hasher = Sha256::new();
    for name in sorted {
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
    }
    let mut digest = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(digest, "{byte:02x}");
    }
    digest
}

/// The name by which Python imports the file `name`.
fn module_name(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// A path for comparing: lower case on Windows, as is elsewhere.
fn fold(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

// ============================================================================
// Python lexer & import parser (no Python runtime required)
// ============================================================================

/// A parsed import statement or directive from a Python source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PyImport {
    /// `import a.b` or `importlib.import_module("a.b")` or `pytest_plugins`.
    Absolute { module: String },
    /// `from a.b import c, d` (`level == 0`) or `from ..a import b` (`level >= 1`).
    From {
        level: usize,
        module: String,
        names: Vec<String>,
    },
}

/// All import-relevant facts extracted from one Python source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedFile {
    /// Static imports (`import`, `from ... import`, literal `import_module` /
    /// `__import__`, literal `pytest_plugins`).
    pub imports: Vec<PyImport>,
    /// Dotted string literals that may name a local module (such as
    /// `mock.patch("pkg.mod.func")`).
    pub dotted_strings: Vec<String>,
    /// True when the file has a dynamic import that cannot be resolved
    /// statically (non-literal `import_module` / `__import__` / `pytest_plugins`).
    pub has_dynamic_import: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ident(String),
    /// A static string literal (not a dynamic f-string with `{...}`).
    StringLit(String),
    /// A dynamic f-string containing `{...}`.
    DynamicString,
    Dot,
    Comma,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Eq,
    Semicolon,
    Colon,
    Star,
    /// Significant newline (outside `()`, `[]`, `{}`).
    Newline,
    /// Any other operator or literal token.
    Other,
}

/// Parses a Python source file into imports, dotted string literals and
/// dynamic-import flags without running Python.
pub fn parse_python_source(source: &str) -> ParsedFile {
    let tokens = tokenize(source);
    let mut parsed = ParsedFile::default();
    let mut i = 0;
    let mut at_stmt_start = true;

    while i < tokens.len() {
        match &tokens[i] {
            Token::Newline | Token::Semicolon | Token::Colon => {
                at_stmt_start = true;
                i += 1;
            }
            Token::Ident(word) if at_stmt_start && word == "import" => {
                i = parse_import_stmt(&tokens, i + 1, &mut parsed);
                at_stmt_start = false;
            }
            Token::Ident(word) if at_stmt_start && word == "from" => {
                i = parse_from_stmt(&tokens, i + 1, &mut parsed);
                at_stmt_start = false;
            }
            Token::Ident(word) if at_stmt_start && word == "pytest_plugins" => {
                if let Some(next_i) = parse_pytest_plugins(&tokens, i + 1, &mut parsed) {
                    i = next_i;
                    at_stmt_start = false;
                } else {
                    i += 1;
                    at_stmt_start = false;
                }
            }
            Token::Ident(word)
                if (word == "import_module" || word == "__import__")
                    && tokens.get(i + 1) == Some(&Token::LParen)
                    && !is_def_keyword(tokens.get(i.wrapping_sub(1))) =>
            {
                i = parse_dynamic_import_call(&tokens, i + 2, &mut parsed);
                at_stmt_start = false;
            }
            Token::StringLit(val) => {
                if looks_like_dotted_name(val) {
                    parsed.dotted_strings.push(val.clone());
                }
                i += 1;
                at_stmt_start = false;
            }
            _ => {
                i += 1;
                at_stmt_start = false;
            }
        }
    }

    parsed
}

fn is_def_keyword(tok: Option<&Token>) -> bool {
    matches!(tok, Some(Token::Ident(w)) if w == "def")
}

/// Parses `a.b [as alias], c.d [as alias]` after `import`.
fn parse_import_stmt(tokens: &[Token], mut i: usize, parsed: &mut ParsedFile) -> usize {
    loop {
        let (module, next) = read_dotted_ident(tokens, i);
        if module.is_empty() {
            return next;
        }
        parsed.imports.push(PyImport::Absolute { module });
        i = next;
        if matches!(tokens.get(i), Some(Token::Ident(w)) if w == "as") {
            i += 1;
            if matches!(tokens.get(i), Some(Token::Ident(_))) {
                i += 1;
            }
        }
        if tokens.get(i) == Some(&Token::Comma) {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Parses `<dots><optional module> import <names>` after `from`.
fn parse_from_stmt(tokens: &[Token], mut i: usize, parsed: &mut ParsedFile) -> usize {
    let mut level = 0;
    while tokens.get(i) == Some(&Token::Dot) {
        level += 1;
        i += 1;
    }

    // `from . import x`: the keyword is not a module name.
    let (module, next) = if matches!(tokens.get(i), Some(Token::Ident(w)) if w == "import") {
        (String::new(), i)
    } else {
        read_dotted_ident(tokens, i)
    };
    i = next;

    if !matches!(tokens.get(i), Some(Token::Ident(w)) if w == "import") {
        return i;
    }
    i += 1;

    let mut names = Vec::new();
    if tokens.get(i) == Some(&Token::Star) {
        names.push("*".to_string());
        i += 1;
    } else {
        let parenthesized = tokens.get(i) == Some(&Token::LParen);
        if parenthesized {
            i += 1;
        }
        loop {
            if parenthesized && tokens.get(i) == Some(&Token::RParen) {
                i += 1;
                break;
            }
            let Some(Token::Ident(name)) = tokens.get(i) else {
                break;
            };
            names.push(name.clone());
            i += 1;
            if matches!(tokens.get(i), Some(Token::Ident(w)) if w == "as") {
                i += 1;
                if matches!(tokens.get(i), Some(Token::Ident(_))) {
                    i += 1;
                }
            }
            if tokens.get(i) == Some(&Token::Comma) {
                i += 1;
            } else {
                if parenthesized && tokens.get(i) == Some(&Token::RParen) {
                    i += 1;
                }
                break;
            }
        }
    }

    parsed.imports.push(PyImport::From {
        level,
        module,
        names,
    });
    i
}

/// Parses `pytest_plugins = "a.b"` or `pytest_plugins = ["a.b", "c.d"]` or
/// `pytest_plugins: list[str] = (...)`. Returns `None` if this is not an
/// assignment.
fn parse_pytest_plugins(tokens: &[Token], mut i: usize, parsed: &mut ParsedFile) -> Option<usize> {
    // Optional type annotation: `pytest_plugins: ... = ...`
    if tokens.get(i) == Some(&Token::Colon) {
        i += 1;
        while i < tokens.len()
            && !matches!(tokens[i], Token::Eq | Token::Newline | Token::Semicolon)
        {
            i += 1;
        }
    }
    // Optional `+` before `=` (`pytest_plugins += [...]`)
    if tokens.get(i) == Some(&Token::Other) && tokens.get(i + 1) == Some(&Token::Eq) {
        i += 1;
    }
    if tokens.get(i) != Some(&Token::Eq) {
        return None;
    }
    i += 1;

    match tokens.get(i) {
        Some(Token::StringLit(val)) => {
            // Check there's no trailing operator like `"a" + b`.
            if matches!(
                tokens.get(i + 1),
                None | Some(Token::Newline) | Some(Token::Semicolon)
            ) {
                if !val.is_empty() {
                    parsed.imports.push(PyImport::Absolute {
                        module: val.clone(),
                    });
                }
                Some(i + 1)
            } else {
                parsed.has_dynamic_import = true;
                Some(i + 1)
            }
        }
        Some(Token::LBracket | Token::LParen) => {
            let close = if tokens.get(i) == Some(&Token::LBracket) {
                Token::RBracket
            } else {
                Token::RParen
            };
            i += 1;
            let mut literal_only = true;
            let mut mods = Vec::new();
            while i < tokens.len() && tokens[i] != close {
                match &tokens[i] {
                    Token::StringLit(val) => {
                        mods.push(val.clone());
                        i += 1;
                        if tokens.get(i) == Some(&Token::Comma) {
                            i += 1;
                        } else if tokens.get(i) != Some(&close) {
                            literal_only = false;
                            break;
                        }
                    }
                    _ => {
                        literal_only = false;
                        break;
                    }
                }
            }
            if literal_only && tokens.get(i) == Some(&close) {
                for module in mods {
                    if !module.is_empty() {
                        parsed.imports.push(PyImport::Absolute { module });
                    }
                }
                Some(i + 1)
            } else {
                parsed.has_dynamic_import = true;
                Some(i)
            }
        }
        _ => {
            parsed.has_dynamic_import = true;
            Some(i)
        }
    }
}

/// Parses the argument list of `import_module(...)` or `__import__(...)`
/// starting right after the opening `(`.
fn parse_dynamic_import_call(tokens: &[Token], start: usize, parsed: &mut ParsedFile) -> usize {
    let mut depth = 1usize;
    let mut i = start;
    let mut args: Vec<Vec<&Token>> = Vec::new();
    let mut current: Vec<&Token> = Vec::new();

    while i < tokens.len() && depth > 0 {
        match &tokens[i] {
            Token::LParen | Token::LBracket | Token::LBrace => {
                depth += 1;
                current.push(&tokens[i]);
            }
            Token::RParen | Token::RBracket | Token::RBrace => {
                depth -= 1;
                if depth == 0 {
                    if !current.is_empty() {
                        args.push(current);
                    }
                    i += 1;
                    break;
                }
                current.push(&tokens[i]);
            }
            Token::Comma if depth == 1 => {
                args.push(current);
                current = Vec::new();
            }
            tok => current.push(tok),
        }
        i += 1;
    }

    // Extract the module name argument (first positional or `name=...`).
    let name_lit = extract_string_arg(args.first().map(Vec::as_slice), "name")
        .or_else(|| find_kw_string_arg(&args, "name"));

    let Some(mod_name) = name_lit else {
        parsed.has_dynamic_import = true;
        return i;
    };

    if let Some(stripped) = mod_name.strip_prefix('.') {
        // Relative dynamic import: `import_module(".sub", package="pkg")`
        let dots = 1 + stripped.chars().take_while(|c| *c == '.').count();
        let rest = mod_name.trim_start_matches('.');
        let pkg_arg = args.get(1).map(Vec::as_slice);
        if let Some(pkg) =
            extract_string_arg(pkg_arg, "package").or_else(|| find_kw_string_arg(&args, "package"))
        {
            // Resolve relative to the literal `package` name.
            if let Some(abs) = resolve_relative_package(&pkg, dots, rest) {
                parsed.imports.push(PyImport::Absolute { module: abs });
            } else {
                parsed.has_dynamic_import = true;
            }
        } else if is_package_dunder(pkg_arg) {
            parsed.imports.push(PyImport::From {
                level: dots,
                module: rest.to_string(),
                names: Vec::new(),
            });
        } else {
            parsed.has_dynamic_import = true;
        }
    } else if !mod_name.is_empty() {
        parsed.imports.push(PyImport::Absolute { module: mod_name });
    } else {
        parsed.has_dynamic_import = true;
    }

    i
}

fn extract_string_arg(arg: Option<&[&Token]>, kw_name: &str) -> Option<String> {
    let slice = arg?;
    match slice {
        [Token::StringLit(val)] => Some(val.clone()),
        [Token::Ident(k), Token::Eq, Token::StringLit(val)] if k == kw_name => Some(val.clone()),
        _ => None,
    }
}

fn find_kw_string_arg(args: &[Vec<&Token>], kw_name: &str) -> Option<String> {
    args.iter().find_map(|arg| match arg.as_slice() {
        [Token::Ident(k), Token::Eq, Token::StringLit(val)] if k == kw_name => Some(val.clone()),
        _ => None,
    })
}

fn is_package_dunder(arg: Option<&[&Token]>) -> bool {
    match arg {
        Some([Token::Ident(w)]) => w == "__package__" || w == "__name__",
        Some([Token::Ident(k), Token::Eq, Token::Ident(w)]) if k == "package" => {
            w == "__package__" || w == "__name__"
        }
        _ => false,
    }
}

fn resolve_relative_package(package: &str, dots: usize, rest: &str) -> Option<String> {
    let mut parts: Vec<&str> = package.split('.').filter(|s| !s.is_empty()).collect();
    if dots == 0 || dots - 1 > parts.len() {
        return None;
    }
    let keep = parts.len() - (dots - 1);
    parts.truncate(keep);
    if !rest.is_empty() {
        parts.extend(rest.split('.').filter(|s| !s.is_empty()));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("."))
    }
}

fn read_dotted_ident(tokens: &[Token], mut i: usize) -> (String, usize) {
    let mut parts = Vec::new();
    let Some(Token::Ident(first)) = tokens.get(i) else {
        return (String::new(), i);
    };
    parts.push(first.as_str());
    i += 1;
    while tokens.get(i) == Some(&Token::Dot) {
        let Some(Token::Ident(next)) = tokens.get(i + 1) else {
            break;
        };
        parts.push(next.as_str());
        i += 2;
    }
    (parts.join("."), i)
}

/// Tokenizes Python source, skipping comments, line continuations and
/// non-significant newlines inside brackets.
fn tokenize(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut tokens = Vec::new();

    while i < n {
        let ch = chars[i];
        match ch {
            ' ' | '\t' | '\x0c' | '\r' => {
                i += 1;
            }
            '\\' => {
                // Explicit line continuation: `\` followed by `\r\n` or `\n`.
                if chars.get(i + 1) == Some(&'\n') {
                    i += 2;
                } else if chars.get(i + 1) == Some(&'\r') && chars.get(i + 2) == Some(&'\n') {
                    i += 3;
                } else {
                    tokens.push(Token::Other);
                    i += 1;
                }
            }
            '#' => {
                while i < n && chars[i] != '\n' {
                    i += 1;
                }
            }
            '\n' => {
                if depth == 0 && !matches!(tokens.last(), None | Some(Token::Newline)) {
                    tokens.push(Token::Newline);
                }
                i += 1;
            }
            '.' => {
                tokens.push(Token::Dot);
                i += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            '(' => {
                depth += 1;
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                tokens.push(Token::RParen);
                i += 1;
            }
            '[' => {
                depth += 1;
                tokens.push(Token::LBracket);
                i += 1;
            }
            ']' => {
                depth = depth.saturating_sub(1);
                tokens.push(Token::RBracket);
                i += 1;
            }
            '{' => {
                depth += 1;
                tokens.push(Token::LBrace);
                i += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                tokens.push(Token::RBrace);
                i += 1;
            }
            '=' => {
                // `==` is an operator, not assignment `=`.
                if chars.get(i + 1) == Some(&'=') {
                    tokens.push(Token::Other);
                    i += 2;
                } else {
                    tokens.push(Token::Eq);
                    i += 1;
                }
            }
            ';' => {
                tokens.push(Token::Semicolon);
                i += 1;
            }
            ':' => {
                tokens.push(Token::Colon);
                i += 1;
            }
            '*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            '"' | '\'' => {
                let (tok, next) = read_string(&chars, i, false, false);
                tokens.push(tok);
                i = next;
            }
            c if is_ident_start(c) => {
                // Check for a string prefix (`r`, `f`, `b`, `u`, `rf`, `fr`, `rb`, `br`).
                if let Some((prefix_len, is_raw, is_fstring)) = match_string_prefix(&chars, i) {
                    let (tok, next) = read_string(&chars, i + prefix_len, is_raw, is_fstring);
                    tokens.push(tok);
                    i = next;
                } else {
                    let start = i;
                    i += 1;
                    while i < n && is_ident_continue(chars[i]) {
                        i += 1;
                    }
                    let word: String = chars[start..i].iter().collect();
                    tokens.push(Token::Ident(word));
                }
            }
            _ => {
                tokens.push(Token::Other);
                i += 1;
            }
        }
    }

    tokens
}

fn match_string_prefix(chars: &[char], i: usize) -> Option<(usize, bool, bool)> {
    let c0 = chars.get(i)?.to_ascii_lowercase();
    let c1 = chars.get(i + 1).copied();
    let c2 = chars.get(i + 2).copied();

    if matches!(c1, Some('"' | '\'')) && matches!(c0, 'r' | 'u' | 'b' | 'f') {
        return Some((1, c0 == 'r', c0 == 'f'));
    }
    if let Some(c1) = c1 {
        let c1_low = c1.to_ascii_lowercase();
        let valid_pair = matches!(
            (c0, c1_low),
            ('r', 'b') | ('b', 'r') | ('r', 'f') | ('f', 'r')
        );
        if valid_pair && matches!(c2, Some('"' | '\'')) {
            return Some((2, true, c0 == 'f' || c1_low == 'f'));
        }
    }
    None
}

fn read_string(chars: &[char], start: usize, is_raw: bool, is_fstring: bool) -> (Token, usize) {
    let n = chars.len();
    let quote = chars[start];
    let triple = chars.get(start + 1) == Some(&quote) && chars.get(start + 2) == Some(&quote);
    let mut i = start + if triple { 3 } else { 1 };
    let mut content = String::new();
    let mut escaped = false;

    while i < n {
        let ch = chars[i];
        if escaped {
            if is_raw {
                content.push('\\');
                content.push(ch);
            } else {
                content.push(ch);
            }
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if triple {
            if ch == quote && chars.get(i + 1) == Some(&quote) && chars.get(i + 2) == Some(&quote) {
                i += 3;
                break;
            }
        } else if ch == quote {
            i += 1;
            break;
        } else if ch == '\n' {
            // Unterminated single-line string; stop at newline.
            break;
        }
        content.push(ch);
        i += 1;
    }

    if is_fstring && content.contains('{') {
        (Token::DynamicString, i)
    } else {
        (Token::StringLit(content), i)
    }
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    is_ident_start(first) && chars.all(is_ident_continue)
}

fn looks_like_dotted_name(s: &str) -> bool {
    s.contains('.') && s.split('.').all(is_valid_ident)
}

// ============================================================================
// Small path & glob helpers
// ============================================================================

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent_dir(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

/// `dir` and every directory above it, nearest first, ending with `""`.
fn ancestor_dirs(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = dir.trim_matches('/').to_string();
    loop {
        out.push(current.clone());
        if current.is_empty() {
            break;
        }
        current = parent_dir(&current).to_string();
    }
    out
}

fn join_rel(dir: &str, child: &str) -> String {
    if dir.is_empty() {
        child.to_string()
    } else if child.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{child}")
    }
}

fn dir_depth(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.split('/').count()
    }
}

fn is_ancestor_dir(ancestor: &str, candidate: &str) -> bool {
    ancestor.is_empty()
        || candidate
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn is_python_file(path: &str) -> bool {
    path.ends_with(".py") || path.ends_with(".pyi")
}

fn project_fs_dir(root: &Path, project_dir: &str) -> std::path::PathBuf {
    if project_dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(project_dir)
    }
}

fn read_file_lossy(root: &Path, rel_path: &str) -> Option<String> {
    let bytes = fs::read(root.join(rel_path)).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Matches a filename against a simple pytest-style glob (`*` and `?`).
fn simple_glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    glob_slice(&pat, &txt)
}

fn glob_slice(pat: &[char], txt: &[char]) -> bool {
    match pat.first() {
        None => txt.is_empty(),
        Some('*') => (0..=txt.len()).any(|split| glob_slice(&pat[1..], &txt[split..])),
        Some('?') => !txt.is_empty() && glob_slice(&pat[1..], &txt[1..]),
        Some(expected) => txt.first() == Some(expected) && glob_slice(&pat[1..], &txt[1..]),
    }
}
