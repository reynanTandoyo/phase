//! JS/TS import graph for test selection (T-183).
//!
//! Finds the JavaScript and TypeScript projects of a checkout and, for every
//! test file, the files it can reach, without running Node.
//!
//! - **Projects**: every `package.json` outside `node_modules` is a project
//!   whose directory owns the files below it up to the next nested
//!   `package.json`. A workspace root (`workspaces` in `package.json` or a
//!   `pnpm-workspace.yaml`) is a project like any other; its packages are
//!   found by name (every `package.json` of the repository is a candidate),
//!   so the workspace globs never need to be expanded. Projects without test
//!   files are left out.
//! - **Test files**: `*.test.*` and `*.spec.*` with a JS/TS extension and
//!   every JS/TS file under a `__tests__/` directory. A unit is one test
//!   file, id `js:<path>`, run spec `kind = "file"` with the path relative to
//!   the project directory in `target`.
//! - **Files for Node's own runner** (T-387): a test file that imports
//!   `node:test`, but not `vitest` or `@jest/globals`, gets `kind = "node"`
//!   ([`NODE_KIND`]). Unless a `js_runner` is configured, which gets every
//!   file, such a file is no reason to ask Vitest or Jest for its test files.
//! - **Other test files** (DEC-081): a project may name its test files in its
//!   own way (`test.include`, `testMatch`), and its config is code, so only
//!   Vitest or Jest knows them. `phase test-changed` asks the projects of
//!   [`StackGraph::list_requests`]; each file of the last answer that has no
//!   unit yet gets one like the others. It belongs to the nearest project whose
//!   runner listed it, because only that runner is known to run it. A file that
//!   phase finds by its name keeps its unit whatever the runner says.
//! - **Parser**: a small lexer skips comments, strings, template text and
//!   regular expressions, then finds static `import`/`export ... from`,
//!   side-effect `import 'x'`, `require('x')`, `require.resolve('x')`,
//!   `import('x')`, `import.meta.resolve('x')`, `vi.mock`/`jest.mock` and
//!   their relatives, `import.meta.glob(...)`, `new URL('x',
//!   import.meta.url)` and `/// <reference path>`. A non-literal argument to
//!   any of them, or `require` used as a value, makes the unit
//!   [`Deps::Global`]. `.vue`, `.svelte` and `.astro` files are parsed
//!   through their script blocks.
//! - **Resolution**: relative specifiers try the exact file, every resolve
//!   extension, `/index.*` and a nested `package.json`; a `.js` specifier
//!   also tries `.ts`/`.tsx` (and `.mjs`/`.cjs`/`.jsx` their TypeScript
//!   twins). Every candidate that exists counts, so a resolver that prefers
//!   another order still finds a file in the set. Bare specifiers go through
//!   `tsconfig.json`/`jsconfig.json` `baseUrl` and `paths` (every config of
//!   the importing file's directory and its parents, with `extends`),
//!   `package.json` `imports` (`#alias`), and workspace or `file:`/`link:`
//!   package names (their `exports`/`main`/`module`/`types` targets, or
//!   every file of the package when no target is in git, such as a built
//!   `dist/`). Node built-ins and names in the (dev, peer, optional)
//!   dependencies of the owning or an enclosing `package.json` are
//!   third-party. When a vite, vitest, jest or babel config defines aliases
//!   (`alias`, `moduleNameMapper`, `modulePaths`, `moduleDirectories`,
//!   `module-resolver`), any other bare specifier makes the unit Global.
//!   An unresolved relative specifier, `#alias` or glob makes it Global too.
//!   Asset imports (css, svg, json) are dependencies like any other file.
//!   A resolved module's `__mocks__/<name>.*` sibling, and
//!   `<project>/__mocks__/<package>.*` for a third-party package, count as
//!   dependencies because jest and vitest pick them up implicitly.
//! - **Global files** of a project: the `package.json`, lock files and
//!   workspace files of the project directory and every parent directory,
//!   every `tsconfig*.json`/`jsconfig*.json` there and in the project (with
//!   their `extends` chains), every vite/vitest/jest/babel/swc config (and
//!   svelte, astro, next, nuxt, postcss and tailwind config) of the project
//!   or a parent project with the files it imports, the setup files
//!   those configs name (setup files, global setup, environments,
//!   transforms, serializers, babel plugins and presets) with the files they
//!   reach, and every `*.d.ts` of the project. A setup entry that is not a
//!   literal path makes every unit of the project Global.
//! - **Toolchain**: `node --version`.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::error::PhaseError;
use crate::select::files::FileUniverse;
use crate::select::store::listed_files;
use crate::select::{
    Deps, ListRequest, Project, RunSpec, Stack, StackGraph, TestUnit, id_path, in_dir, jsonc,
};

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Extensions (without the dot) of JS/TS source files that can be tests.
pub const JS_EXTENSIONS: [&str; 8] = ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"];

/// Component files whose `<script>` blocks hold imports.
const COMPONENT_EXTENSIONS: [&str; 3] = ["vue", "svelte", "astro"];

/// Suffixes tried after an extension-less specifier, and after `/index`.
const RESOLVE_SUFFIXES: [&str; 15] = [
    ".ts", ".tsx", ".d.ts", ".mts", ".d.mts", ".cts", ".d.cts", ".js", ".jsx", ".mjs", ".cjs",
    ".json", ".node", ".vue", ".svelte",
];

/// A JS specifier extension and the TypeScript files it may stand for.
const TS_TWINS: [(&str, &[&str]); 4] = [
    (".js", &[".ts", ".tsx", ".d.ts"]),
    (".jsx", &[".tsx"]),
    (".mjs", &[".mts", ".d.mts"]),
    (".cjs", &[".cts", ".d.cts"]),
];

/// Files of a project directory or one of its parents that every unit
/// depends on.
const ROOT_FILES: [&str; 16] = [
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "yarn.lock",
    "bun.lockb",
    "bun.lock",
    ".yarnrc.yml",
    ".yarnrc",
    ".npmrc",
    ".pnpmfile.cjs",
    "bunfig.toml",
    ".nvmrc",
    ".node-version",
    "deno.json",
];

/// File name prefixes of test tool configs, and of framework configs that
/// the test tools read (SvelteKit aliases, `next/jest`, CSS processing).
const CONFIG_PREFIXES: [&str; 14] = [
    "vite.config.",
    "vitest.config.",
    "vitest.workspace.",
    "vitest.projects.",
    "jest.config.",
    "babel.config.",
    ".babelrc.",
    "svelte.config.",
    "astro.config.",
    "next.config.",
    "nuxt.config.",
    "postcss.config.",
    "tailwind.config.",
    "jest.preset.",
];

/// Exact file names of test tool configs.
const CONFIG_NAMES: [&str; 3] = [".babelrc", ".swcrc", "jest.config"];

/// The test runners that can list their test files, as `package.json` names
/// them.
const RUNNERS: [&str; 2] = ["vitest", "jest"];

/// The [`RunSpec::kind`] of a test file for Node's own test runner.
pub const NODE_KIND: &str = "node";

/// The module of Node's own test runner.
const NODE_TEST_MODULE: &str = "node:test";

/// The modules by which a test file belongs to one of the [`RUNNERS`].
const RUNNER_MODULES: [&str; 2] = ["vitest", "@jest/globals"];

/// The Vitest option that makes sources with tests inside them test files, and
/// the text by which Vitest knows such a source.
const IN_SOURCE_OPTION: &str = "includeSource";
const IN_SOURCE_MARK: &str = "import.meta.vitest";

/// Words in a config file that mean it may map specifiers to files.
const ALIAS_WORDS: [&str; 5] = [
    "alias",
    "moduleNameMapper",
    "modulePaths",
    "moduleDirectories",
    "module-resolver",
];

/// Words in a `package.json` that mean its `jest` or `babel` key maps
/// specifiers to files.
const PACKAGE_ALIAS_WORDS: [&str; 4] = [
    "moduleNameMapper",
    "modulePaths",
    "moduleDirectories",
    "module-resolver",
];

/// Config keys whose values name files that run with every test.
const SETUP_KEYS: [&str; 13] = [
    "setupFiles",
    "setupFilesAfterEnv",
    "globalSetup",
    "globalTeardown",
    "snapshotSerializers",
    "testEnvironment",
    "testSequencer",
    "transform",
    "resolver",
    "preset",
    "dependencyExtractor",
    "snapshotResolver",
    "environmentMatchGlobs",
];

/// The [`SETUP_KEYS`] that are unambiguous enough to look for in vite and
/// vitest configs and in any file a config imports; jest configs (and the
/// `jest` key of `package.json`) are read for all of them.
const STRICT_SETUP_KEYS: [&str; 7] = [
    "setupFiles",
    "setupFilesAfterEnv",
    "globalSetup",
    "globalTeardown",
    "snapshotSerializers",
    "testEnvironment",
    "testSequencer",
];

/// Babel config keys whose values may name local plugin files.
const BABEL_KEYS: [&str; 2] = ["plugins", "presets"];

/// Identifiers allowed inside a setup value that still counts as literal.
const CONFIG_VALUE_IDENTS: [&str; 22] = [
    "path",
    "resolve",
    "join",
    "__dirname",
    "__filename",
    "dirname",
    "process",
    "cwd",
    "new",
    "URL",
    "import",
    "meta",
    "url",
    "fileURLToPath",
    "require",
    "true",
    "false",
    "null",
    "undefined",
    "as",
    "const",
    "pathname",
];

