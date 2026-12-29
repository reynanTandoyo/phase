//! The doc tests of a workspace run in one cargo call
//! (`src/select/rust_doc_call.rs`, T-481).

#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::TestUnit;
use phase::select::rust_doc_call::{DocLibrary, DocResult, doc_results};
use phase::select::rust_run::{RustRunner, workspace_doc_args};
use std::path::Path;
use support::*;
use tempfile::TempDir;

fn library(package: &str, crate_name: &str, folder: &str) -> DocLibrary {
    DocLibrary {
        package: package.to_string(),
        crate_name: crate_name.to_string(),
        folder: folder.to_string(),
    }
}

/// `my-app` in `crates/app`, `inner` in a folder below it, and `low`.
fn libraries() -> Vec<DocLibrary> {
    vec![
        library("my-app", "my_app", "crates/app"),
        library("inner", "inner", "crates/app/inner"),
        library("low", "low", "low"),
    ]
}

const ALL: [&str; 3] = ["my-app", "inner", "low"];

const STDERR: &str = "    Finished `test` profile [unoptimized] target(s) in 0.10s
   Doc-tests inner
   Doc-tests low
   Doc-tests my_app
";

const STDOUT: &str = "
running 1 test
test crates\\app\\inner\\src\\lib.rs - one (line 1) ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

running 2 tests
test crates\\app\\src\\lib.rs - (line 3) ... ok
test crates\\app\\src\\lib.rs - two (line 9) ... ignored

test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.20s
";

fn passed(doc_tests: usize) -> DocResult {
    DocResult {
        passed: true,
        doc_tests,
    }
}

fn failed(doc_tests: usize) -> DocResult {
    DocResult {
        passed: false,
        doc_tests,
    }
}

fn failed_line(package: &str) -> String {
    format!("error: doctest failed, to rerun pass `-p {package} --doc`\n")
}

fn read(stdout: &str, stderr: &str, success: bool) -> Option<Vec<DocResult>> {
    doc_results(&ALL, &libraries(), stdout, stderr, success)
}

#[test]
fn each_package_gets_its_own_tests() {
    let all = Some(vec![passed(2), passed(1), passed(0)]);
    assert_eq!(read(STDOUT, STDERR, true), all);
    assert_eq!(read(&STDOUT.replace('\\', "/"), STDERR, true), all);
    assert_eq!(read(&STDOUT.replace('\n', "\r\n"), STDERR, true), all);
    let colored = STDERR.replace("   Doc-tests", "\u{1b}[1m\u{1b}[92m   Doc-tests\u{1b}[0m");
    assert_eq!(read(STDOUT, &colored, true), all);
    // Only the selected packages, in their order.
    assert_eq!(
        doc_results(&["low", "my-app"], &libraries(), STDOUT, STDERR, true),
        Some(vec![passed(0), passed(2)])
    );
}

#[test]
fn only_the_package_that_cargo_names_fails() {
    let stdout = STDOUT.replace("one (line 1) ... ok", "one (line 1) ... FAILED");
    let stderr = STDERR.replace(
        "   Doc-tests low\n",
        &format!("{}   Doc-tests low\n", failed_line("inner")),
    ) + "error: 1 target failed:\n    `-p inner --doc`\n";
    assert_eq!(
        read(&stdout, &stderr, false),
        Some(vec![passed(2), failed(1), passed(0)])
    );
}

#[test]
fn a_package_that_is_not_selected_may_fail() {
    let stdout = STDOUT.replace("one (line 1) ... ok", "one (line 1) ... FAILED");
    let stderr = format!("{STDERR}{}", failed_line("inner"));
    assert_eq!(
        doc_results(&["low"], &libraries(), &stdout, &stderr, false),
        Some(vec![passed(0)])
    );
}

/// A library can take over a source file of another package with `#[path]`. Its
/// doc tests then look like those of the other package, and it would count as a
/// library without any, which phase may skip.
#[test]
fn tests_in_a_file_of_another_package_leave_the_result_open() {
    // `low` prints a test that lies in the folder of `inner`.
    let taken = "running 1 test\ntest crates\\app\\inner\\src\\lib.rs - one (line 1) ... ok\n";
    let stdout = STDOUT.replace("running 0 tests\n", taken);
    assert_eq!(read(&stdout, STDERR, true), None);
    // `my-app` prints one next to its own.
    let stdout = STDOUT
        .replace("running 2 tests", "running 3 tests")
        .replace("two (line 9) ... ignored\n", "two (line 9) ... ignored\ntest crates\\app\\inner\\src\\lib.rs - one (line 1) ... ok\n");
    assert_eq!(read(&stdout, STDERR, true), None);
}

#[test]
fn a_compile_fail_test_counts() {
    let stdout = STDOUT.replace("one (line 1) ... ok", "one (line 1) - compile fail ... ok");
    assert_eq!(
        read(&stdout, STDERR, true),
        Some(vec![passed(2), passed(1), passed(0)])
    );
}

#[test]
fn several_blocks_of_one_library_are_added_up() {
    let more = "\nrunning 1 test\ntest low/src/a.rs - a (line 1) ... ok\n\nrunning 1 test\ntest low/src/b.rs - b (line 1) ... ok\n";
    assert_eq!(
        read(&format!("{STDOUT}{more}"), STDERR, true),
        Some(vec![passed(2), passed(1), passed(2)])
    );
}

