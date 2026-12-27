#[path = "support/config.rs"]
mod support;

use phase::accepted::{
    ChangeKind, OWNER_ACCEPT_COMMAND, accept_for_start, classify, load_accepted,
};
use phase::config::{PhaseConfig, TestStage, is_valid_stage_name};
use phase::git::Repo;
use std::fs;
use support::*;

fn stages_config(stages: &[TestStage]) -> PhaseConfig {
    let mut config = ok(&with_stages("")).raw;
    config.test_stages = stages.to_vec();
    config
}

/// The keys and kinds of the changes from `old` to `new` stages.
fn stage_changes(old: &[TestStage], new: &[TestStage]) -> Vec<(String, ChangeKind)> {
    classify(&stages_config(old), &stages_config(new))
        .into_iter()
        .map(|change| (change.key, change.kind))
        .collect()
}

#[test]
fn test_select_rust_args_refuse_what_changes_the_tests_or_the_output() {
    let refused = |args: &[&str], reason: &str| {
        let message = failure(&format!(
            "{MINIMAL}[test_select]\nrust_args = {}\n",
            serde_json::to_string(args).unwrap()
        ));
        assert!(message.contains("test_select.rust_args"), "{message}");
        assert!(message.contains(reason), "{args:?}: {message}");
        assert!(message.contains("line 3"), "{args:?}: {message}");
    };

    for entry in [
        "--",
        "-p",
        "-pdemo",
        "--package",
        "--package=demo",
        "--workspace",
        "--all",
        "--exclude",
        "--lib",
        "--bin",
        "--bin=x",
        "--bins",
        "--test",
        "--test=x",
        "--tests",
        "--example",
        "--examples",
        "--bench",
        "--benches",
        "--all-targets",
        "--doc",
        "--no-run",
        "--help",
        "some_test",
    ] {
        refused(&[entry], "change which tests run");
        refused(&["--all-features", entry], "change which tests run");
    }
    for entry in [
        "--message-format",
        "--message-format=json",
        "--manifest-path",
        "--manifest-path=x/Cargo.toml",
        "--target-dir",
        "--target-dir=out",
    ] {
        refused(&[entry], "where phase finds the project or its output");
    }
    refused(&["--all-features", " "], "empty entry");
    // Only the value of the option before it may lack the dash.
    refused(&["--all-features", "a"], "is not an option");
    refused(&["--features", "a", "b"], "is not an option");
    refused(&["--features=a", "b"], "is not an option");
    refused(&["--features"], "needs a value");
    refused(&["--features", "--lib"], "needs a value");
    // A cluster of short options could hide a package.
    refused(&["-vpdemo"], "use the long form");
}

#[test]
fn test_select_unknown_key_and_wrong_type_are_config_errors() {
    let message = failure(&format!("{MINIMAL}[test_select]\nignore_files = []\n"));
    assert!(message.contains("ignore_files"), "{message}");
    let message = failure(&format!(
        "{MINIMAL}[test_select]\ndart_integration_tests = \"yes\"\n"
    ));
    assert!(message.contains("line 3"), "{message}");
}

#[test]
fn test_stages_default_to_empty() {
    let config = ok(MINIMAL);
    assert!(config.raw.test_stages.is_empty());
    assert!(config.test_stages().is_empty());
}

#[test]
fn test_stages_parse_in_the_written_order() {
    let config = ok(&with_stages(TWO_STAGES));
    assert_eq!(
        config.test_stages(),
        [
            TestStage {
                name: "quick".to_owned(),
                cmd: "cargo fmt --check".to_owned(),
            },
            TestStage {
                name: "unit-tests_2".to_owned(),
                cmd: "cargo test --lib".to_owned(),
            },
        ]
    );
    assert_eq!(config.raw.test_cmd.as_deref(), Some("cargo test"));
}

#[test]
fn test_stage_name_rules() {
    for name in ["quick", "Unit_2", "a-b", "9"] {
        assert!(is_valid_stage_name(name), "{name}");
    }
    for name in ["", "two words", "a.b", "a/b", "é", "quick!"] {
        assert!(!is_valid_stage_name(name), "{name}");
    }
}

#[test]
fn test_stage_with_a_bad_name_is_a_config_error_with_its_line() {
    let message = failure(&with_stages(
        "[[test_stages]]\nname = \"quick\"\ncmd = \"x\"\n\n[[test_stages]]\nname = \"two words\"\ncmd = \"y\"\n",
    ));
    assert!(message.contains("`two words`"), "{message}");
    assert!(message.contains("letters, digits"), "{message}");
    assert!(message.contains("line 7"), "{message}");
}