/// Methods of `vi` and `jest` whose first argument is a module specifier.
const MOCK_METHODS: [&str; 15] = [
    "mock",
    "doMock",
    "unmock",
    "doUnmock",
    "requireActual",
    "requireMock",
    "importActual",
    "importMock",
    "unstable_mockModule",
    "setMock",
    "createMockFromModule",
    "genMockFromModule",
    "dontMock",
    "deepUnmock",
    "mocked",
];

/// Node built-in modules (also reachable with the `node:` scheme).
const NODE_BUILTINS: [&str; 45] = [
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "domain",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "inspector",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "repl",
    "stream",
    "string_decoder",
    "sys",
    "timers",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
    "bun",
    "sea",
    "sqlite",
];

/// Keywords after which a `/` starts a regular expression.
const REGEX_KEYWORDS: [&str; 16] = [
    "return",
    "typeof",
    "instanceof",
    "in",
    "of",
    "new",
    "delete",
    "void",
    "throw",
    "case",
    "do",
    "else",
    "yield",
    "await",
    "extends",
    "default",
];

/// The toolchain line when `node` cannot be run.
pub const NODE_UNAVAILABLE: &str = "node (not found)";

/// The JS/TS [`StackGraph`].
#[derive(Debug, Clone, Default)]
pub struct JsGraph {
    toolchain: OnceLock<String>,
    js_runner: Option<String>,
}

impl JsGraph {
    /// A graph that asks `node --version` for the toolchain line.
    pub fn new() -> Self {
        Self::default()
    }

    /// A graph with a fixed toolchain line, for tests and callers that
    /// already know it.
    pub fn with_toolchain(toolchain: impl Into<String>) -> Self {
        Self {
            toolchain: OnceLock::from(toolchain.into()),
            js_runner: None,
        }
    }

    /// Sets the configured `[test_select] js_runner`: another runner may list
    /// other test files.
    #[must_use]
    pub fn with_runner(mut self, js_runner: Option<String>) -> Self {
        self.js_runner = js_runner;
        self
    }

    fn has_js_runner(&self) -> bool {
        self.js_runner
            .as_deref()
            .is_some_and(|command| !command.trim().is_empty())
    }

    fn toolchain(&self, root: &Path) -> &str {
        self.toolchain.get_or_init(|| node_version(root))
    }
}

impl StackGraph for JsGraph {
    fn discover(&self, universe: &FileUniverse, root: &Path) -> Result<Vec<Project>, PhaseError> {
        let read = |path: &str| read_text(root, path);
        let mut graph = Graph::new(universe, &read);
        let asked = graph.runner_dirs(self.has_js_runner());
        let mut lists = if asked.is_empty() {
            BTreeMap::new()
        } else {
            listed_files(root, Stack::Js)
        };
        lists.retain(|dir, _| asked.contains(dir));
        let mut projects = graph.projects(universe, &lists);
        if !projects.is_empty() {
            let line = self.toolchain(root);
            for project in &mut projects {
                project.toolchain = line.to_string();
            }
        }
        Ok(projects)
    }

    fn list_requests(
        &self,
        universe: &FileUniverse,
        root: &Path,
    ) -> Result<Vec<ListRequest>, PhaseError> {
        let read = |path: &str| read_text(root, path);
        let mut graph = Graph::new(universe, &read);
        let dirs = graph.runner_dirs(self.has_js_runner());
        if dirs.is_empty() {
            return Ok(Vec::new());
        }
        let runner = self.js_runner.as_deref().unwrap_or_default();
        let toolchain = format!("{}\nrunner {}", self.toolchain(root), runner.trim());
        Ok(dirs
            .into_iter()
            .map(|dir| ListRequest {
                inputs: graph.list_inputs(universe, &dir),
                document_patterns: Vec::new(),
                toolchain: toolchain.clone(),
                dir,
            })
            .collect())
    }
}

/// Every JS/TS project of `universe` with a unit for each test file that phase
/// knows by its name, reading file contents through `read`
/// (repository-relative path -> text, `None` when the file cannot be read).
/// The toolchain line of each project is left empty; the [`StackGraph`]
/// implementation fills it in and adds the files that the runners listed.
pub fn discover_with(
    universe: &FileUniverse,
    read: &dyn Fn(&str) -> Option<String>,
) -> Vec<Project> {
    Graph::new(universe, read).projects(universe, &BTreeMap::new())
}

/// True when `path` is a JS/TS test file: `*.test.<ext>` or `*.spec.<ext>`,
/// or any JS/TS file under a `__tests__/` directory, never under
/// `node_modules` and never a `.d.ts` declaration file.
pub fn is_test_file(path: &str) -> bool {
    let path = path.replace('\\', "/");
    let segments: Vec<&str> = path.split('/').collect();
    if segments.contains(&"node_modules") {
        return false;
    }
    let Some(name) = segments.last() else {
        return false;
    };
    // vitest and jest skip dot-files such as `.test.ts` by default.
    if name.starts_with('.') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let Some((stem, ext)) = lower.rsplit_once('.') else {
        return false;
    };
    if !JS_EXTENSIONS.contains(&ext) || stem.is_empty() || stem.ends_with(".d") {
        return false;
    }
    stem.ends_with(".test")
        || stem.ends_with(".spec")
        || segments[..segments.len() - 1].contains(&"__tests__")
}

/// The output of `node --version` run in `root`, as `node v22.1.0`, or
/// [`NODE_UNAVAILABLE`].
pub fn node_version(root: &Path) -> String {
    let mut command = Command::new("node");
    command
        .arg("--version")
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match command.output() {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map_or_else(
                || NODE_UNAVAILABLE.to_string(),
                |line| format!("node {line}"),
            ),
        _ => NODE_UNAVAILABLE.to_string(),
    }
}

fn read_text(root: &Path, path: &str) -> Option<String> {
    let bytes = fs::read(root.join(path)).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

/// What [`parse_source`] found in one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedSource {
    /// Module specifiers with a literal argument, in source order without
    /// duplicates. A `new URL('x', import.meta.url)` file is written as a
    /// relative specifier (`./x`).
    pub specifiers: Vec<String>,
    /// `import.meta.glob` patterns, in source order.
    pub globs: Vec<String>,
    /// `/// <reference path="...">` paths (relative to the file).
    pub references: Vec<String>,
    /// True when an import, require, mock or glob has a non-literal
    /// argument, or `require` is used as a value: the file can reach any
    /// file.
    pub dynamic: bool,
}

impl ParsedSource {
    fn add_specifier(&mut self, spec: String) {
        if !self.specifiers.contains(&spec) {
            self.specifiers.push(spec);
        }
    }
}

/// One token of the lexer. Comments and whitespace produce none.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Ident(String),
    /// A quoted string with its (unescaped) contents.
    Str(String),
    /// A template literal: its text when it has no `${}`, else `None`.
    Tpl(Option<String>),
    Punct(char),
    /// A number or a regular expression.
    Other,
}

/// Finds the module specifiers of JS/TS source text.
pub fn parse_source(source: &str) -> ParsedSource {
    let (toks, references) = lex(source);
    let mut parsed = ParsedSource {
        references,
        ..ParsedSource::default()
    };
    for i in 0..toks.len() {
        let Tok::Ident(word) = &toks[i] else {
            continue;
        };
        let after_dot = i > 0 && is_punct(&toks, i - 1, '.');
        match word.as_str() {
            "from" if !after_dot => {
                if let Some(Tok::Str(spec)) = toks.get(i + 1) {
                    parsed.add_specifier(spec.clone());
                }
            }
            "import" if !after_dot => parse_import(&toks, i, &mut parsed),
            "require" => parse_require(&toks, i, after_dot, &mut parsed),
            "vi" | "jest" if !after_dot => parse_mock(&toks, i, &mut parsed),
            "createRequire" if !after_dot => {
                // `const require = createRequire(...)` keeps the usual
                // `require(...)` calls visible; any other name hides them.
                let assigned_to_require =
                    i >= 2 && is_punct(&toks, i - 1, '=') && is_ident(&toks, i - 2, "require");
                if is_punct(&toks, i + 1, '(') && !assigned_to_require {
                    parsed.dynamic = true;
                }
            }
            "URL" if i > 0 && is_ident(&toks, i - 1, "new") => parse_url(&toks, i, &mut parsed),
            _ => {}
        }
    }
    parsed
}