#[test]
fn a_workspace_without_doc_tests_passes() {
    let stdout = "\nrunning 0 tests\n\ntest result: ok.\n".repeat(3);
    assert_eq!(read(&stdout, STDERR, true), Some(vec![passed(0); 3]));
}

#[test]
fn a_package_in_the_workspace_folder_gets_what_no_other_has() {
    let mut all = libraries();
    all.push(library("top", "top", ""));
    let stderr = format!("{STDERR}   Doc-tests top\n");
    let with = |path: &str| {
        let stdout = format!("{STDOUT}\nrunning 1 test\ntest {path} - a (line 1) ... ok\n");
        doc_results(&["top", "low"], &all, &stdout, &stderr, true)
    };
    assert_eq!(with("src/lib.rs"), Some(vec![passed(1), passed(0)]));
    assert_eq!(with("lower/lib.rs"), Some(vec![passed(1), passed(0)]));
    for outside in ["C:\\other\\lib.rs", "/other/lib.rs", "..\\other\\lib.rs"] {
        assert_eq!(with(outside), None, "{outside}");
    }
}

#[test]
fn a_selected_package_without_its_line_is_not_certain() {
    let stderr = STDERR.replace("   Doc-tests low\n", "");
    assert_eq!(read(STDOUT, &stderr, true), None);
    let broken = "error: could not compile `low` (lib) due to 1 previous error\n";
    assert_eq!(read("", broken, false), None);
}

#[test]
fn lines_that_do_not_name_one_library_are_not_certain() {
    let mut all = libraries();
    all.push(library("other", "low", "other"));
    assert_eq!(doc_results(&ALL, &all, STDOUT, STDERR, true), None);
    for name in ["low", "unknown"] {
        let stderr = format!("{STDERR}   Doc-tests {name}\n");
        assert_eq!(read(STDOUT, &stderr, true), None, "{name}");
    }
}

#[test]
fn another_number_of_tests_is_not_certain() {
    let more = format!("{STDOUT}\nrunning 1 test\n");
    assert_eq!(read(&more, STDERR, true), None);
    let less = STDOUT.replace("running 2 tests", "running 1 test");
    assert_eq!(read(&less, STDERR, true), None);
}

#[test]
fn a_test_in_no_package_folder_is_not_certain() {
    let stdout = STDOUT.replace("crates\\app\\inner\\", "lower\\");
    assert_eq!(read(&stdout, STDERR, true), None);
}

#[test]
fn a_result_that_does_not_fit_cargo_is_not_certain() {
    assert_eq!(read(STDOUT, STDERR, false), None);
    let named = format!("{STDERR}{}", failed_line("low"));
    assert_eq!(read(STDOUT, &named, true), None);
    let unknown = format!("{STDERR}{}", failed_line("unknown"));
    assert_eq!(read(STDOUT, &unknown, false), None);
    // A test of `inner` failed, but cargo names only `low`.
    let stdout = STDOUT.replace("one (line 1) ... ok", "one (line 1) ... FAILED");
    assert_eq!(read(&stdout, &named, false), None);
}

#[test]
fn the_call_keeps_the_options_and_names_no_package() {
    let args = |options: &[&str]| {
        let options: Vec<String> = options.iter().map(ToString::to_string).collect();
        workspace_doc_args(&options).map(|args| args.join(" "))
    };
    assert_eq!(
        args(&["--all-features"]).as_deref(),
        Some("test --all-features --workspace --doc --no-fail-fast")
    );
    assert_eq!(
        args(&["--no-fail-fast", "--profile", "ci"]).as_deref(),
        Some("test --no-fail-fast --profile ci --workspace --doc")
    );
    for option in ["-p", "-pa", "--package", "--package=a", "--exclude=a", "-q"] {
        assert_eq!(args(&[option]), None, "{option}");
    }
}

fn write_package(root: &Path, name: &str, lib: &str) {
    let manifest =
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    write_file(root, &format!("{name}/Cargo.toml"), &manifest);
    write_file(root, &format!("{name}/src/lib.rs"), lib);
}

#[test]
fn with_cargo_only_the_unit_with_the_broken_doc_test_fails() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"bad-one\", \"good\", \"plain\"]\n",
    );
    let doc = |code: &str| format!("/// ```\n/// {code}\n/// ```\npub fn documented() {{}}\n");
    write_package(root, "bad-one", &doc("assert!(false);"));
    write_package(root, "good", &doc("assert!(true);"));
    write_package(root, "plain", "pub fn plain() {}\n");
    // Not in the order of cargo.
    let units: Vec<TestUnit> = ["plain", "bad-one", "good"]
        .map(|name| make_unit(&format!("rust:{name}:doc"), "doc", name, ""))
        .to_vec();
    let selected: Vec<&TestUnit> = units.iter().collect();

    let (results, findings) = RustRunner::default()
        .run_with_findings(root, &demo_project(units.clone()), &selected, Echo::Silent)
        .unwrap();

    let found: Vec<(&str, bool)> = results
        .iter()
        .map(|result| (result.id.as_str(), result.passed))
        .collect();
    let expected = [
        ("rust:plain:doc", true),
        ("rust:bad-one:doc", false),
        ("rust:good:doc", true),
    ];
    assert_eq!(found, expected);
    let counts: Vec<usize> = units
        .iter()
        .map(|unit| findings.doc_tests[&unit.id])
        .collect();
    assert_eq!(counts, [0, 1, 1]);
    // Equal shares of the time: it was one call.
    assert!(
        results
            .iter()
            .all(|result| result.seconds == results[0].seconds)
    );
}
