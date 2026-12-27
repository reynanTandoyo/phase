//! Which task checks a run of `phase test-changed` covered
//! (`src/select/covered.rs`, T-386, DEC-087).

#[path = "support/select_rust.rs"]
mod support;

#[path = "support/covered.rs"]
mod covered;

use covered::*;
use phase::select::covered::passed_units;
use phase::select::js::NODE_KIND;
use phase::select::{Choice, LeftOutTarget, Reason, Selection, Stack, UnitResult};
use std::collections::{BTreeMap, BTreeSet};
use support::*;

#[test]
fn every_form_of_cargo_test_names_its_units() {
    let run = workspace();
    let [bin, _, lib, module, a, b] = APP;
    let everything = [APP.as_slice(), &CORE].concat();

    run.assert_units("cargo test -p app --test a_test", &[a]);
    run.assert_units(
        "cargo test --package app --test=a_test --test b_test",
        &[a, b],
    );
    run.assert_units("cargo test --package=app --lib", &[lib, module]);
    run.assert_units("cargo test --bin app --lib", &[bin, lib, module]);
    run.assert_units("cargo test -p core-lib", &CORE);
    run.assert_units("cargo test -p app -p core-lib", &everything);
    run.assert_units("cargo test --workspace", &everything);
    run.assert_units(
        "cargo test --workspace --lib",
        &[lib, module, CORE[1], CORE[2]],
    );
    // Without a package cargo takes the one of the folder.
    run.assert_units("cargo test", &APP);
    run.assert_units("cd crates/core && cargo test", &CORE);
    run.assert_units("cd ./crates/core/; cargo test -p app --test a_test", &[a]);
    run.assert_units("cd crates/core && cargo test --workspace", &everything);
    // Several calls, and quotes that only hold a word together.
    run.assert_units(
        "cargo test --test a_test&&cargo test -p core-lib ; cargo test --test \"b_test\"",
        &[a, b, CORE[0], CORE[1], CORE[2]],
    );
}

#[test]
fn a_cargo_call_with_anything_else_is_refused() {
    let run = workspace();
    run.assert_refused(&[
        // Only some of the tests of a target.
        "cargo test a_is_positive",
        "cargo test --lib a::",
        "cargo test --lib a",
        "cargo test --test a_test works",
        "cargo test --test a_test -- --ignored",
        "cargo test --test a_test -- works",
        // Other options and targets.
        "cargo test --release",
        "cargo test --all-features",
        "cargo test --tests",
        "cargo test --doc",
        "cargo test --all",
        "cargo test --lib=app",
        "cargo test -p",
        "cargo test -p --lib",
        "cargo test --workspace -p app",
        // Nothing of this name has a unit.
        "cargo test --test missing",
        "cargo test --bin missing",
        "cargo test -p missing",
        "cargo test -p app@0.1.0",
        // Named, cargo also runs a target with `test = false`, which has no unit.
        "cargo test --workspace --test a_test",
        "cargo test -p app -p core-lib --bin app",
    ]);
}

#[test]
fn a_check_with_another_program_or_shell_syntax_is_refused() {
    let run = workspace();
    run.assert_refused(&[
        "",
        ";",
        "cargo",
        "cargo build && cargo test",
        "cargo test && cargo clippy",
        "cargo nextest run",
        "cargo +nightly test",
        "cargo test &&",
        "cargo test ;; cargo test",
        "cargo test || true",
        "cargo test | tee log.txt",
        "cargo test & cargo test",
        "cargo test > log.txt",
        "(cargo test)",
        "`cargo test`",
        "$(cargo test)",
        "$env:CI=1; cargo test",
        "CI=1 cargo test",
        "cargo test --test $NAME",
        "cargo test --test %NAME%",
        "cargo test # all",
        "cargo test\ncargo test",
        "\"cargo\" test",
        "cargo test --test \"a_test",
        "cargo test --test \"\"",
        "cargo test --test a\"_test\"",
        "cargo test --test \"$NAME\"",
        "bash -c \"cargo test\"",
        "manual: run cargo test and look",
    ]);
}

#[test]
fn only_one_cd_into_a_folder_of_the_repository_is_understood() {
    let run = workspace();
    run.assert_refused(&[
        "cd crates/core",
        "cd && cargo test",
        "cd - && cargo test",
        "cd / && cargo test",
        "cd /crates/core && cargo test",
        "cd C:/other && cargo test",
        "cd .. && cargo test",
        "cd crates/../crates/core && cargo test",
        "cd crates/core && cd ../.. && cargo test",
        "cargo test && cd crates/core && cargo test",
        // No crate, and one that is no member of the workspace.
        "cd crates && cargo test",
        "cd crates && cargo test -p app",
        "cd vendor/app && cargo test",
        "cd vendor/app && cargo test -p app",
    ]);
}