fn parse_import(toks: &[Tok], i: usize, parsed: &mut ParsedSource) {
    match toks.get(i + 1) {
        Some(Tok::Str(spec)) => parsed.add_specifier(spec.clone()),
        Some(Tok::Punct('(')) => match literal_arg(toks, i + 1) {
            Some(spec) => parsed.add_specifier(spec),
            None => parsed.dynamic = true,
        },
        Some(Tok::Punct('.')) if is_ident(toks, i + 2, "meta") && is_punct(toks, i + 3, '.') => {
            match toks.get(i + 4) {
                Some(Tok::Ident(name))
                    if (name == "glob" || name == "globEager") && is_punct(toks, i + 5, '(') =>
                {
                    match glob_args(toks, i + 5) {
                        Some(patterns) => parsed.globs.extend(patterns),
                        None => parsed.dynamic = true,
                    }
                }
                Some(Tok::Ident(name)) if name == "resolve" && is_punct(toks, i + 5, '(') => {
                    match literal_arg(toks, i + 5) {
                        Some(spec) => parsed.add_specifier(spec),
                        None => parsed.dynamic = true,
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

fn parse_require(toks: &[Tok], i: usize, after_dot: bool, parsed: &mut ParsedSource) {
    if after_dot {
        // `module.require('x')` is a require; other members are not.
        if !(i >= 2 && is_ident(toks, i - 2, "module") && is_punct(toks, i + 1, '(')) {
            return;
        }
    }
    let prev = i.checked_sub(1).and_then(|p| toks.get(p));
    if let Some(Tok::Ident(word)) = prev
        && matches!(
            word.as_str(),
            "typeof" | "function" | "const" | "let" | "var" | "declare"
        )
    {
        return;
    }
    match toks.get(i + 1) {
        Some(Tok::Punct('(')) => match literal_arg(toks, i + 1) {
            Some(spec) => parsed.add_specifier(spec),
            None => parsed.dynamic = true,
        },
        Some(Tok::Punct('.')) => match toks.get(i + 2) {
            Some(Tok::Ident(member)) if member == "resolve" && is_punct(toks, i + 3, '(') => {
                match literal_arg(toks, i + 3) {
                    Some(spec) => parsed.add_specifier(spec),
                    None => parsed.dynamic = true,
                }
            }
            Some(Tok::Ident(member)) if member == "context" => parsed.dynamic = true,
            _ => {}
        },
        // An object key (`require: ...`) or an optional member in a type.
        Some(Tok::Punct(':')) | Some(Tok::Punct('?')) => {}
        // `require` passed around as a value can load anything.
        _ => parsed.dynamic = true,
    }
}

fn parse_mock(toks: &[Tok], i: usize, parsed: &mut ParsedSource) {
    if !is_punct(toks, i + 1, '.') {
        return;
    }
    let Some(Tok::Ident(method)) = toks.get(i + 2) else {
        return;
    };
    if !MOCK_METHODS.contains(&method.as_str()) || !is_punct(toks, i + 3, '(') {
        return;
    }
    if method == "mocked" {
        // `vi.mocked(fn)` takes a value, not a specifier.
        return;
    }
    // `vi.mock(import('./x'), ...)`: the import itself is found separately.
    if is_ident(toks, i + 4, "import") && is_punct(toks, i + 5, '(') {
        return;
    }
    match literal_arg(toks, i + 3) {
        Some(spec) => parsed.add_specifier(spec),
        None => parsed.dynamic = true,
    }
}

/// `new URL('x', import.meta.url)`: a file next to the module.
fn parse_url(toks: &[Tok], i: usize, parsed: &mut ParsedSource) {
    if !is_punct(toks, i + 1, '(') {
        return;
    }
    let spec = match toks.get(i + 2) {
        Some(Tok::Str(spec)) | Some(Tok::Tpl(Some(spec))) => spec.clone(),
        _ => return,
    };
    let module_url = is_punct(toks, i + 3, ',')
        && is_ident(toks, i + 4, "import")
        && is_punct(toks, i + 5, '.')
        && is_ident(toks, i + 6, "meta")
        && is_punct(toks, i + 7, '.')
        && is_ident(toks, i + 8, "url");
    if !module_url || has_scheme(&spec) {
        return;
    }
    if spec.starts_with('.') || spec.starts_with('/') {
        parsed.add_specifier(spec);
    } else {
        parsed.add_specifier(format!("./{spec}"));
    }
}

/// The literal first argument of the call whose `(` is at `open`: a string
/// or a template without substitutions, followed by `)` or `,`.
fn literal_arg(toks: &[Tok], open: usize) -> Option<String> {
    let spec = match toks.get(open + 1)? {
        Tok::Str(spec) | Tok::Tpl(Some(spec)) => spec.clone(),
        _ => return None,
    };
    (is_punct(toks, open + 2, ')') || is_punct(toks, open + 2, ',')).then_some(spec)
}

/// The literal pattern argument of `import.meta.glob(` at `open`: one
/// string or an array of strings.
fn glob_args(toks: &[Tok], open: usize) -> Option<Vec<String>> {
    match toks.get(open + 1)? {
        Tok::Str(pattern) | Tok::Tpl(Some(pattern)) => (is_punct(toks, open + 2, ')')
            || is_punct(toks, open + 2, ','))
        .then(|| vec![pattern.clone()]),
        Tok::Punct('[') => {
            let mut patterns = Vec::new();
            let mut k = open + 2;
            loop {
                match toks.get(k)? {
                    Tok::Str(pattern) | Tok::Tpl(Some(pattern)) => patterns.push(pattern.clone()),
                    Tok::Punct(',') => {}
                    Tok::Punct(']') => break,
                    _ => return None,
                }
                k += 1;
            }
            (is_punct(toks, k + 1, ')') || is_punct(toks, k + 1, ',')).then_some(patterns)
        }
        _ => None,
    }
}

fn is_punct(toks: &[Tok], i: usize, ch: char) -> bool {
    matches!(toks.get(i), Some(Tok::Punct(c)) if *c == ch)
}

fn is_ident(toks: &[Tok], i: usize, word: &str) -> bool {
    matches!(toks.get(i), Some(Tok::Ident(w)) if w == word)
}

/// Splits source text into tokens and collects `/// <reference path>`
/// paths. Strings that run into a line break end there, so a stray quote
/// (an apostrophe in JSX text) costs at most the rest of its line.
fn lex(source: &str) -> (Vec<Tok>, Vec<String>) {
    let chars: Vec<char> = source.chars().collect();
    let n = chars.len();
    let mut toks: Vec<Tok> = Vec::new();
    let mut references = Vec::new();
    let mut depth = 0usize;
    let mut templates: Vec<usize> = Vec::new();
    let mut i = 0;
    if chars.first() == Some(&'#') && chars.get(1) == Some(&'!') {
        while i < n && chars[i] != '\n' {
            i += 1;
        }
    }
    while i < n {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            let start = i;
            while i < n && chars[i] != '\n' && chars[i] != '\r' {
                i += 1;
            }
            let line: String = chars[start..i].iter().collect();
            if let Some(path) = reference_path(&line) {
                references.push(path);
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < n && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(n);
            continue;
        }
        if ch == '\'' || ch == '"' {
            let (text, end) = scan_string(&chars, i, ch);
            toks.push(Tok::Str(text));
            i = end;
            continue;
        }
        if ch == '`' {
            let (text, end, substitution) = scan_template(&chars, i + 1);
            if substitution {
                toks.push(Tok::Tpl(None));
                templates.push(depth);
            } else {
                toks.push(Tok::Tpl(Some(text)));
            }
            i = end;
            continue;
        }
        if ch == '}' && templates.last() == Some(&depth) {
            templates.pop();
            let (_, end, substitution) = scan_template(&chars, i + 1);
            if substitution {
                templates.push(depth);
            }
            i = end;
            continue;
        }
        if ch == '{' {
            depth += 1;
            toks.push(Tok::Punct('{'));
            i += 1;
            continue;
        }
        if ch == '}' {
            depth = depth.saturating_sub(1);
            toks.push(Tok::Punct('}'));
            i += 1;
            continue;
        }
        if ch == '/' {
            if regex_allowed(toks.last()) {
                i = scan_regex(&chars, i);
                toks.push(Tok::Other);
            } else {
                toks.push(Tok::Punct('/'));
                i += 1;
            }
            continue;
        }
        if is_ident_start(ch) {
            let start = i;
            while i < n && is_ident_part(chars[i]) {
                i += 1;
            }
            toks.push(Tok::Ident(chars[start..i].iter().collect()));
            continue;
        }
        if ch.is_ascii_digit() {
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            toks.push(Tok::Other);
            continue;
        }
        toks.push(Tok::Punct(ch));
        i += 1;
    }
    (toks, references)
}

fn is_ident_start(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_' || ch == '$'
}

fn is_ident_part(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

/// True when a `/` after `prev` starts a regular expression.
fn regex_allowed(prev: Option<&Tok>) -> bool {
    match prev {
        None => true,
        // `)`, `]` and `}` end an expression; after `<` a `/` is a JSX
        // closing tag.
        Some(Tok::Punct(c)) => !matches!(c, ')' | ']' | '}' | '<'),
        Some(Tok::Ident(word)) => REGEX_KEYWORDS.contains(&word.as_str()),
        Some(Tok::Str(_)) | Some(Tok::Tpl(_)) | Some(Tok::Other) => false,
    }
}

/// Scans a quoted string starting at `start`; returns its contents and the
/// index after it. An unescaped line break ends it.
fn scan_string(chars: &[char], start: usize, quote: char) -> (String, usize) {
    let mut text = String::new();
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                match chars.get(i + 1) {
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    Some('\r') | Some('\n') => {}
                    Some(other) => text.push(*other),
                    None => {}
                }
                // A `\` + CRLF continuation skips both characters.
                if chars.get(i + 1) == Some(&'\r') && chars.get(i + 2) == Some(&'\n') {
                    i += 1;
                }
                i += 2;
            }
            '\n' | '\r' => return (text, i),
            c if c == quote => return (text, i + 1),
            c => {
                text.push(c);
                i += 1;
            }
        }
    }
    (text, chars.len())
}

/// Scans template text from `start` (just after a backtick or the `}` of a
/// substitution) to the closing backtick or the next `${`. Returns the text,
/// the index after the stop and whether it stopped at a `${`.
fn scan_template(chars: &[char], start: usize) -> (String, usize, bool) {
    let mut text = String::new();
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                if let Some(next) = chars.get(i + 1) {
                    text.push(*next);
                }
                i += 2;
            }
            '`' => return (text, i + 1, false),
            '$' if chars.get(i + 1) == Some(&'{') => return (text, i + 2, true),
            c => {
                text.push(c);
                i += 1;
            }
        }
    }
    (text, chars.len(), false)
}

/// Scans a regular expression literal from its opening `/`; returns the
/// index after its flags. A line break ends it.
fn scan_regex(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    let mut in_class = false;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '\n' | '\r' => return i,
            '[' => {
                in_class = true;
                i += 1;
            }
            ']' => {
                in_class = false;
                i += 1;
            }
            '/' if !in_class => {
                i += 1;
                while i < chars.len() && is_ident_part(chars[i]) {
                    i += 1;
                }
                return i;
            }
            _ => i += 1,
        }
    }
    chars.len()
}

