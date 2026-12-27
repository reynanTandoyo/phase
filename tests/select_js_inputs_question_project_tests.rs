//! Tests for the JS/TS import graph of `phase test-changed` (T-183): test

#[path = "support/select_js.rs"]
mod support;

use phase::git::Repo;
use phase::select::js::JsGraph;
use phase::select::store::{PassStore, TestList, listed_files};
use phase::select::{Project, Stack, StackGraph, jsonc};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use support::*;

// ---------------------------------------------------------------------------
// Test files that only the runner names (DEC-081)
// ---------------------------------------------------------------------------

/// The inputs of the question for every project that is asked, by directory.
fn requests(files: &[(&str, &str)]) -> BTreeMap<String, BTreeMap<String, String>> {
    let (dir, universe) = repo(files);
    JsGraph::with_toolchain(NODE)
        .list_requests(&universe, dir.path())
        .unwrap()
        .into_iter()
        .map(|request| (request.dir, request.inputs))
        .collect()
}

/// [`discover`] in a git repository whose runners listed `lists`
/// (project directory, files).
fn discover_listed(files: &[(&str, &str)], lists: &[(&str, &[&str])]) -> Vec<Project> {
    let (dir, universe) = repo(files);
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    let phase_dir = Repo::discover(dir.path()).unwrap().phase_dir();
    let mut store = PassStore::load(&phase_dir).unwrap();
    for (project, files) in lists {
        let list = TestList {
            files: set(files),
            ..TestList::default()
        };
        store.record_test_list(Stack::Js, project, list);
    }
    store.save().unwrap();
    JsGraph::with_toolchain(NODE)
        .discover(&universe, dir.path())
        .unwrap()
}

