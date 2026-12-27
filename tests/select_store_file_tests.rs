//! The two files of the pass store (T-382): the form of the main file, the

#[path = "support/select_store.rs"]
mod support;

use phase::git::Repo;
use phase::select::Stack;
use phase::select::store::{PassStore, listed_files};
use phase::select::trace::env_snapshot;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::process::Command;
use std::thread;
use support::*;

// ----------------------------------------------------------- the second file

#[test]
fn a_run_adds_one_line_per_change_and_its_end_writes_the_main_file() {
    let folder = Folder::with_large_store();
    let main = fs::read(folder.main()).unwrap();
    let mut store = folder.load();
    let env = env_snapshot([("MODE", "test")]);
    let mut a = own("a");
    if let Some(trace) = &mut a.trace {
        trace.env = env.digest.clone();
    }

    store.record_env(&env);
    store.record_pass("a", a.clone());
    assert!(store.is_dirty());
    store.add().unwrap();
    assert!(!store.is_dirty());
    store.record_fail("b");
    store.mark_serial("a");
    store.record_test_list(Stack::Js, "web", list("web/a.js"));
    store.add().unwrap();
    // Without a change there is nothing to add.
    store.add().unwrap();

    assert_eq!(fs::read(folder.main()).unwrap(), main);
    let text = fs::read_to_string(folder.second()).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["id"], folder.main_json()["id"]);
    let changes: Vec<&String> = lines[1..]
        .iter()
        .flat_map(|line| line["change"].as_object().unwrap().keys())
        .collect();
    assert_eq!(changes, ["env", "pass", "fail", "serial", "list"]);

    let loaded = folder.load();
    assert_eq!(loaded, store);
    assert_eq!(units(&loaded), ["a", "base"]);
    assert_eq!(loaded.get("a"), Some(&a));
    assert_eq!(loaded.env(&env.digest), Some(&env.vars));
    assert!(loaded.is_failed("b"));
    assert!(loaded.is_serial("a"));
    assert_eq!(loaded.test_list(Stack::Js, "web"), Some(&list("web/a.js")));

    // The same environment is not written a second time.
    store.record_env(&env);
    store.record_pass("a", a);
    store.clear_serial("a");
    store.add().unwrap();
    let text = fs::read_to_string(folder.second()).unwrap();
    assert_eq!(text.matches("\"env\":{").count(), 1, "{text}");
    assert!(!folder.load().is_serial("a"));

    store.save().unwrap();
    assert!(!folder.second().exists());
    assert_ne!(fs::read(folder.main()).unwrap(), main);
    assert_eq!(folder.load(), store);

    // A run that changes nothing writes nothing.
    let main = fs::read(folder.main()).unwrap();
    folder.load().save().unwrap();
    assert_eq!(fs::read(folder.main()).unwrap(), main);
}

#[test]
fn a_cut_last_line_is_ignored_and_replaced() {
    let folder = Folder::with_large_store();
    let mut store = folder.load();
    store.record_pass("a", own("a"));
    store.add().unwrap();
    let start = fs::read(folder.second()).unwrap().len();
    store.record_pass("b", own("b"));
    store.add().unwrap();
    let whole = fs::read(folder.second()).unwrap();
    let main = fs::read(folder.main()).unwrap();

    let middle = (start + whole.len()) / 2;
    let mut tails: Vec<Vec<u8>> = [start + 1, middle, whole.len() - 1]
        .iter()
        .map(|end| whole[start..*end].to_vec())
        .collect();
    // What a power cut can leave of a line.
    tails.push(b"\0\0\0\0".to_vec());
    tails.push(b"\0\0\0\0\n".to_vec());
    // A line with a number that no row has.
    let unknown = String::from_utf8(whole[start..].to_vec()).unwrap();
    let unknown = unknown.replace("\"inputs\":0", "\"inputs\":99");
    assert_ne!(unknown.as_bytes(), &whole[start..]);
    tails.push(unknown.into_bytes());

    for tail in tails {
        let shown = String::from_utf8_lossy(&tail).into_owned();
        fs::write(folder.second(), [&whole[..start], &tail].concat()).unwrap();
        let mut store = folder.load();
        assert_eq!(units(&store), ["a", "base"], "{shown}");

        // The next lines take its place, with rows of their own.
        store.record_pass("c", own("c"));
        store.add().unwrap();
        store.record_pass("d", own("d"));
        store.add().unwrap();
        let loaded = folder.load();
        assert_eq!(loaded, store, "{shown}");
        assert_eq!(units(&loaded), ["a", "base", "c", "d"], "{shown}");
        assert_eq!(loaded.get("d"), Some(&own("d")), "{shown}");
        assert_eq!(fs::read(folder.main()).unwrap(), main, "{shown}");
    }
}