/// The `path` of a `/// <reference path="..." />` comment line.
fn reference_path(line: &str) -> Option<String> {
    let rest = line.strip_prefix("///")?.trim_start();
    let rest = rest.strip_prefix("<reference")?;
    let at = rest.find("path")?;
    let after = rest[at + 4..].trim_start().strip_prefix('=')?.trim_start();
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let body = &after[1..];
    let end = body.find(quote)?;
    Some(body[..end].to_string())
}

/// The `<script>` blocks of a component file (and an Astro frontmatter),
/// joined by line breaks.
fn component_scripts(text: &str, ext: &str) -> String {
    let mut out = String::new();
    if ext == "astro" {
        let trimmed = text.trim_start();
        if let Some(rest) = trimmed.strip_prefix("---")
            && let Some(end) = rest.find("\n---")
        {
            out.push_str(&rest[..end]);
            out.push('\n');
        }
    }
    let lower = text.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(found) = lower[pos..].find("<script") {
        let tag = pos + found;
        let Some(close) = lower[tag..].find('>') else {
            break;
        };
        let body = tag + close + 1;
        let end = lower[body..]
            .find("</script")
            .map_or(text.len(), |at| body + at);
        out.push_str(&text[body..end]);
        out.push('\n');
        pos = end;
    }
    out
}

// ---------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------

/// The files one file leads to, and whether it can reach any file.
#[derive(Debug, Clone, Default)]
struct Edges {
    files: Vec<String>,
    global: bool,
}

impl Edges {
    fn none() -> Self {
        Self::default()
    }

    fn global() -> Self {
        Self {
            files: Vec::new(),
            global: true,
        }
    }

    fn merge(&mut self, other: Edges) {
        self.files.extend(other.files);
        self.global |= other.global;
    }
}

/// One `package.json`.
#[derive(Debug, Clone)]
struct Package {
    /// The parsed file, `None` when it is not valid JSON.
    json: Option<Value>,
    /// The raw text, empty when it could not be read.
    text: String,
    /// Names in dependencies, devDependencies, peerDependencies and
    /// optionalDependencies.
    deps: BTreeSet<String>,
    /// `file:`, `link:` and `portal:` dependencies: name -> directory.
    local: BTreeMap<String, String>,
}

impl Package {
    /// True when the package itself uses one of the [`RUNNERS`]: as a
    /// (development) dependency, or with a `jest` config in its manifest.
    fn names_runner(&self) -> bool {
        let Some(json) = &self.json else {
            return false;
        };
        json.get("jest").is_some()
            || ["dependencies", "devDependencies"]
                .iter()
                .filter_map(|key| json.get(key)?.as_object())
                .any(|deps| RUNNERS.iter().any(|runner| deps.contains_key(*runner)))
    }
}

/// `compilerOptions.paths`: pattern -> target patterns.
type PathMap = Vec<(String, Vec<String>)>;

/// The path mapping of one tsconfig with its `extends` chain applied.
#[derive(Debug, Clone, Default)]
struct TsConfig {
    /// The config file and every file it extends.
    files: Vec<String>,
    /// `baseUrl`, repository-relative.
    base_url: Option<String>,
    /// `paths` entries and the directory of the config that set them.
    paths: Option<(PathMap, String)>,
    /// True when the config or one it extends cannot be read or parsed.
    broken: bool,
}

struct Graph<'a> {
    read: &'a dyn Fn(&str) -> Option<String>,
    /// Every universe path outside `node_modules`.
    files: BTreeSet<String>,
    /// Directory -> the files directly in it.
    by_dir: BTreeMap<String, Vec<String>>,
    /// Directory -> its `package.json`.
    packages: BTreeMap<String, Package>,
    /// Package name -> directories of packages with that name.
    names: BTreeMap<String, Vec<String>>,
    /// Owning package directory (None: no package) -> its config files.
    configs: BTreeMap<Option<String>, Vec<String>>,
    texts: HashMap<String, Option<Rc<str>>>,
    tsconfigs: HashMap<String, Rc<TsConfig>>,
    dir_tsconfigs: HashMap<String, Rc<Vec<Rc<TsConfig>>>>,
    edges: HashMap<String, Rc<Edges>>,
    alias: HashMap<Option<String>, bool>,
}

impl<'a> Graph<'a> {
    fn new(universe: &FileUniverse, read: &'a dyn Fn(&str) -> Option<String>) -> Self {
        let files: BTreeSet<String> = universe
            .iter()
            .map(|(path, _)| path.to_string())
            .filter(|path| !path.split('/').any(|segment| segment == "node_modules"))
            .collect();
        let mut by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for path in &files {
            by_dir
                .entry(parent(path).to_string())
                .or_default()
                .push(path.clone());
        }
        let mut graph = Self {
            read,
            files,
            by_dir,
            packages: BTreeMap::new(),
            names: BTreeMap::new(),
            configs: BTreeMap::new(),
            texts: HashMap::new(),
            tsconfigs: HashMap::new(),
            dir_tsconfigs: HashMap::new(),
            edges: HashMap::new(),
            alias: HashMap::new(),
        };
        graph.load_packages();
        let config_files: Vec<String> = graph
            .files
            .iter()
            .filter(|path| is_config_name(file_name(path)))
            .cloned()
            .collect();
        for path in config_files {
            let owner = graph.owner_of(&path);
            graph.configs.entry(owner).or_default().push(path);
        }
        graph
    }

    fn load_packages(&mut self) {
        let manifests: Vec<String> = self
            .files
            .iter()
            .filter(|path| file_name(path) == "package.json")
            .cloned()
            .collect();
        for manifest in manifests {
            let dir = parent(&manifest).to_string();
            let text = self.text(&manifest).map(|t| t.to_string());
            let json = text.as_deref().and_then(|t| jsonc::parse(t).ok());
            let mut deps = BTreeSet::new();
            let mut local = BTreeMap::new();
            if let Some(json) = &json {
                for key in [
                    "dependencies",
                    "devDependencies",
                    "peerDependencies",
                    "optionalDependencies",
                ] {
                    let Some(Value::Object(map)) = json.get(key) else {
                        continue;
                    };
                    for (name, version) in map {
                        deps.insert(name.clone());
                        let Some(version) = version.as_str() else {
                            continue;
                        };
                        let target = ["file:", "link:", "portal:"]
                            .iter()
                            .find_map(|scheme| version.strip_prefix(scheme));
                        if let Some(target) = target
                            && let Some(target_dir) = join_rel(&dir, target)
                        {
                            local.insert(name.clone(), target_dir);
                        }
                    }
                }
                if let Some(name) = json.get("name").and_then(Value::as_str) {
                    self.names
                        .entry(name.to_string())
                        .or_default()
                        .push(dir.clone());
                }
            }
            self.packages.insert(
                dir,
                Package {
                    json,
                    text: text.unwrap_or_default(),
                    deps,
                    local,
                },
            );
        }
    }

    fn has(&self, path: &str) -> bool {
        self.files.contains(path)
    }

    fn text(&mut self, path: &str) -> Option<Rc<str>> {
        if let Some(cached) = self.texts.get(path) {
            return cached.clone();
        }
        let text: Option<Rc<str>> = (self.read)(path).map(Rc::from);
        self.texts.insert(path.to_string(), text.clone());
        text
    }

    /// The nearest directory at or above `path`'s directory with a
    /// `package.json`.
    fn owner_of(&self, path: &str) -> Option<String> {
        ancestors(parent(path))
            .into_iter()
            .find(|dir| self.packages.contains_key(dir))
    }

    /// `dir` (when it holds a package) and every package directory above it,
    /// nearest first.
    fn package_chain(&self, dir: Option<&str>) -> Vec<String> {
        let Some(dir) = dir else {
            return Vec::new();
        };
        ancestors(dir)
            .into_iter()
            .filter(|a| self.packages.contains_key(a))
            .collect()
    }

    /// The config files that apply to a file owned by `owner`: those of the
    /// owner, of every package above it and of no package.
    fn project_configs(&self, owner: Option<&str>) -> Vec<String> {
        let mut out = Vec::new();
        for dir in self.package_chain(owner) {
            if let Some(list) = self.configs.get(&Some(dir)) {
                out.extend(list.iter().cloned());
            }
        }
        if let Some(list) = self.configs.get(&None) {
            out.extend(list.iter().cloned());
        }
        out
    }

    /// True when a config that applies to `owner` may map specifiers.
    fn has_alias(&mut self, owner: Option<&str>) -> bool {
        let key = owner.map(str::to_string);
        if let Some(known) = self.alias.get(&key) {
            return *known;
        }
        let mut found = false;
        for config in self.project_configs(owner) {
            match self.text(&config) {
                Some(text) => {
                    if ALIAS_WORDS.iter().any(|word| text.contains(word)) {
                        found = true;
                    }
                }
                None => found = true,
            }
        }
        for dir in self.package_chain(owner) {
            if let Some(package) = self.packages.get(&dir)
                && PACKAGE_ALIAS_WORDS
                    .iter()
                    .any(|word| package.text.contains(word))
            {
                found = true;
            }
        }
        self.alias.insert(key, found);
        found
    }

