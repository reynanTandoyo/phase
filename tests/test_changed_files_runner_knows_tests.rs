//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::select::Stack;

use serde_json::json;
use std::fs;
use support1::*;
use support2::*;
use support3::*;

// ------------------------------- test files only the runner knows (DEC-081)

const JS_A: &str = "js:src/a.test.js";

const JS_CHECK: &str = "js:checks/a.js";

#[test]
fn a_test_file_that_only_the_runner_names_gets_a_unit_and_the_runner_is_asked_once() {
    let project = ListProject::new();

    // No dry run asks the runner: it says what it does not know.
    let before = project.run(&dry_run());
    assert_eq!(ids(&before, "selected"), [JS_A]);
    assert!(
        before.human.contains(
            "The runner of the js project in the repository root was not asked for its test files yet; the next run asks it."
        ),
        "{}",
        before.human
    );
    let explained = project.run(&explain(&["checks/a.js"]));
    assert!(
        explained.human.contains("was not asked for its test files"),
        "{}",
        explained.human
    );
    assert_eq!(project.asked(), 0);

    let first = project.run(&args());
    assert_eq!(ids(&first, "selected"), [JS_CHECK, JS_A]);
    assert!(results_passed(&first, JS_CHECK), "{}", first.data);
    assert_eq!(project.asked(), 1);
    let listed = &first.data["test_files"][0];
    assert_eq!(listed["asked"], true, "{listed}");
    assert_eq!(listed["files"], 2, "{listed}");
    assert_eq!(listed["error"], json!(null), "{listed}");

    // Nothing the answer depends on changed: neither a run nor a dry run asks.
    let second = project.run(&args());
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
    let quiet = project.run(&dry_run());
    assert!(
        !quiet.human.contains("the next run asks"),
        "{}",
        quiet.human
    );
    // The unit has the import graph of a normal test file.
    let explained = project.run(&explain(&["src/a.js"]));
    assert!(
        explained
            .human
            .contains(&format!("{JS_CHECK}: static import")),
        "{}",
        explained.human
    );
    assert_eq!(project.asked(), 1);

    // --all and --audit always ask.
    let all = project.run(&all_args());
    assert_eq!(project.asked(), 2);
    assert_eq!(all.data["not_proven"], json!([]));
    assert!(!all.human.contains("not proven"), "{}", all.human);
    project.run(&audit());
    assert_eq!(project.asked(), 3);
}

#[test]
fn the_runner_is_asked_again_when_the_config_or_a_file_name_changed() {
    let project = ListProject::new();
    project.run(&args());
    assert_eq!(project.asked(), 1);

    // The content of a source and a new text file say nothing about tests.
    project.write("src/a.js", "export const a = 2;\n");
    project.write("notes.md", "# Notes\n");
    project.run(&args());
    assert_eq!(project.asked(), 1);

    project.write("checks/b.js", "export {};\n");
    project.lists(&["src/a.test.js", "checks/a.js", "checks/b.js"]);
    let dry = project.run(&dry_run());
    assert!(
        dry.human.contains(
            "The list of test files of the js project in the repository root is out of date (from "
        ),
        "{}",
        dry.human
    );
    assert_eq!(project.asked(), 1);
    // The last answer still counts.
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
    let new_file = project.run(&args());
    assert_eq!(ids(&new_file, "selected"), ["js:checks/b.js"]);
    assert_eq!(project.asked(), 2);

    project.write(
        "vitest.config.js",
        "export default { test: { include: ['src/**/*.test.js'] } };\n",
    );
    project.lists(&["src/a.test.js"]);
    project.run(&args());
    assert_eq!(project.asked(), 3);
    assert_eq!(project.units(), [JS_A]);
}

#[test]
fn a_file_that_the_runner_does_not_list_keeps_its_unit() {
    let project = ListProject::new();
    project.lists(&["checks/a.js"]);
    let report = project.run(&args());
    assert_eq!(ids(&report, "selected"), [JS_CHECK, JS_A]);

    project.lists(&[]);
    project.run(&all_args());
    assert_eq!(project.units(), [JS_A]);
}

#[test]
fn a_runner_that_cannot_list_is_a_warning_and_nothing_is_proven() {
    let project = ListProject::new();
    project.cannot_list();

    let run = project.run(&args());
    let warning =
        "warning: the runner of the js project in the repository root cannot list its test files";
    assert!(run.human.contains(warning), "{}", run.human);
    assert!(
        run.human.contains("CACError: Unknown option --filesOnly"),
        "{}",
        run.human
    );
    assert!(!run.human.contains("not proven"), "{}", run.human);
    assert_eq!(ids(&run, "selected"), [JS_A]);
    assert_eq!(project.asked(), 1);

    // The failure is not kept as an answer.
    let again = project.run(&args());
    assert!(again.human.contains(warning), "{}", again.human);
    assert_eq!(project.asked(), 2);

    for whole in [all_args(), audit()] {
        let report = project.run(&whole);
        assert!(report.human.contains(warning), "{}", report.human);
        assert!(
            report.human.contains(
                "It is not proven that every test file was found: the runner cannot list those of the js project in the repository root"
            ),
            "{}",
            report.human
        );
        assert_eq!(
            report.data["not_proven"],
            json!(["the js project in the repository root"])
        );
    }

    // The last good answer stays in use when a later one fails.
    project.lists(&["src/a.test.js", "checks/a.js"]);
    project.run(&args());
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
    project.write("vitest.config.js", "export default {};\n");
    project.cannot_list();
    let stale = project.run(&args());
    assert!(stale.human.contains(warning), "{}", stale.human);
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
}

#[test]
fn listed_files_without_a_unit_are_named() {
    let project = ListProject::new();
    project.write(".gitignore", "dist/\n");
    project.write("dist/a.js", "export {};\n");
    project.write("legacy/old.js", "export {};\n");
    // Known by its name, so it has a unit in an ignored folder too.
    project.write("legacy/b.test.js", "export {};\n");
    let toml = fs::read_to_string(project.dir.path().join("phase.toml")).expect("phase.toml");
    project.write("phase.toml", &format!("{toml}ignore = [\"legacy/\"]\n"));
    project.lists(&[
        "src/a.test.js",
        "dist/a.js",
        "legacy/old.js",
        "legacy/b.test.js",
    ]);

    // The second run names them too, although it does not ask.
    for _ in 0..2 {
        let report = project.run(&args());
        for line in [
            "Test files of the js project in the repository root without a unit, because git does not list them: dist/a.js",
            "Test files of the js project in the repository root without a unit, because [test_select] ignore matches them: legacy/old.js",
        ] {
            assert!(report.human.contains(line), "{}", report.human);
        }
    }
    assert_eq!(project.asked(), 1);
    assert_eq!(project.units(), ["js:legacy/b.test.js", JS_A]);
}

#[test]
fn the_stamp_rule_counts_a_stack_whose_only_tests_the_runner_names() {
    let project = ListProject::new();
    fs::remove_file(project.dir.path().join("src/a.test.js")).expect("remove the named test");
    project.lists(&["checks/a.js"]);
    let has_js = || {
        let config = phase::config::load_discovered(project.repo.root())
            .expect("load phase.toml")
            .expect("phase.toml");
        let found = phase::select::rule::found_stacks(project.repo.root(), &config, |_| true)
            .expect("search the tests");
        found.iter().any(|found| found.stack == Stack::Js)
    };

    assert!(!has_js());
    let report = project.run(&args());
    assert_eq!(ids(&report, "selected"), [JS_CHECK]);
    assert!(has_js());
    assert_eq!(project.asked(), 1);
}
