//! The next group check contains tasks that passed but have not landed yet
//! (T-518, GitHub #90).
//!
//! The real `phase` runs with a fake `cargo` that counts its calls. Some tests
//! write the marker of the waiting task themselves, so nothing depends on time.

#[path = "support/land_lab.rs"]
mod lab;
#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use lab::*;
use std::fs;
use support1::*;

#[test]
fn a_task_that_waits_for_a_clean_main_is_part_of_the_next_group() {
    let lab = Lab::new(&[
        ("T-001", Some("one.rs")),
        ("T-002", Some("two.rs")),
        ("T-003", Some("three.rs")),
    ]);
    lab.block("T-002");
    let first = lab.start_behind_dirty_main("T-001", "one.rs");
    assert_eq!(lab.calls(), ["T-001"]);

    let holder = lab.check_line().acquire("T-009", |_| {}).unwrap();
    let mut group = lab.start_in_line(&["T-002", "T-003"]);
    drop(holder);
    wait_until("check of the group", || lab.calls().len() == 2);

    // The commit on main makes T-001 rebase, so it lands with another SHA than
    // the one that was checked.
    lab.env.commit_on_main("notes.txt", "notes\n", "notes");
    fs::remove_file(lab.main_file("one.rs")).unwrap();
    first.landed();
    lab.release("T-002");
    let leader = group.remove(0).landed();
    assert!(
        leader.contains("Checking T-001, T-002 and T-003 together ("),
        "{leader}"
    );
    group.remove(0).landed();

    assert_eq!(lab.calls(), ["T-001", "T-002"]);
    assert_eq!(lab.landed().first().map(String::as_str), Some("T-001"));
    for task in ["T-002", "T-003"] {
        let details = lab.journal(task);
        assert_eq!(details["land_check"]["status"], "reused", "{task}");
        assert_eq!(
            details["checked_with"],
            serde_json::json!(["T-001", "T-002", "T-003"]),
            "{task}"
        );
    }
    lab.assert_no_leftovers();
}

#[test]
fn a_waiting_task_whose_process_died_is_left_out() {
    let lab = Lab::new(&[("T-001", Some("one.rs")), ("T-002", Some("two.rs"))]);
    let mut first = lab.start_behind_dirty_main("T-001", "one.rs");
    first.child.kill().unwrap();
    first.child.wait().unwrap();
    assert!(lab.marker("T-001").is_some());

    let stderr = lab.start("T-002").landed();
    assert!(stderr.contains("Running land check ("), "{stderr}");
    assert!(lab.journal("T-002").get("checked_with").is_none());
    assert_eq!(lab.calls(), ["T-001", "T-002"]);
    lab.assert_no_leftovers();
}

/// Lets T-001 and T-002 check together while T-009 has a waiting marker, and
/// returns the output of T-001, which leads.
fn land_two_beside_waiting(lab: &Lab, base: &str, before_check: impl FnOnce()) -> String {
    let holder = lab.check_line().acquire("T-008", |_| {}).unwrap();
    let mut lands = lab.start_in_line(&["T-001", "T-002"]);
    lab.write_waiting_marker("T-009", base, "T-001");
    before_check();
    drop(holder);
    let leader = lands.remove(0).landed();
    lands.remove(0).landed();

    for task in ["T-001", "T-002"] {
        assert_eq!(
            lab.journal(task)["checked_with"],
            serde_json::json!(["T-001", "T-002"]),
            "{task}"
        );
    }
    // Its own process removes the marker, and nobody writes it a result.
    assert!(lab.marker("T-009").is_some());
    fs::remove_file(lab.marker_path("T-009")).unwrap();
    lab.assert_no_leftovers();
    leader
}

fn lab_with_waiting(file: &str) -> Lab {
    Lab::new(&[
        ("T-001", Some("one.rs")),
        ("T-002", Some("two.rs")),
        ("T-009", Some(file)),
    ])
}

#[test]
fn a_waiting_task_that_is_already_on_main_is_left_out() {
    let lab = lab_with_waiting("nine.rs");
    let base = lab.env.main_sha();
    let leader = land_two_beside_waiting(&lab, &base, || {
        git(lab.env.root(), &["merge", "--ff-only", "t-009"]);
    });
    assert!(
        leader.contains("Checking T-001 and T-002 together ("),
        "{leader}"
    );
    assert_eq!(lab.calls(), ["T-001"]);
}

#[test]
fn a_waiting_task_that_conflicts_with_the_leader_is_left_out() {
    let lab = lab_with_waiting("nine.rs");
    lab.commit("T-009", "one.rs", "// not what T-001 adds\n");
    let base = lab.env.main_sha();
    let leader = land_two_beside_waiting(&lab, &base, || {});
    assert!(
        leader.contains("Checking T-001 and T-002 together ("),
        "{leader}"
    );
    assert_eq!(lab.calls(), ["T-001"]);
}

#[test]
fn a_waiting_task_that_breaks_gets_no_failure_and_the_rest_is_judged_again() {
    let lab = lab_with_waiting(CLASH[0]);
    lab.commit("T-009", CLASH[1], "// clashes with left.rs\n");
    let base = lab.env.main_sha();
    let leader = land_two_beside_waiting(&lab, &base, || {});
    assert!(
        leader.contains("Checking T-009, T-001 and T-002 together ("),
        "{leader}"
    );
    assert!(
        leader.contains("T-009 passed before but breaks on the current main"),
        "{leader}"
    );
}