    fn is_dependency(&self, owner: Option<&str>, name: &str) -> bool {
        self.package_chain(owner).iter().any(|dir| {
            self.packages
                .get(dir)
                .is_some_and(|package| package.deps.contains(name))
        })
    }

    /// Directories of in-repository packages named `name`: workspace
    /// packages and `file:`/`link:` dependencies.
    fn local_packages(&self, owner: Option<&str>, name: &str) -> Vec<String> {
        let mut dirs: Vec<String> = self.names.get(name).cloned().unwrap_or_default();
        for dir in self.package_chain(owner) {
            if let Some(target) = self
                .packages
                .get(&dir)
                .and_then(|package| package.local.get(name))
                && !dirs.contains(target)
            {
                dirs.push(target.clone());
            }
        }
        dirs
    }

    // -- the test files -----------------------------------------------------

    /// The test files that phase knows by their name, by owning project.
    fn named_tests(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut tests: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for path in &self.files {
            if is_test_file(path)
                && let Some(owner) = self.owner_of(path)
            {
                tests.entry(owner).or_default().insert(path.clone());
            }
        }
        tests
    }

    /// Every project with its units: one for each test file known by its name,
    /// and one for each other file in `lists` (project directory -> the files
    /// its runner listed) that is in `universe`.
    fn projects(
        &mut self,
        universe: &FileUniverse,
        lists: &BTreeMap<String, BTreeSet<String>>,
    ) -> Vec<Project> {
        let mut tests = self.named_tests();
        let known: BTreeSet<&String> = tests.values().flatten().collect();
        // Listed file -> the nearest project whose runner listed it.
        let mut listed: BTreeMap<&String, &String> = BTreeMap::new();
        for (dir, files) in lists {
            for file in files {
                if known.contains(file) || !universe.contains(file) {
                    continue;
                }
                let is_nearer = listed.get(file).is_none_or(|other| {
                    in_dir(file, dir) && (!in_dir(file, other) || dir.len() > other.len())
                });
                if is_nearer {
                    listed.insert(file, dir);
                }
            }
        }
        for (file, dir) in listed {
            tests.entry(dir.clone()).or_default().insert(file.clone());
        }
        tests
            .into_iter()
            .map(|(dir, files)| self.project(&dir, &files))
            .collect()
    }

    /// The projects whose runner is asked for its test files: those with a test
    /// file that phase knows by its name, and those that name Vitest or Jest in
    /// their `package.json` or have a config of one of them. A file for Node's
    /// own runner counts only with a configured `js_runner`.
    fn runner_dirs(&mut self, has_js_runner: bool) -> BTreeSet<String> {
        let mut dirs = BTreeSet::new();
        for (dir, tests) in self.named_tests() {
            if has_js_runner || tests.iter().any(|test| !self.is_node_test(test)) {
                dirs.insert(dir);
            }
        }
        for (dir, package) in &self.packages {
            if package.names_runner() {
                dirs.insert(dir.clone());
            }
        }
        for (owner, configs) in &self.configs {
            let Some(owner) = owner else {
                continue;
            };
            let has_config = configs.iter().map(|path| file_name(path)).any(|name| {
                name.starts_with("vitest.")
                    || name.starts_with("jest.")
                    || (name.starts_with("vite.") && self.is_dependency(Some(owner), "vitest"))
            });
            if has_config {
                dirs.insert(owner.clone());
            }
        }
        dirs
    }

    /// What the runner's answer for the project at `dir` depends on
    /// ([`ListRequest::inputs`]): the name of every file in it, and the content
    /// of the configs, manifests and lock files in it and above it with all
    /// they import.
    ///
    /// A config that may load any file makes the content of every source and
    /// JSON file of the project count. When a config names
    /// [`IN_SOURCE_OPTION`], a source with [`IN_SOURCE_MARK`] is a test file, so
    /// it counts which sources hold it.
    fn list_inputs(&mut self, universe: &FileUniverse, dir: &str) -> BTreeMap<String, String> {
        let owned: Vec<String> = self
            .files
            .iter()
            .filter(|path| in_dir(path, dir))
            .cloned()
            .collect();
        let configs: Vec<String> = self
            .files
            .iter()
            .filter(|path| in_dir(path, dir) || in_dir(dir, parent(path)))
            .filter(|path| shapes_test_list(file_name(path)) && !is_test_file(path))
            .cloned()
            .collect();
        let (mut contents, any_file) = self.closure(&configs);
        let has_in_source_tests = contents
            .iter()
            .any(|path| self.text_has(path, IN_SOURCE_OPTION));

        let mut inputs: BTreeMap<String, String> = BTreeMap::new();
        for path in owned {
            let ext = extension(&path);
            let is_js = JS_EXTENSIONS.contains(&ext.as_str());
            let is_source = is_js || COMPONENT_EXTENSIONS.contains(&ext.as_str());
            if any_file && (is_source || ext == "json") {
                contents.insert(path);
                continue;
            }
            let state = if has_in_source_tests && is_source && self.text_has(&path, IN_SOURCE_MARK)
            {
                "in-source"
            } else {
                ""
            };
            inputs.insert(path, state.to_string());
        }
        for path in contents {
            let blob = universe.blob(&path).unwrap_or_default().to_string();
            inputs.insert(path, blob);
        }
        inputs
    }

    /// True when the test file `path` is written for Node's own test runner.
    fn is_node_test(&mut self, path: &str) -> bool {
        let Some(text) = self.text(path) else {
            return false;
        };
        if !text.contains(NODE_TEST_MODULE) {
            return false;
        }
        let specifiers = parse_source(&text).specifiers;
        specifiers.iter().any(|spec| spec == NODE_TEST_MODULE)
            && !specifiers
                .iter()
                .any(|spec| RUNNER_MODULES.contains(&spec.as_str()))
    }

    /// True when `path` can be read and holds `word`.
    fn text_has(&mut self, path: &str, word: &str) -> bool {
        self.text(path).is_some_and(|text| text.contains(word))
    }

    // -- one project --------------------------------------------------------

    fn project(&mut self, dir: &str, tests: &BTreeSet<String>) -> Project {
        let (global_files, all_global) = self.project_globals(dir);
        let mut units = Vec::with_capacity(tests.len());
        for test in tests {
            let deps = if all_global {
                Deps::Global
            } else {
                let (files, global) = self.closure(std::slice::from_ref(test));
                if global {
                    Deps::Global
                } else {
                    Deps::Files(files)
                }
            };
            let kind = if self.is_node_test(test) {
                NODE_KIND
            } else {
                "file"
            };
            units.push(TestUnit {
                id: format!("js:{}", id_path(test)),
                stack: Stack::Js,
                project_dir: dir.to_string(),
                run: RunSpec {
                    kind: kind.to_string(),
                    package: String::new(),
                    target: relative_to(dir, test),
                    args: Vec::new(),
                },
                deps,
            });
        }
        Project {
            dir: dir.to_string(),
            stack: Stack::Js,
            units,
            global_files,
            toolchain: String::new(),
            left_out_targets: Vec::new(),
            workspace_features: Default::default(),
            workspace_features_unknown: None,
        }
    }

    /// The global files of the project at `dir`, and whether every unit of
    /// it must be Global.
    fn project_globals(&mut self, dir: &str) -> (BTreeSet<String>, bool) {
        let mut out = BTreeSet::new();
        let mut all_global = false;
        let mut tsconfig_files = Vec::new();
        for ancestor in ancestors(dir) {
            for name in ROOT_FILES {
                let path = join_path(&ancestor, name);
                if self.has(&path) {
                    out.insert(path);
                }
            }
            for path in self.by_dir.get(&ancestor).cloned().unwrap_or_default() {
                let name = file_name(&path);
                if is_tsconfig_name(name) {
                    tsconfig_files.push(path.clone());
                    out.insert(path);
                } else if is_config_name(name) {
                    out.insert(path);
                }
            }
        }
        if self
            .packages
            .get(dir)
            .is_some_and(|package| package.json.is_none())
        {
            all_global = true;
        }
        // Owned declaration files and nested tsconfigs.
        let owned: Vec<String> = self
            .files
            .iter()
            .filter(|path| in_dir(path, dir))
            .cloned()
            .collect();
        for path in owned {
            if self.owner_of(&path).as_deref() != Some(dir) {
                continue;
            }
            let name = file_name(&path);
            if is_tsconfig_name(name) {
                tsconfig_files.push(path.clone());
                out.insert(path);
            } else if is_declaration(name) {
                out.insert(path);
            }
        }
        for path in tsconfig_files {
            let config = self.tsconfig(&path);
            out.extend(config.files.iter().cloned());
        }
        // Configs, what they import and the setup files they name.
        let mut setup_roots = Vec::new();
        for config in self.project_configs(Some(dir)) {
            out.insert(config.clone());
            setup_roots.push(config);
        }
        let (config_closure, config_global) = self.closure(&setup_roots);
        all_global |= config_global;
        let mut setup_files = Vec::new();
        for file in &config_closure {
            match self.setup_paths(file, dir) {
                Some(paths) => setup_files.extend(paths),
                None => all_global = true,
            }
        }
        for package_dir in self.package_chain(Some(dir)) {
            match self.package_setup_paths(&package_dir) {
                Some(paths) => setup_files.extend(paths),
                None => all_global = true,
            }
        }
        out.extend(config_closure);
        let (setup_closure, setup_global) = self.closure(&setup_files);
        all_global |= setup_global;
        out.extend(setup_closure);
        (out, all_global)
    }

