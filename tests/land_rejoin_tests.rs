//! Tasks whose group check became void are checked again together, not one by
//! one (T-519, GitHub #90).
//!
//! The real `phase` runs with a fake `cargo` that counts its calls. Tests hold
//! the two lines themselves, so the order of events never depends on time.

#[path = "support/land_lab.rs"]
mod lab;
#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use lab::*;
use phase::queue::LandGuard;
use std::fs;
use support2::*;

const AGAIN: &str = "Checking again together with the waiting tasks: ";

/// Lets `tasks` pass one shared check, led by the first, and returns them while
/// they wait for the land lock, with the guard that holds it.
fn pass_together(lab: &Lab, tasks: &[&str]) -> (Vec<Land>, LandGuard) {
    let land_holder = lab.land_line().acquire("T-009", |_| {}).unwrap();
    let check_holder = lab.check_line().acquire("T-009", |_| {}).unwrap();
    let lands = lab.start_in_line(tasks);
    drop(check_holder);
    lab.wait_for_land_line(tasks.len());
    assert_eq!(lab.calls(), tasks[..1]);
    (lands, land_holder)
}

/// A commit made by hand in a crate that no task changes.
fn commit_other_crate(lab: &Lab, file: &str) {
    fs::create_dir_all(lab.env.root().join("crates/other/src")).unwrap();
    lab.env.commit_on_main(
        "crates/other/Cargo.toml",
        &format!("[package]\nname = \"other\"\nversion = \"0.1.0\"\n# {file}\n"),
        "other crate",
    );
    let path = format!("crates/other/src/{file}");
    lab.env.commit_on_main(&path, "// by hand\n", file);
}

fn sorted_checked_with(details: &serde_json::Value) -> Vec<String> {
    let mut tasks: Vec<String> = serde_json::from_value(details["checked_with"].clone()).unwrap();
    tasks.sort();
    tasks
}

#[test]
fn a_void_group_lands_after_exactly_one_more_check() {
    let tasks = ["T-001", "T-002", "T-003"];
    let lab = Lab::new(&[
        (tasks[0], Some("one.rs")),
        (tasks[1], Some("two.rs")),
        (tasks[2], Some("three.rs")),
    ]);
    let (lands, land_holder) = pass_together(&lab, &tasks);
    commit_other_crate(&lab, "lib.rs");
    drop(land_holder);
    for land in lands {
        let output = land.landed();
        assert_eq!(output.matches(AGAIN).count(), 1, "{output}");
        assert!(!output.contains("Repeating land check"), "{output}");
    }

    assert_eq!(lab.calls().len(), 2, "{:?}", lab.calls());
    let mut runs = 0;
    for task in tasks {
        let details = lab.journal(task);
        let check = &details["land_check"];
        assert_eq!(check["status"], "repeated", "{task}");
        let reason = check["reason"].as_str().unwrap();
        assert!(reason.contains("crates/other/"), "{reason}");
        assert_eq!(sorted_checked_with(&details), tasks, "{task}");
        runs += check["runs"].as_u64().unwrap();
    }
    assert_eq!(runs, 2);
    lab.assert_no_leftovers();
}

#[test]
fn after_two_rounds_the_check_runs_under_the_land_lock() {
    let tasks = ["T-001", "T-002"];
    let lab = Lab::new(&[(tasks[0], Some("one.rs")), (tasks[1], Some("two.rs"))]);
    let (lands, mut land_holder) = pass_together(&lab, &tasks);
    for task in tasks {
        lab.block(task);
    }
    commit_other_crate(&lab, "round0.rs");

    for round in 1..=2 {
        drop(land_holder);
        // Both are in the group that is checked now, so the land line is free.
        wait_until("next shared check", || lab.calls().len() == 1 + round);
        land_holder = lab.land_line().acquire("T-009", |_| {}).unwrap();
        for task in tasks {
            lab.release(task);
        }
        lab.wait_for_land_line(2);
        commit_other_crate(&lab, &format!("round{round}.rs"));
        if round < 2 {
            for task in tasks {
                lab.block_again(task);
            }
        }
    }
    drop(land_holder);

    for land in lands {
        let output = land.landed();
        assert_eq!(output.matches(AGAIN).count(), 2, "{output}");
        assert_eq!(output.matches("Repeating land check: ").count(), 1);
    }
    // Three shared checks, then each task alone.
    assert_eq!(lab.calls().len(), 5, "{:?}", lab.calls());
    let mut runs = 0;
    for task in tasks {
        let details = lab.journal(task);
        assert_eq!(details["land_check"]["status"], "repeated", "{task}");
        assert!(details.get("checked_with").is_none(), "{details}");
        runs += details["land_check"]["runs"].as_u64().unwrap();
    }
    assert_eq!(runs, 5);
    lab.assert_no_leftovers();
}

#[test]
fn a_task_that_fails_in_the_second_check_gets_the_error_and_the_others_land() {
    let tasks = ["T-001", "T-002", "T-003"];
    let lab = Lab::new(&[
        (tasks[0], Some("one.rs")),
        (tasks[1], Some(CLASH[0])),
        (tasks[2], Some("three.rs")),
    ]);
    let (mut lands, land_holder) = pass_together(&lab, &tasks);
    let other = format!("crates/app/src/{}", CLASH[1]);
    lab.env
        .commit_on_main(&other, "// clashes\n", "the other half");
    drop(land_holder);

    let (ok, output) = lands.remove(1).finish();
    assert!(!ok, "{output}");
    assert!(output.contains(AGAIN), "{output}");
    assert!(output.contains("nothing was merged"), "{output}");
    for land in lands {
        land.landed();
    }

    let mut landed = lab.landed();
    landed.sort();
    assert_eq!(landed, ["T-001", "T-003"]);
    assert!(!lab.main_file(CLASH[0]).exists());
    lab.assert_no_leftovers();
}

#[test]
fn an_own_land_check_cmd_repeats_under_the_lock() {
    let tasks = ["T-001", "T-002"];
    let lab = Lab::new(&[(tasks[0], Some("one.rs")), (tasks[1], Some("two.rs"))]);
    let log = lab.env.tmp.path().join("own-check.log");
    let script = install_count_script(lab.env.tmp.path(), &log);
    lab.env.set_land_check(&script);

    let land_holder = lab.land_line().acquire("T-009", |_| {}).unwrap();
    let lands: Vec<Land> = tasks.iter().map(|task| lab.start(task)).collect();
    lab.wait_for_land_line(2);
    assert_eq!(count_lines(&log), 2);
    commit_other_crate(&lab, "lib.rs");
    drop(land_holder);
    for land in lands {
        let output = land.landed();
        assert!(output.contains("Repeating land check: "), "{output}");
        assert!(!output.contains(AGAIN), "{output}");
    }

    assert_eq!(count_lines(&log), 4);
    assert!(lab.calls().is_empty());
    for task in tasks {
        assert_eq!(lab.journal(task)["land_check"]["status"], "repeated");
    }
}