#[test]
fn a_workspace_without_a_package_runs_every_member_unless_it_names_default_ones() {
    let manifest = |rest: &str| format!("[workspace]\nmembers = [\"a\", \"b\"]\n{rest}");
    let run = |manifest: &str| {
        Run::cargo(&[
            ("Cargo.toml", manifest),
            ("a/Cargo.toml", &package_manifest("a")),
            ("a/src/lib.rs", LIB_WITH_TESTS),
            ("b/Cargo.toml", &package_manifest("b")),
            ("b/src/lib.rs", LIB_WITH_TESTS),
        ])
    };
    let libs = [
        "rust:a:lib",
        "rust:a:lib:tests",
        "rust:b:lib",
        "rust:b:lib:tests",
    ];

    run(&manifest("")).assert_units("cargo test --lib", &libs);

    let mut run = run(&manifest("default-members = [\"a\"]\n"));
    run.assert_refused(&["cargo test --lib", "cargo test"]);
    run.assert_units("cargo test --workspace --lib", &libs);
    run.assert_units("cargo test -p a --lib", &libs[..2]);

    // Another package may turn on the feature of a target that phase left out.
    run.projects[0].left_out_targets.push(LeftOutTarget {
        package: "b".to_string(),
        target: "extra".to_string(),
        features: strings(&["extra"]),
    });
    run.assert_refused(&["cargo test --workspace", "cargo test -p b --test extra"]);
    run.assert_units("cargo test -p a --lib", &libs[..2]);
    run.assert_units("cargo test -p b --lib", &libs[2..]);
}

// ---------------------------------------------- Vitest, Jest and their runners

#[test]
fn vitest_and_jest_name_the_units_that_their_filters_take() {
    let run = Run::files();
    let b = "js:web/src/b.test.ts";
    run.assert_units("cd web && vitest run src/b.test.ts", &[b]);
    run.assert_units("cd web; pnpm exec vitest run ./src/b.test.ts", &[b]);
    run.assert_units(
        "cd web && npx vitest run 'my b.test.ts'",
        &["js:web/my b.test.ts"],
    );
    // The file is a filter, which also takes the second one. For Jest it is a
    // pattern, in which a dot is any character.
    let both = ["js:web/src/a.test.ts", "js:web/src/a.test.tsx"];
    run.assert_units("cd web && npx vitest run src/a.test.ts", &both);
    run.assert_units("cd old && npx jest b.test.js", &["js:old/b.test.js"]);
    let both = ["js:old/a-test.js", "js:old/a.test.js"];
    run.assert_units("cd old && npx jest a.test.js", &both);
}

#[test]
fn a_call_of_vitest_or_jest_with_anything_else_is_refused() {
    Run::files().assert_refused(&[
        "cd web && npx vitest run",
        "cd web && npx vitest run src",
        "cd web && npx vitest run my b.test.ts",
        "cd web && npx vitest src/b.test.ts",
        "cd web && npx --yes vitest run src/b.test.ts",
        "cd web && pnpm test src/b.test.ts",
        "npx vitest run web/src/b.test.ts",
        // The other of the two runners.
        "cd web && npx jest src/b.test.ts",
        "cd old && npx vitest run b.test.js",
    ]);
}

#[test]
fn a_file_that_the_runner_may_judge_in_another_way_is_refused() {
    let mut run = Run::files();
    run.without_unit = BTreeSet::from(["vendor/src/b.test.ts"]);
    run.assert_refused(&["cd web && npx vitest run src/b.test.ts"]);
    // `node --test` ran this one.
    run.projects[1].units[2].run.kind = NODE_KIND.to_string();
    run.assert_refused(&["cd old && npx jest b.test.js"]);
}

// ------------------------------------------------------------- what has passed

#[test]
fn a_failed_unit_leaves_every_check_that_names_it_open() {
    let mut run = workspace();
    run.failed = Some("rust:app:lib:a::tests");
    let proof = run.proof();

    for open in [
        "cargo test",
        "cargo test --lib",
        "cargo test --workspace",
        "cargo test --test a_test && cargo test --lib",
    ] {
        assert!(!proof.covers(open), "{open}");
    }
    assert!(proof.covers("cargo test --test a_test"));
    assert!(proof.covers("cargo test -p core-lib"));
}

#[test]
fn a_unit_counts_when_it_passed_or_is_unchanged_since_its_last_pass() {
    let choice = |id: &str, reason: Reason| Choice {
        id: id.to_string(),
        stack: Stack::Rust,
        project_dir: String::new(),
        reason,
        inputs: BTreeMap::new(),
        toolchain: String::new(),
        digest: String::new(),
    };
    let sha = "0123456789abcdef".to_string();
    let selection = Selection {
        selected: ["ran", "failed", "no-result"]
            .map(|id| choice(id, Reason::All))
            .to_vec(),
        skipped: vec![
            choice("unchanged", Reason::Unchanged { sha: sha.clone() }),
            choice("never-passed", Reason::NoHistoryUnchanged { since: sha }),
        ],
    };
    let result = |id: &str, passed| UnitResult {
        id: id.to_string(),
        passed,
        seconds: 1.0,
    };

    assert_eq!(
        passed_units(&selection, &[result("ran", true), result("failed", false)]),
        BTreeSet::from(["ran", "unchanged"])
    );
}