    /// Every file reachable from `starts` (included), and whether any of
    /// them can reach any file.
    fn closure(&mut self, starts: &[String]) -> (BTreeSet<String>, bool) {
        let mut seen = BTreeSet::new();
        let mut global = false;
        let mut queue: VecDeque<String> = starts.iter().cloned().collect();
        while let Some(path) = queue.pop_front() {
            if !seen.insert(path.clone()) {
                continue;
            }
            let edges = self.edges(&path);
            global |= edges.global;
            for next in &edges.files {
                if !seen.contains(next) {
                    queue.push_back(next.clone());
                }
            }
        }
        (seen, global)
    }

    fn edges(&mut self, path: &str) -> Rc<Edges> {
        if let Some(cached) = self.edges.get(path) {
            return Rc::clone(cached);
        }
        let edges = Rc::new(self.compute_edges(path));
        self.edges.insert(path.to_string(), Rc::clone(&edges));
        edges
    }

    fn compute_edges(&mut self, path: &str) -> Edges {
        let ext = extension(path);
        let is_js = JS_EXTENSIONS.contains(&ext.as_str());
        let is_component = COMPONENT_EXTENSIONS.contains(&ext.as_str());
        if !is_js && !is_component {
            return Edges::none();
        }
        let Some(text) = self.text(path) else {
            return Edges::global();
        };
        let parsed = if is_component {
            parse_source(&component_scripts(&text, &ext))
        } else {
            parse_source(&text)
        };
        let from_dir = parent(path).to_string();
        let owner = self.owner_of(path);
        let mut edges = Edges {
            files: Vec::new(),
            global: parsed.dynamic,
        };
        if let Some(owner) = &owner {
            edges.files.push(join_path(owner, "package.json"));
        }
        for spec in &parsed.specifiers {
            let resolved = self.resolve(spec, &from_dir, owner.as_deref());
            edges.merge(resolved);
        }
        for pattern in &parsed.globs {
            let resolved = self.resolve_glob(pattern, &from_dir, owner.as_deref());
            edges.merge(resolved);
        }
        for reference in &parsed.references {
            if let Some(target) = join_rel(&from_dir, reference)
                && self.has(&target)
            {
                edges.files.push(target);
            }
        }
        edges.files.retain(|file| file != path);
        edges.files.sort();
        edges.files.dedup();
        edges
    }

    // -- resolution ---------------------------------------------------------

    fn resolve(&mut self, spec: &str, from_dir: &str, owner: Option<&str>) -> Edges {
        let spec = spec.split('?').next().unwrap_or(spec);
        if spec.is_empty() {
            return Edges::none();
        }
        if is_relative(spec) {
            let Some(base) = join_rel(from_dir, spec) else {
                return Edges::global();
            };
            return self.resolved_files(self.candidates(&base, true));
        }
        if let Some(rest) = spec.strip_prefix('/') {
            // Root-relative, as vite serves it: the project, then `public/`.
            let root = owner.unwrap_or("");
            let mut files = Vec::new();
            if let Some(base) = join_rel(root, rest) {
                files.extend(self.candidates(&base, true));
            }
            if let Some(base) = join_rel(&join_path(root, "public"), rest) {
                files.extend(self.candidates(&base, true));
            }
            return self.resolved_files(files);
        }
        if has_scheme(spec) {
            return Edges::none();
        }
        self.resolve_bare(spec, from_dir, owner)
    }

    /// Edges to `files` and their `__mocks__` siblings; Global when empty.
    fn resolved_files(&self, files: Vec<String>) -> Edges {
        if files.is_empty() {
            return Edges::global();
        }
        let mut out = Vec::new();
        for file in files {
            out.extend(self.mocks_for_file(&file));
            out.push(file);
        }
        Edges {
            files: out,
            global: false,
        }
    }

    fn resolve_bare(&mut self, spec: &str, from_dir: &str, owner: Option<&str>) -> Edges {
        let mut edges = Edges::none();
        let mut files = Vec::new();
        for config in self.tsconfigs_for(from_dir).iter() {
            edges.files.extend(config.files.iter().cloned());
            if config.broken {
                edges.global = true;
            }
            files.extend(self.ts_resolve(config, spec));
        }
        let mut import_matched = false;
        if spec.starts_with('#')
            && let Some(owner) = owner
            && let Some((found, global)) = self.package_imports(owner, spec)
        {
            import_matched = true;
            files.extend(found);
            edges.global |= global;
        }
        let name = package_name(spec);
        let sub = spec[name.len()..].trim_start_matches('/');
        for dir in self.local_packages(owner, name) {
            edges.files.push(join_path(&dir, "package.json"));
            files.extend(self.package_files(&dir, sub));
        }
        if !files.is_empty() {
            for file in files {
                edges.files.extend(self.mocks_for_file(&file));
                edges.files.push(file);
            }
            return edges;
        }
        if spec.starts_with('#') {
            edges.global |= !import_matched;
            return edges;
        }
        if NODE_BUILTINS.contains(&name) {
            return edges;
        }
        if !self.is_dependency(owner, name) && self.has_alias(owner) {
            edges.global = true;
            return edges;
        }
        // Third-party: a package mock in `__mocks__/` is picked up implicitly.
        if let Some(owner) = owner
            && let Some(base) = join_rel(&join_path(owner, "__mocks__"), spec)
        {
            edges.files.extend(self.candidates(&base, false));
        }
        edges
    }

    /// Every existing file a path specifier `base` may mean.
    fn candidates(&self, base: &str, with_package: bool) -> Vec<String> {
        let mut out = Vec::new();
        let push = |path: String, out: &mut Vec<String>| {
            if self.has(&path) && !out.contains(&path) {
                out.push(path);
            }
        };
        if !base.is_empty() {
            push(base.to_string(), &mut out);
            for suffix in RESOLVE_SUFFIXES {
                push(format!("{base}{suffix}"), &mut out);
            }
            for (js, twins) in TS_TWINS {
                if let Some(stem) = base.strip_suffix(js) {
                    for twin in twins {
                        push(format!("{stem}{twin}"), &mut out);
                    }
                }
            }
        }
        let index = join_path(base, "index");
        for suffix in RESOLVE_SUFFIXES {
            push(format!("{index}{suffix}"), &mut out);
        }
        if with_package && self.has(&join_path(base, "package.json")) {
            for file in self.package_files(base, "") {
                push(file, &mut out);
            }
        }
        out
    }

    /// `__mocks__/<name>.*` next to `file`.
    fn mocks_for_file(&self, file: &str) -> Vec<String> {
        let name = file_name(file);
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        if stem.is_empty() || parent(file).ends_with("__mocks__") {
            return Vec::new();
        }
        let base = join_path(&join_path(parent(file), "__mocks__"), stem);
        self.candidates(&base, false)
    }

    /// The files a package directory exposes for subpath `sub` (empty for
    /// the package itself): its `exports`, `main`, `module`, `types` and
    /// similar targets, or every file of the package when none is in git.
    fn package_files(&self, dir: &str, sub: &str) -> Vec<String> {
        let json = self
            .packages
            .get(dir)
            .and_then(|package| package.json.clone());
        let mut targets: Vec<String> = Vec::new();
        if let Some(json) = &json {
            let exports = json.get("exports");
            if sub.is_empty() {
                if let Some(exports) = exports
                    && let Some(root) = exports_root(exports)
                {
                    collect_targets(root, "", &mut targets);
                }
                for key in [
                    "main", "module", "types", "typings", "source", "browser", "svelte",
                ] {
                    if let Some(target) = json.get(key).and_then(Value::as_str) {
                        targets.push(target.to_string());
                    }
                }
            } else if let Some(Value::Object(map)) = exports {
                let wanted = format!("./{sub}");
                for (key, value) in map {
                    if let Some(captured) = match_star(key, &wanted) {
                        collect_targets(value, &captured, &mut targets);
                    }
                }
            }
        }
        if sub.is_empty() {
            targets.push("index".to_string());
        } else {
            targets.push(sub.to_string());
        }
        let mut files = Vec::new();
        for target in targets {
            let target = target.trim_start_matches('/');
            if let Some(base) = join_rel(dir, target) {
                for file in self.candidates(&base, false) {
                    if !files.contains(&file) {
                        files.push(file);
                    }
                }
            }
        }
        if files.is_empty() {
            files = self
                .files
                .iter()
                .filter(|path| in_dir(path, dir))
                .cloned()
                .collect();
        }
        files
    }

    /// `package.json` `imports` of `owner` for a `#` specifier: the files
    /// of the matching entry and whether a relative target was missing.
    /// `None` when no entry matches.
    fn package_imports(&self, owner: &str, spec: &str) -> Option<(Vec<String>, bool)> {
        let json = self.packages.get(owner)?.json.as_ref()?;
        let Value::Object(map) = json.get("imports")? else {
            return None;
        };
        let mut matched = false;
        let mut targets = Vec::new();
        for (key, value) in map {
            if let Some(captured) = match_star(key, spec) {
                matched = true;
                collect_targets(value, &captured, &mut targets);
            }
        }
        if !matched {
            return None;
        }
        let mut files = Vec::new();
        let mut global = false;
        for target in targets {
            if is_relative(&target) {
                let found = join_rel(owner, &target)
                    .map(|base| self.candidates(&base, false))
                    .unwrap_or_default();
                global |= found.is_empty();
                files.extend(found);
            } else {
                let name = package_name(&target);
                let sub = target[name.len()..].trim_start_matches('/');
                for dir in self.local_packages(Some(owner), name) {
                    files.extend(self.package_files(&dir, sub));
                }
            }
        }
        Some((files, global))
    }