#[test]
fn test_stage_with_an_empty_name_is_a_config_error() {
    for name in ["\"\"", "\"  \""] {
        let message = failure(&with_stages(&format!(
            "[[test_stages]]\nname = {name}\ncmd = \"x\"\n"
        )));
        assert!(message.contains("empty name"), "{message}");
        assert!(message.contains("line 3"), "{message}");
    }
}

#[test]
fn duplicate_test_stage_names_are_a_config_error() {
    let message = failure(&with_stages(
        "[[test_stages]]\nname = \"quick\"\ncmd = \"x\"\n\n[[test_stages]]\nname = \"quick\"\ncmd = \"y\"\n",
    ));
    assert!(message.contains("`quick`"), "{message}");
    assert!(message.contains("more than once"), "{message}");
    assert!(message.contains("line 7"), "{message}");
}

#[test]
fn test_stage_with_an_empty_cmd_is_a_config_error() {
    for cmd in ["\"\"", "\"   \""] {
        let message = failure(&with_stages(&format!(
            "[[test_stages]]\nname = \"quick\"\ncmd = {cmd}\n"
        )));
        assert!(message.contains("`quick` has an empty cmd"), "{message}");
    }
}

#[test]
fn test_stage_needs_both_keys_and_no_others() {
    let message = failure(&with_stages("[[test_stages]]\nname = \"quick\"\n"));
    assert!(message.contains("cmd"), "{message}");
    let message = failure(&with_stages(
        "[[test_stages]]\nname = \"quick\"\ncmd = \"x\"\nparallel = true\n",
    ));
    assert!(message.contains("parallel"), "{message}");
}

#[test]
fn test_stage_cmd_is_not_blocked_in_code_by_itself() {
    // Only test_cmd and build_cmd add a CODE pattern; a quick stage such as
    // `cargo clippy` must stay runnable in CODE.
    let config = ok(&with_stages(
        "[[test_stages]]\nname = \"lint\"\ncmd = \"cargo clippy --all-targets\"\n",
    ));
    assert!(
        config
            .blocked_in_code_match("cargo clippy --all-targets")
            .is_none()
    );
}

#[test]
fn unchanged_test_stages_are_no_change() {
    let stages = [stage("quick", "cargo fmt --check")];
    assert!(stage_changes(&stages, &stages).is_empty());
}

#[test]
fn every_test_stages_change_is_loosening() {
    let quick = stage("quick", "cargo fmt --check");
    let unit = stage("unit", "cargo test --lib");

    // Added.
    assert_eq!(
        stage_changes(std::slice::from_ref(&quick), &[quick.clone(), unit.clone()]),
        [("test_stages.unit".to_owned(), ChangeKind::Loosening)]
    );
    // Removed.
    assert_eq!(
        stage_changes(&[quick.clone(), unit.clone()], std::slice::from_ref(&quick)),
        [("test_stages.unit".to_owned(), ChangeKind::Loosening)]
    );
    // Command changed.
    assert_eq!(
        stage_changes(std::slice::from_ref(&quick), &[stage("quick", "cargo fmt")]),
        [("test_stages.quick".to_owned(), ChangeKind::Loosening)]
    );
    // Renamed: the old name is removed and the new one added.
    assert_eq!(
        stage_changes(
            std::slice::from_ref(&quick),
            &[stage("fast", "cargo fmt --check")]
        ),
        [
            ("test_stages.fast".to_owned(), ChangeKind::Loosening),
            ("test_stages.quick".to_owned(), ChangeKind::Loosening),
        ]
    );
    // Reordered.
    assert_eq!(
        stage_changes(&[quick.clone(), unit.clone()], &[unit, quick]),
        [("test_stages".to_owned(), ChangeKind::Loosening)]
    );
}

#[test]
fn a_test_stages_change_refuses_phase_start_until_the_owner_accepts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .expect("run git init");
    assert!(status.success(), "git init failed");
    let repo = Repo::discover(dir.path()).expect("discover repo");

    let base = with_stages("");
    fs::write(dir.path().join("phase.toml"), &base).expect("write phase.toml");
    accept_for_start(&repo).expect("first accept");

    fs::write(dir.path().join("phase.toml"), with_stages(TWO_STAGES)).expect("write phase.toml");
    let error = accept_for_start(&repo).expect_err("a new stage must wait for the owner");
    assert_eq!(error.code(), "gate_refused", "{error}");
    let message = error.to_string();
    assert!(message.contains("test_stages.quick"), "{message}");
    assert!(message.contains("test_stages.unit-tests_2"), "{message}");
    assert!(error.fixes().iter().any(|fix| fix == OWNER_ACCEPT_COMMAND));
    let accepted = load_accepted(&repo)
        .expect("load accepted")
        .expect("accepted config");
    assert!(
        accepted.test_stages().is_empty(),
        "the accepted copy keeps the old stages"
    );
}