#[test]
fn a_cut_first_line_starts_the_second_file_again() {
    let folder = Folder::with_large_store();
    fs::write(folder.second(), "{\"version\":4,\"id\":\"1").unwrap();
    let mut store = folder.load();
    assert_eq!(units(&store), ["base"]);
    store.record_pass("a", own("a"));
    store.add().unwrap();
    assert_eq!(units(&folder.load()), ["a", "base"]);
}

#[test]
fn a_second_file_of_an_older_main_file_is_ignored() {
    let folder = Folder::with_large_store();
    let mut store = folder.load();
    store.record_pass("a", own("a"));
    store.add().unwrap();
    let old = fs::read(folder.second()).unwrap();
    store.record_fail("a");
    store.save().unwrap();

    // As if phase had stopped after writing the main file.
    fs::write(folder.second(), &old).unwrap();
    let loaded = folder.load();
    assert_eq!(loaded, store);
    assert!(loaded.is_failed("a"), "a must not pass again");

    store.record_pass("b", own("b"));
    store.add().unwrap();
    let loaded = folder.load();
    assert_eq!(loaded, store);
    assert_eq!(units(&loaded), ["b", "base"]);

    // Without a main file nothing is known.
    fs::remove_file(folder.main()).unwrap();
    assert!(folder.load().is_empty());
}

#[test]
fn the_answers_of_the_runners_are_read_from_both_files() {
    let dir = tempfile::tempdir().unwrap();
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    let phase_dir = Repo::discover(dir.path()).unwrap().phase_dir();
    let files = |file: &str| BTreeSet::from([file.to_string()]);

    let mut store = PassStore::load(&phase_dir).unwrap();
    store.record_pass("base", record(shared_files(500).into()));
    store.record_test_list(Stack::Js, "web", list("web/a.js"));
    store.record_test_list(Stack::Js, "app", list("app/a.js"));
    store.save().unwrap();
    store.record_test_list(Stack::Js, "web", list("web/b.js"));
    store.record_test_list(Stack::Python, "", list("test_a.py"));
    store.add().unwrap();

    let second = PassStore::path_in(&phase_dir).with_extension("added.jsonl");
    assert!(second.exists());
    assert_eq!(
        listed_files(dir.path(), Stack::Js),
        BTreeMap::from([
            ("app".to_string(), files("app/a.js")),
            ("web".to_string(), files("web/b.js")),
        ])
    );
    assert_eq!(
        listed_files(dir.path(), Stack::Python),
        BTreeMap::from([(String::new(), files("test_a.py"))])
    );
}

// ------------------------------------------------------- several runs at once

#[test]
fn two_runs_keep_each_others_records() {
    let folder = Folder::with_large_store();
    let mut one = folder.load();
    let mut two = folder.load();

    // Both give the same numbers to different rows.
    one.record_pass("one-1", own("one-1"));
    two.record_pass("two-1", own("two-1"));
    one.add().unwrap();
    two.add().unwrap();
    assert_eq!(two.get("one-1"), Some(&own("one-1")));
    one.record_pass("one-2", own("one-2"));
    one.add().unwrap();
    assert_eq!(folder.load(), one);

    // A new main file: `one` has to notice it.
    two.save().unwrap();
    assert!(!folder.second().exists());
    one.record_fail("two-1");
    one.record_pass("one-3", own("one-3"));
    one.add().unwrap();
    two.record_pass("two-2", own("two-2"));
    two.add().unwrap();

    let stored = folder.load();
    assert_eq!(stored, two);
    let all = ["base", "one-1", "one-2", "one-3", "two-2"];
    assert_eq!(units(&stored), all);
    for unit in &all[1..] {
        assert_eq!(stored.get(unit), Some(&own(unit)), "{unit}");
    }
    assert!(stored.is_failed("two-1"));

    // The later result of a unit counts.
    two.record_pass("two-1", own("two-1"));
    two.save().unwrap();
    one.save().unwrap();
    assert!(!folder.load().is_failed("two-1"));
    assert_eq!(folder.load(), one);
}

#[test]
fn runs_that_write_at_the_same_time_lose_nothing() {
    let folder = Folder::with_large_store();
    let unit = |run: usize, n: usize| format!("{run}-{n}");
    let stores: Vec<PassStore> = (0..4).map(|_| folder.load()).collect();
    thread::scope(|scope| {
        for (run, mut store) in stores.into_iter().enumerate() {
            scope.spawn(move || {
                for n in 0..8 {
                    store.record_pass(&unit(run, n), own(&unit(run, n)));
                    if n % 4 == 3 {
                        store.save().unwrap();
                    } else {
                        store.add().unwrap();
                    }
                }
            });
        }
    });

    let stored = folder.load();
    assert_eq!(stored.len(), 4 * 8 + 1);
    for run in 0..4 {
        for n in 0..8 {
            let unit = unit(run, n);
            assert_eq!(stored.get(&unit), Some(&own(&unit)), "{unit}");
        }
    }
}