    /// Every tsconfig/jsconfig in `dir` and its parents.
    fn tsconfigs_for(&mut self, dir: &str) -> Rc<Vec<Rc<TsConfig>>> {
        if let Some(cached) = self.dir_tsconfigs.get(dir) {
            return Rc::clone(cached);
        }
        let mut configs = Vec::new();
        for ancestor in ancestors(dir) {
            for path in self.by_dir.get(&ancestor).cloned().unwrap_or_default() {
                if is_tsconfig_name(file_name(&path)) {
                    configs.push(self.tsconfig(&path));
                }
            }
        }
        let configs = Rc::new(configs);
        self.dir_tsconfigs
            .insert(dir.to_string(), Rc::clone(&configs));
        configs
    }

    fn tsconfig(&mut self, path: &str) -> Rc<TsConfig> {
        if let Some(cached) = self.tsconfigs.get(path) {
            return Rc::clone(cached);
        }
        let mut visiting = Vec::new();
        let config = Rc::new(self.load_tsconfig(path, parent(path), &mut visiting));
        self.tsconfigs.insert(path.to_string(), Rc::clone(&config));
        config
    }

    fn load_tsconfig(
        &mut self,
        path: &str,
        config_dir: &str,
        visiting: &mut Vec<String>,
    ) -> TsConfig {
        let mut config = TsConfig {
            files: vec![path.to_string()],
            ..TsConfig::default()
        };
        if visiting.iter().any(|p| p == path) || visiting.len() > 16 {
            return config;
        }
        let Some(json) = self.text(path).and_then(|text| jsonc::parse(&text).ok()) else {
            config.broken = true;
            return config;
        };
        visiting.push(path.to_string());
        let dir = parent(path).to_string();
        let mut parents = Vec::new();
        match json.get("extends") {
            Some(Value::String(target)) => parents.push(target.clone()),
            Some(Value::Array(list)) => {
                parents.extend(list.iter().filter_map(Value::as_str).map(str::to_string));
            }
            _ => {}
        }
        for target in parents {
            let target = expand_config_dir(&target, &dir, config_dir);
            if let Some(parent_path) = self.extends_target(&dir, &target) {
                let inherited = self.load_tsconfig(&parent_path, config_dir, visiting);
                config.files.extend(inherited.files);
                config.broken |= inherited.broken;
                if inherited.base_url.is_some() {
                    config.base_url = inherited.base_url;
                }
                if inherited.paths.is_some() {
                    config.paths = inherited.paths;
                }
            } else if is_relative(&target) {
                // A relative `extends` that is not in git: its settings are unknown.
                config.broken = true;
            }
        }
        visiting.pop();
        let options = json.get("compilerOptions");
        if let Some(base) = options
            .and_then(|o| o.get("baseUrl"))
            .and_then(Value::as_str)
        {
            config.base_url = join_rel(&dir, &expand_config_dir(base, &dir, config_dir));
        }
        if let Some(Value::Object(map)) = options.and_then(|o| o.get("paths")) {
            let entries = map
                .iter()
                .map(|(key, value)| {
                    let targets = match value {
                        Value::Array(list) => list
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|t| absolute_config_dir(t, config_dir))
                            .collect(),
                        Value::String(t) => vec![absolute_config_dir(t, config_dir)],
                        _ => Vec::new(),
                    };
                    (key.clone(), targets)
                })
                .collect();
            config.paths = Some((entries, dir.clone()));
        }
        config
    }

    /// The tsconfig file an `extends` value names, when it is in git.
    fn extends_target(&self, dir: &str, target: &str) -> Option<String> {
        let try_base = |base: &str| -> Option<String> {
            [
                base.to_string(),
                format!("{base}.json"),
                join_path(base, "tsconfig.json"),
            ]
            .into_iter()
            .find(|path| self.has(path))
        };
        if is_relative(target) {
            return try_base(&join_rel(dir, target)?);
        }
        let name = package_name(target);
        let sub = target[name.len()..].trim_start_matches('/');
        for package_dir in self.names.get(name).cloned().unwrap_or_default() {
            let base = if sub.is_empty() {
                package_dir.clone()
            } else {
                join_path(&package_dir, sub)
            };
            if let Some(found) = try_base(&base) {
                return Some(found);
            }
        }
        None
    }

    /// The files `spec` maps to through one tsconfig's `paths` and `baseUrl`.
    fn ts_resolve(&self, config: &TsConfig, spec: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some((entries, paths_dir)) = &config.paths {
            let base = config.base_url.clone().unwrap_or_else(|| paths_dir.clone());
            for (key, targets) in entries {
                let Some(captured) = match_star(key, spec) else {
                    continue;
                };
                for target in targets {
                    let target = target.replace('*', &captured);
                    let path = match target.strip_prefix(ROOT_MARK) {
                        Some(rooted) => join_rel("", rooted),
                        None => join_rel(&base, &target),
                    };
                    if let Some(path) = path {
                        out.extend(self.candidates(&path, true));
                    }
                }
            }
        }
        if let Some(base) = &config.base_url
            && let Some(path) = join_rel(base, spec)
        {
            out.extend(self.candidates(&path, true));
        }
        out
    }

    fn resolve_glob(&self, pattern: &str, from_dir: &str, owner: Option<&str>) -> Edges {
        if pattern.starts_with('!') {
            return Edges::none();
        }
        let full = if is_relative(pattern) {
            join_rel(from_dir, pattern)
        } else if let Some(rest) = pattern.strip_prefix('/') {
            join_rel(owner.unwrap_or(""), rest)
        } else {
            None
        };
        let Some(regex) = full.as_deref().and_then(glob_regex) else {
            return Edges::global();
        };
        Edges {
            files: self
                .files
                .iter()
                .filter(|path| regex.is_match(path))
                .cloned()
                .collect(),
            global: false,
        }
    }

    // -- config files -------------------------------------------------------

    /// The files a config (or a file it imports) names under the setup
    /// keys, resolved against its directory and the project directory. `None` when a value is not literal or a named path is
    /// not in git.
    fn setup_paths(&mut self, file: &str, project_dir: &str) -> Option<Vec<String>> {
        let name = file_name(file);
        let mut keys: Vec<&str> = if name.starts_with("jest.config") {
            SETUP_KEYS.to_vec()
        } else {
            STRICT_SETUP_KEYS.to_vec()
        };
        if name.starts_with(".babelrc") || name.starts_with("babel.config.") {
            keys.extend(BABEL_KEYS);
        }
        let ext = extension(file);
        let is_json = ext == "json" || name == ".babelrc" || name == ".swcrc";
        if !is_json && !JS_EXTENSIONS.contains(&ext.as_str()) {
            return Some(Vec::new());
        }
        let text = self.text(file)?;
        let groups = if is_json {
            let json = jsonc::parse(&text).ok()?;
            let mut strings = Vec::new();
            collect_key_strings(&json, &keys, &mut strings);
            strings.into_iter().map(|s| vec![s]).collect()
        } else {
            config_value_groups(&text, &keys)?
        };
        let config_dir = parent(file).to_string();
        let owner = self.owner_of(file);
        self.resolve_setup_groups(
            &groups,
            &[config_dir.as_str(), project_dir],
            owner.as_deref(),
        )
    }

    /// Setup paths from the `jest` and `babel` keys of a `package.json`.
    fn package_setup_paths(&mut self, dir: &str) -> Option<Vec<String>> {
        let Some(json) = self.packages.get(dir).and_then(|p| p.json.clone()) else {
            return Some(Vec::new());
        };
        let mut strings = Vec::new();
        if let Some(jest) = json.get("jest") {
            collect_key_strings(jest, &SETUP_KEYS, &mut strings);
        }
        if let Some(babel) = json.get("babel") {
            collect_key_strings(babel, &BABEL_KEYS, &mut strings);
        }
        let groups: Vec<Vec<String>> = strings.into_iter().map(|s| vec![s]).collect();
        self.resolve_setup_groups(&groups, &[dir], Some(dir))
    }

    /// Resolves the strings of setup values. Each group holds the strings of
    /// one call (such as `path.resolve(__dirname, 'test', 'setup.ts')`); a
    /// path-like string must resolve alone or joined with its group.
    fn resolve_setup_groups(
        &self,
        groups: &[Vec<String>],
        bases: &[&str],
        owner: Option<&str>,
    ) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for group in groups {
            let joined = (group.len() > 1).then(|| group.join("/"));
            for value in group {
                if !self.is_path_like(value, owner) {
                    continue;
                }
                let mut found = Vec::new();
                let attempts = std::iter::once(value.clone()).chain(joined.clone());
                for attempt in attempts {
                    let attempt = attempt.replace('\\', "/");
                    for base in bases {
                        let path = match attempt.strip_prefix("<rootDir>") {
                            Some(rest) => join_rel(base, rest.trim_start_matches('/')),
                            None => join_rel(base, attempt.trim_start_matches('/')),
                        };
                        if let Some(path) = path {
                            found.extend(self.candidates(&path, true));
                        }
                    }
                }
                if found.is_empty() {
                    return None;
                }
                out.extend(found);
            }
        }
        Some(out)
    }

    /// True when a config string names a file rather than a package or a
    /// pattern.
    fn is_path_like(&self, value: &str, owner: Option<&str>) -> bool {
        if value.starts_with("./")
            || value.starts_with("../")
            || value.starts_with('/')
            || value.starts_with("<rootDir>")
        {
            return true;
        }
        if value.contains('*') || value.contains('^') || value.contains('$') || value.contains(' ')
        {
            return false;
        }
        let ext = extension(value);
        let has_file_ext = JS_EXTENSIONS.contains(&ext.as_str()) || ext == "json";
        has_file_ext && !self.is_dependency(owner, package_name(value))
    }
}