#[test]
fn projects_that_use_vitest_or_jest_are_asked_even_without_a_known_test() {
    let asked = requests(&[
        ("package.json", PKG),
        ("by-name/package.json", r#"{ "name": "by-name" }"#),
        ("by-name/a.test.js", "export {};"),
        (
            "by-dep/package.json",
            r#"{ "dependencies": { "jest": "^29.0.0" } }"#,
        ),
        (
            "by-key/package.json",
            r#"{ "jest": { "testMatch": ["**/*.js"] } }"#,
        ),
        ("by-config/package.json", "{}"),
        ("by-config/jest.config.js", "module.exports = {};"),
        ("by-vite/package.json", "{}"),
        ("by-vite/vite.config.ts", "export default {};"),
        (
            "no-runner/package.json",
            r#"{ "peerDependencies": { "vitest": "*" } }"#,
        ),
        ("no-runner/index.js", "module.exports = 1;"),
    ]);
    let dirs: Vec<&str> = asked.keys().map(String::as_str).collect();
    assert_eq!(
        dirs,
        ["", "by-config", "by-dep", "by-key", "by-name", "by-vite"]
    );
    assert!(requests(&[("package.json", "{}"), ("a.js", "")]).is_empty());
}

#[test]
fn the_answer_depends_on_file_names_and_on_the_content_of_configs() {
    let config =
        "import { include } from './tools/include.js'; export default { test: { include } };";
    let asked = requests(&[
        ("package.json", PKG),
        ("package-lock.json", "{}"),
        ("web/package.json", PKG),
        ("web/vitest.config.js", config),
        (
            "web/tools/include.js",
            "export const include = ['checks/*.js'];",
        ),
        ("web/checks/a.js", "import '../src/a';"),
        ("web/src/a.ts", "export const a = 1;"),
        ("web/vitest.setup.ts", "import './src/a';"),
        ("web/inner/vitest.unit.config.ts", "export default {};"),
        ("other/b.js", "export {};"),
    ]);
    let web = &asked["web"];
    let of = |content: &str| blob(content);
    let expected: BTreeMap<String, String> = [
        // The content of what decides about the files, here and above.
        ("package.json", of(PKG)),
        ("package-lock.json", of("{}")),
        ("web/package.json", of(PKG)),
        ("web/vitest.config.js", of(config)),
        (
            "web/tools/include.js",
            of("export const include = ['checks/*.js'];"),
        ),
        ("web/inner/vitest.unit.config.ts", of("export default {};")),
        // Only the name of everything else.
        ("web/checks/a.js", String::new()),
        ("web/src/a.ts", String::new()),
        ("web/vitest.setup.ts", String::new()),
    ]
    .into_iter()
    .map(|(path, state)| (path.to_string(), state))
    .collect();
    assert_eq!(*web, expected);
    // The runner of the root sees the files of every package.
    assert!(asked[""].contains_key("other/b.js"));
    assert!(asked[""].contains_key("web/checks/a.js"));
}

#[test]
fn a_config_that_may_load_any_file_makes_every_source_count() {
    let asked = requests(&[
        ("package.json", PKG),
        (
            "vitest.config.js",
            "const name = process.env.X; export default require(name);",
        ),
        ("src/a.ts", "export const a = 1;"),
        ("notes.txt", "text"),
    ]);
    assert_eq!(asked[""]["src/a.ts"], blob("export const a = 1;"));
    assert_eq!(asked[""]["notes.txt"], "");
}

#[test]
fn sources_with_tests_inside_count_when_the_config_names_them() {
    let source = "export const a = 1; if (import.meta.vitest) {}";
    let state = |config: &str| {
        let asked = requests(&[
            ("package.json", PKG),
            ("vitest.config.js", config),
            ("src/a.ts", source),
            ("src/b.ts", "export const b = 1;"),
        ]);
        (asked[""]["src/a.ts"].clone(), asked[""]["src/b.ts"].clone())
    };
    let none = (String::new(), String::new());
    assert_eq!(state("export default {};"), none);
    assert_eq!(
        state("export default { test: { includeSource: ['src/*.ts'] } };"),
        ("in-source".to_string(), String::new())
    );
}

#[test]
fn another_runner_is_another_question() {
    let (dir, universe) = repo(&[("package.json", PKG)]);
    let toolchain = |runner: Option<&str>| {
        JsGraph::with_toolchain(NODE)
            .with_runner(runner.map(str::to_string))
            .list_requests(&universe, dir.path())
            .unwrap()[0]
            .toolchain
            .clone()
    };
    assert_eq!(toolchain(None), toolchain(None));
    assert_ne!(toolchain(None), toolchain(Some("npx vitest --config b.js")));
    assert!(toolchain(None).contains(NODE));
}

#[test]
fn a_listed_file_gets_a_unit_like_the_others() {
    let projects = discover_listed(
        &[
            ("package.json", PKG),
            ("src/a.ts", "export const a = 1;"),
            ("src/a.test.ts", "import './a';"),
            ("checks/my a.js", "import '../src/a';"),
        ],
        // `gone.js` was deleted since; the named test is not listed.
        &[("", &["checks/my a.js", "checks/gone.js"])],
    );
    assert_eq!(
        units(&projects),
        [
            ("", "js:checks/my%20a.js", "checks/my a.js"),
            ("", "js:src/a.test.ts", "src/a.test.ts"),
        ]
    );
    assert_eq!(
        deps(&projects, "checks/my%20a.js"),
        set(&["checks/my a.js", "src/a.ts", "package.json"])
    );
    assert_eq!(project(&projects, "").toolchain, NODE);
}

#[test]
fn a_listed_file_belongs_to_the_nearest_project_whose_runner_listed_it() {
    let files = [
        ("package.json", PKG),
        ("packages/a/package.json", PKG),
        ("packages/a/checks/x.js", "export {};"),
        ("packages/b/package.json", "{}"),
        ("packages/b/checks/y.js", "export {};"),
        ("packages/b/z.test.js", "export {};"),
        ("shared/checks/s.js", "export {};"),
    ];
    let everything: &[&str] = &[
        "packages/a/checks/x.js",
        "packages/b/checks/y.js",
        "packages/b/z.test.js",
    ];
    let projects = discover_listed(
        &files,
        &[
            ("", everything),
            (
                "packages/a",
                &["packages/a/checks/x.js", "shared/checks/s.js"],
            ),
            // No longer a project.
            ("packages/old", &["shared/checks/s.js"]),
        ],
    );
    assert_eq!(
        units(&projects),
        [
            // Only the root's runner knows it, so only that one runs it.
            ("", "js:packages/b/checks/y.js", "packages/b/checks/y.js"),
            ("packages/a", "js:packages/a/checks/x.js", "checks/x.js"),
            (
                "packages/a",
                "js:shared/checks/s.js",
                "../../shared/checks/s.js"
            ),
            // Known by its name: it stays with its own package.
            ("packages/b", "js:packages/b/z.test.js", "z.test.js"),
        ]
    );
}

#[test]
fn answers_are_kept_per_stack_and_project_next_to_the_passes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("passes.json");
    let list = |file: &str| TestList {
        digest: "d".to_string(),
        files: set(&[file]),
        at: "2026-12-27T00:00:00Z".to_string(),
        ..TestList::default()
    };
    let mut one = PassStore::load_file(&path).unwrap();
    let mut two = PassStore::load_file(&path).unwrap();
    one.record_test_list(Stack::Js, "web", list("web/a.js"));
    assert!(one.is_dirty());
    one.save().unwrap();
    assert!(!one.is_dirty());
    // Another run that loaded the file before keeps the answer.
    two.record_test_list(Stack::Python, "web", list("web/a.py"));
    two.save().unwrap();

    let stored = PassStore::load_file(&path).unwrap();
    assert_eq!(stored.test_list(Stack::Js, "web"), Some(&list("web/a.js")));
    assert_eq!(
        stored.test_list(Stack::Python, "web"),
        Some(&list("web/a.py"))
    );
    assert_eq!(stored.test_list(Stack::Js, ""), None);
    // Without a repository there is no store to read.
    assert!(listed_files(Path::new("no such folder"), Stack::Js).is_empty());
}

// ---------------------------------------------------------------------------
// JSONC
// ---------------------------------------------------------------------------

#[test]
fn jsonc_reads_comments_and_trailing_commas() {
    let value = jsonc::parse(
        "\u{feff}{\n  // line\n  \"a\": \"http://x/*not a comment*/\", /* block */\n  \"b\": [1, 2,],\n  \"c\": { \"d\": \"\\\"//\\\"\", },\n}\n",
    )
    .unwrap();
    assert_eq!(value["a"], "http://x/*not a comment*/");
    assert_eq!(value["b"], serde_json::json!([1, 2]));
    assert_eq!(value["c"]["d"], "\"//\"");
    assert!(jsonc::parse("{ \"a\": }").is_err());
    assert_eq!(jsonc::strip("[1,\n]"), "[1 \n]");
}
