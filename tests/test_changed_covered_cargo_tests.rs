//! Which `cargo test` task checks a run of `phase test-changed` reports to the
//! `phase run test` around it (T-386, DEC-071, DEC-087).

#[path = "support/covered_run.rs"]
mod covered_run;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;

use covered_run::RunTest;
use support1::*;

#[test]
fn cargo_checks_are_covered_by_a_real_run() {
    let env = RunTest::new();
    let project = Project::new();
    let covered = [
        "cargo test",
        "cargo test --workspace",
        "cargo test --lib && cargo test -p demo --test a_test --test b_test",
    ];
    let open = [
        "cargo test uses_a",
        "cargo test --test a_test -- --nocapture",
        "cargo test --release",
        "cargo clippy && cargo test",
    ];
    let checks = [covered.as_slice(), &open].concat();
    let file = env.lists(&project.repo.phase_dir(), &checks);

    let report = project.run(&args()).expect("run");

    assert_eq!(ids(&report, "results").len(), all_units().len());
    file.assert_added(&report, &covered);
}

#[test]
fn a_cargo_check_that_does_not_repeat_the_rust_args_is_covered() {
    let env = RunTest::new();
    let project = Project::new();
    write(
        project.root(),
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\nrust_args = [\"--all-features\"]\n",
    );
    let covered = [
        "cargo test --test a_test",
        "cargo test --all-features --test '*_test'",
    ];
    let open = ["cargo test --locked --test a_test"];
    let checks = [covered.as_slice(), &open].concat();
    let file = env.lists(&project.repo.phase_dir(), &checks);

    let report = project.run(&args()).expect("run");

    file.assert_added(&report, &covered);
}