/// The value of `exports` that stands for the package root.
fn exports_root(exports: &Value) -> Option<&Value> {
    match exports {
        Value::Object(map) if map.keys().any(|key| key.starts_with('.')) => map.get("."),
        other => Some(other),
    }
}

/// Every string in an `exports`/`imports` value, with `*` replaced by
/// `captured`.
fn collect_targets(value: &Value, captured: &str, out: &mut Vec<String>) {
    match value {
        Value::String(target) => out.push(target.replace('*', captured)),
        Value::Array(list) => {
            for item in list {
                collect_targets(item, captured, out);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_targets(item, captured, out);
            }
        }
        _ => {}
    }
}

/// Every string value (not object keys) under any of `keys`, at any depth.
fn collect_key_strings(value: &Value, keys: &[&str], out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                if keys.contains(&key.as_str()) {
                    collect_strings(item, out);
                } else {
                    collect_key_strings(item, keys, out);
                }
            }
        }
        Value::Array(list) => {
            for item in list {
                collect_key_strings(item, keys, out);
            }
        }
        _ => {}
    }
}

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(list) => {
            for item in list {
                collect_strings(item, out);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_strings(item, out);
            }
        }
        _ => {}
    }
}

/// The strings of every value under one of `keys` in JS/TS config source,
/// grouped by the call they appear in. `None` when a value is not literal:
/// it uses a variable, a template with substitutions, or a key is used
/// without `key: value` (shorthand, assignment).
fn config_value_groups(text: &str, keys: &[&str]) -> Option<Vec<Vec<String>>> {
    let (toks, _) = lex(text);
    let mut groups = Vec::new();
    for i in 0..toks.len() {
        let is_key = match &toks[i] {
            Tok::Ident(word) => keys.contains(&word.as_str()),
            Tok::Str(word) => keys.contains(&word.as_str()) && is_punct(&toks, i + 1, ':'),
            _ => false,
        };
        if !is_key {
            continue;
        }
        if !is_punct(&toks, i + 1, ':') {
            return None;
        }
        let mut depth = 0usize;
        // Open bracket index -> strings inside it; strings at depth 0 stand alone.
        let mut stack: Vec<Vec<String>> = Vec::new();
        let mut k = i + 2;
        while let Some(tok) = toks.get(k) {
            match tok {
                Tok::Punct('(' | '[' | '{') => {
                    depth += 1;
                    stack.push(Vec::new());
                }
                Tok::Punct(')' | ']' | '}') => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    if let Some(group) = stack.pop()
                        && !group.is_empty()
                    {
                        groups.push(group);
                    }
                }
                Tok::Punct(',') | Tok::Punct(';') if depth == 0 => break,
                Tok::Str(value) | Tok::Tpl(Some(value)) => {
                    if !is_punct(&toks, k + 1, ':') {
                        match stack.last_mut() {
                            Some(group) => group.push(value.clone()),
                            None => groups.push(vec![value.clone()]),
                        }
                    }
                }
                Tok::Tpl(None) => return None,
                Tok::Ident(word) => {
                    let is_key = is_punct(&toks, k + 1, ':');
                    let after_dot = is_punct(&toks, k.saturating_sub(1), '.');
                    if !is_key && !after_dot && !CONFIG_VALUE_IDENTS.contains(&word.as_str()) {
                        return None;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        // Brackets left open at the end of the file.
        for group in stack {
            if !group.is_empty() {
                groups.push(group);
            }
        }
    }
    Some(groups)
}

// ---------------------------------------------------------------------------
// Paths and names
// ---------------------------------------------------------------------------

/// Marks a `paths` target that is relative to the repository root (it used
/// `${configDir}`), not to `baseUrl`.
const ROOT_MARK: &str = "\u{0}";

/// `${configDir}` in a value read in the config at `dir`, rewritten
/// relative to `dir`.
fn expand_config_dir(value: &str, dir: &str, config_dir: &str) -> String {
    let Some(rest) = value.strip_prefix("${configDir}") else {
        return value.to_string();
    };
    let rest = rest.trim_start_matches('/');
    let up = dir.split('/').filter(|s| !s.is_empty()).count();
    let mut out: Vec<&str> = vec![".."; up];
    out.extend(config_dir.split('/').filter(|s| !s.is_empty()));
    out.extend(rest.split('/').filter(|s| !s.is_empty()));
    match out.first() {
        None => ".".to_string(),
        Some(&"..") => out.join("/"),
        Some(_) => format!("./{}", out.join("/")),
    }
}

/// A `paths` target with `${configDir}` as a [`ROOT_MARK`] path.
fn absolute_config_dir(value: &str, config_dir: &str) -> String {
    match value.strip_prefix("${configDir}") {
        Some(rest) => format!(
            "{ROOT_MARK}{}",
            join_path(config_dir, rest.trim_start_matches('/'))
        ),
        None => value.to_string(),
    }
}

fn is_relative(spec: &str) -> bool {
    spec == "." || spec == ".." || spec.starts_with("./") || spec.starts_with("../")
}

/// True for `node:fs`, `https://...`, `data:...` and similar URL specifiers.
fn has_scheme(spec: &str) -> bool {
    let Some((scheme, _)) = spec.split_once(':') else {
        return false;
    };
    matches!(
        scheme,
        "node" | "bun" | "http" | "https" | "data" | "file" | "blob" | "jsr" | "npm"
    )
}

/// The package name of a bare specifier: `@scope/name` or `name`.
fn package_name(spec: &str) -> &str {
    let mut parts = spec.splitn(3, '/');
    let first = parts.next().unwrap_or("");
    if first.starts_with('@')
        && let Some(second) = parts.next()
    {
        return &spec[..first.len() + 1 + second.len()];
    }
    first
}

/// Matches `spec` against a pattern with at most one `*`; returns what the
/// `*` stands for (empty without one).
fn match_star(pattern: &str, spec: &str) -> Option<String> {
    match pattern.split_once('*') {
        None => (pattern == spec).then(String::new),
        Some((prefix, suffix)) => {
            if spec.len() >= prefix.len() + suffix.len()
                && spec.starts_with(prefix)
                && spec.ends_with(suffix)
            {
                Some(spec[prefix.len()..spec.len() - suffix.len()].to_string())
            } else {
                None
            }
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The lower-case extension of a path's file name, without the dot.
fn extension(path: &str) -> String {
    let name = file_name(path);
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map_or_else(String::new, |(_, ext)| ext.to_ascii_lowercase())
}

fn is_declaration(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts")
}

fn is_tsconfig_name(name: &str) -> bool {
    (name.starts_with("tsconfig") || name.starts_with("jsconfig")) && name.ends_with(".json")
}

fn is_config_name(name: &str) -> bool {
    CONFIG_NAMES.contains(&name)
        || CONFIG_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// True for the name of a file whose content can change which files a runner
/// lists: a manifest, a lock file, or a config, also one with a name of its own
/// such as `vitest.unit.config.ts` or `jest-e2e.json`. A setup file such as
/// `vitest.setup.ts` runs with the tests and has no say in it.
fn shapes_test_list(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let names_runner = RUNNERS.iter().any(|runner| lower.contains(runner));
    ROOT_FILES.contains(&name)
        || is_config_name(name)
        || lower.contains(".config.")
        || (names_runner && !lower.contains("setup"))
}

/// `path` as seen from the folder `dir` (both repository-relative), with `../`
/// for a file outside it.
fn relative_to(dir: &str, path: &str) -> String {
    let from: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    let to: Vec<&str> = path.split('/').collect();
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts = vec![".."; from.len() - shared];
    parts.extend(to.iter().skip(shared));
    parts.join("/")
}

/// `dir` and every directory above it, nearest first, ending with the root
/// (the empty string).
fn ancestors(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = dir.trim_matches('/').to_string();
    loop {
        out.push(current.clone());
        if current.is_empty() {
            break;
        }
        current = parent(&current).to_string();
    }
    out
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if name.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Joins `rel` onto `dir` and resolves `.` and `..`; `None` when the result
/// leaves the repository.
fn join_rel(dir: &str, rel: &str) -> Option<String> {
    let mut segments: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for segment in rel.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            other => segments.push(other),
        }
    }
    Some(segments.join("/"))
}

/// A regex for a repository-relative glob: `**`, `*`, `?`, `{a,b}` and
/// `[...]`. `None` for extglobs, which are not supported.
fn glob_regex(pattern: &str) -> Option<Regex> {
    if ["@(", "!(", "+(", "*(", "?("]
        .iter()
        .any(|ext| pattern.contains(ext))
    {
        return None;
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::from("^");
    let mut braces = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '*' if chars.get(i + 1) == Some(&'*') => {
                if chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:.*/)?");
                    i += 3;
                } else {
                    out.push_str(".*");
                    i += 2;
                }
                continue;
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '{' => {
                braces += 1;
                out.push_str("(?:");
            }
            '}' if braces > 0 => {
                braces -= 1;
                out.push(')');
            }
            ',' if braces > 0 => out.push('|'),
            '[' => {
                let end = chars[i + 1..].iter().position(|c| *c == ']')?;
                let body: String = chars[i + 1..i + 1 + end].iter().collect();
                let body = match body.strip_prefix('!') {
                    Some(rest) => format!("^{rest}"),
                    None => body,
                };
                out.push('[');
                out.push_str(&body.replace('\\', "\\\\"));
                out.push(']');
                i += end + 2;
                continue;
            }
            other => out.push_str(&regex::escape(&other.to_string())),
        }
        i += 1;
    }
    if braces > 0 {
        return None;
    }
    out.push('$');
    Regex::new(&out).ok()
}
