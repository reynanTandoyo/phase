//! Pass times and full run times in the pass store (T-506).

#[path = "support/select_store.rs"]
mod support;

use phase::select::store::{RunTimes, STORE_VERSION};
use serde_json::json;
use std::fs;
use std::thread;
use support::*;

fn run_time(raw: f64, actual: f64, prepare: f64) -> RunTimes {
    RunTimes {
        raw_seconds: raw,
        actual_seconds: actual,
        prepare_seconds: prepare,
    }
}

#[test]
fn seconds_and_run_times_round_trip_through_both_files() {
    for at_end in [true, false] {
        let folder = Folder::with_large_store();
        let mut store = folder.load();
        store.record_pass("a", own("a"));
        store.record_seconds("a", 1.25);
        store.record_seconds("a", 2.5);
        store.record_run_times(run_time(10.0, 12.0, 1.5));
        store.record_run_times(run_time(20.0, 18.0, 0.0));
        assert!(store.is_dirty());

        if at_end {
            store.save().unwrap();
        } else {
            store.add().unwrap();
        }
        assert!(!store.is_dirty());
        assert_eq!(folder.second().exists(), !at_end);

        let loaded = folder.load();
        assert_eq!(loaded, store);
        assert_eq!(loaded.seconds("a"), &[1.25, 2.5]);
        assert_eq!(loaded.usual_seconds("a"), Some(1.875));
        assert_eq!(
            loaded.run_times(),
            &[run_time(10.0, 12.0, 1.5), run_time(20.0, 18.0, 0.0)]
        );
        // PassRecord itself stays unchanged; seconds lives in its own map.
        assert_eq!(loaded.get("a"), Some(&own("a")));
        if at_end {
            let main = folder.main_json();
            assert_eq!(main["version"], STORE_VERSION);
            assert!(main["units"]["a"].get("seconds").is_none());
            assert_eq!(main["seconds"]["a"], json!([1.25, 2.5]));
            assert_eq!(main["run_times"].as_array().unwrap().len(), 2);
        }
    }
}

#[test]
fn median_keeps_last_five_and_ignores_invalid_values() {
    let folder = Folder::new();
    let mut store = folder.load();
    store.record_pass("u", own("u"));
    assert_eq!(store.usual_seconds("u"), None);

    // Invalid values are ignored and do not mark the store dirty.
    store.save().unwrap();
    for bad in [0.0, -0.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        store.record_seconds("u", bad);
    }
    assert!(!store.is_dirty());
    assert_eq!(store.usual_seconds("u"), None);

    // 1..=5 values: median for odd and even counts.
    store.record_seconds("u", 10.0);
    assert_eq!(store.usual_seconds("u"), Some(10.0));
    store.record_seconds("u", 2.0);
    assert_eq!(store.usual_seconds("u"), Some(6.0));
    store.record_seconds("u", 8.0);
    assert_eq!(store.usual_seconds("u"), Some(8.0));
    store.record_seconds("u", 4.0);
    assert_eq!(store.usual_seconds("u"), Some(6.0));
    store.record_seconds("u", 100.0);
    // [10, 2, 8, 4, 100] -> sorted [2, 4, 8, 10, 100] -> median 8.
    assert_eq!(store.seconds("u"), &[10.0, 2.0, 8.0, 4.0, 100.0]);
    assert_eq!(store.usual_seconds("u"), Some(8.0));

    // A 6th value drops the oldest (10.0): [2, 8, 4, 100, 1.0] -> sorted [1, 2, 4, 8, 100].
    store.record_seconds("u", 1.0);
    assert_eq!(store.seconds("u"), &[2.0, 8.0, 4.0, 100.0, 1.0]);
    assert_eq!(store.usual_seconds("u"), Some(4.0));

    // run_times also keeps the last 5 and ignores invalid entries.
    for bad in [
        run_time(0.0, 1.0, 0.0),
        run_time(1.0, -1.0, 0.0),
        run_time(1.0, 1.0, -0.1),
        run_time(f64::NAN, 1.0, 0.0),
        run_time(1.0, f64::INFINITY, 0.0),
    ] {
        store.record_run_times(bad);
    }
    assert!(store.run_times().is_empty());

    for n in 1..=7 {
        let v = f64::from(n);
        store.record_run_times(run_time(v, v * 2.0, v * 0.5));
    }
    assert_eq!(
        store.run_times(),
        &[
            run_time(3.0, 6.0, 1.5),
            run_time(4.0, 8.0, 2.0),
            run_time(5.0, 10.0, 2.5),
            run_time(6.0, 12.0, 3.0),
            run_time(7.0, 14.0, 3.5),
        ]
    );
}

#[test]
fn an_older_store_without_seconds_or_run_times_still_loads() {
    let folder = Folder::new();
    let mut store = folder.load();
    store.record_pass("a", own("a"));
    store.save().unwrap();

    // Remove the optional maps as an older v4 store would not have them.
    let mut main = folder.main_json();
    let obj = main.as_object_mut().unwrap();
    obj.remove("seconds");
    obj.remove("run_times");
    fs::write(folder.main(), main.to_string()).unwrap();

    let mut loaded = folder.load();
    assert_eq!(units(&loaded), ["a"]);
    assert_eq!(loaded.usual_seconds("a"), None);
    assert!(loaded.run_times().is_empty());

    loaded.record_seconds("a", 3.5);
    loaded.record_run_times(run_time(3.5, 4.0, 0.5));
    loaded.save().unwrap();
    let reloaded = folder.load();
    assert_eq!(reloaded.usual_seconds("a"), Some(3.5));
    assert_eq!(reloaded.run_times(), &[run_time(3.5, 4.0, 0.5)]);

    // A v3 store also loads with no times.
    let old_v3 = json!({
        "version": 3,
        "units": {
            "rust:demo:lib": {
                "digest": "d-r",
                "toolchain": "rustc 1.89.0",
                "inputs": { "src/lib.rs": "r1" },
                "at": AT,
                "sha": SHA,
            }
        }
    });
    fs::write(folder.main(), old_v3.to_string()).unwrap();
    let from_v3 = folder.load();
    assert_eq!(units(&from_v3), ["rust:demo:lib"]);
    assert_eq!(from_v3.usual_seconds("rust:demo:lib"), None);
    assert!(from_v3.run_times().is_empty());
}

#[test]
fn two_stores_that_add_at_the_same_time_keep_both() {
    let folder = Folder::with_large_store();
    let mut init = folder.load();
    init.record_pass("shared", own("shared"));
    init.record_seconds("shared", 1.0);
    init.save().unwrap();

    let mut one = folder.load();
    let mut two = folder.load();

    // Both add to the second file concurrently: same unit, different units, and run_times.
    one.record_pass("one", own("one"));
    one.record_seconds("one", 2.0);
    one.record_seconds("shared", 3.0);
    one.record_run_times(run_time(5.0, 6.0, 1.0));

    two.record_pass("two", own("two"));
    two.record_seconds("two", 4.0);
    two.record_seconds("shared", 5.0);
    two.record_run_times(run_time(7.0, 8.0, 2.0));

    one.add().unwrap();
    two.add().unwrap();
    assert!(folder.second().exists());

    let loaded = folder.load();
    assert_eq!(loaded, two);
    assert_eq!(loaded.seconds("one"), &[2.0]);
    assert_eq!(loaded.seconds("two"), &[4.0]);
    assert_eq!(loaded.seconds("shared"), &[1.0, 3.0, 5.0]);
    assert_eq!(loaded.usual_seconds("shared"), Some(3.0));
    assert_eq!(
        loaded.run_times(),
        &[run_time(5.0, 6.0, 1.0), run_time(7.0, 8.0, 2.0)]
    );

    // One writes a new main file while the other still adds from before.
    two.save().unwrap();
    assert!(!folder.second().exists());
    one.record_seconds("shared", 7.0);
    one.add().unwrap();
    let loaded = folder.load();
    assert_eq!(loaded, one);
    assert_eq!(loaded.seconds("shared"), &[1.0, 3.0, 5.0, 7.0]);
}

#[test]
fn concurrent_threads_keep_all_unit_times() {
    let folder = Folder::with_large_store();
    let stores: Vec<_> = (0..4).map(|_| folder.load()).collect();
    thread::scope(|scope| {
        for (run, mut store) in stores.into_iter().enumerate() {
            scope.spawn(move || {
                let id = format!("unit-{run}");
                store.record_pass(&id, own(&id));
                for step in 1..=3 {
                    store.record_seconds(&id, f64::from(run as u32 + step));
                    store.add().unwrap();
                }
            });
        }
    });

    let loaded = folder.load();
    for run in 0..4 {
        let id = format!("unit-{run}");
        let base = f64::from(run as u32);
        assert_eq!(loaded.seconds(&id), &[base + 1.0, base + 2.0, base + 3.0]);
    }
}

#[test]
fn entries_of_units_that_no_longer_exist_are_pruned() {
    let folder = Folder::new();
    let mut store = folder.load();
    store.record_pass("kept", own("kept"));
    store.record_seconds("kept", 2.0);
    // A unit with no pass or failure record is dropped on save.
    store.record_seconds("never-passed", 9.0);
    store.save().unwrap();

    let loaded = folder.load();
    assert_eq!(loaded.usual_seconds("kept"), Some(2.0));
    assert_eq!(loaded.usual_seconds("never-passed"), None);
    assert!(folder.main_json()["seconds"].get("never-passed").is_none());

    // A main file containing a stale entry in `seconds` for a removed unit
    // drops it when loaded and saved.
    let mut main = folder.main_json();
    main["seconds"]["gone"] = json!([1.5, 2.5]);
    fs::write(folder.main(), main.to_string()).unwrap();

    let mut reloaded = folder.load();
    assert_eq!(reloaded.usual_seconds("gone"), None);
    assert_eq!(reloaded.usual_seconds("kept"), Some(2.0));
    // A save without anything new writes nothing.
    reloaded.record_seconds("kept", 2.0);
    reloaded.save().unwrap();
    assert!(folder.main_json()["seconds"].get("gone").is_none());
}

#[test]
fn a_failed_unit_leaves_no_time() {
    let folder = Folder::new();
    let mut store = folder.load();
    store.record_fail("broken");
    store.save().unwrap();

    let loaded = folder.load();
    assert!(loaded.is_failed("broken"));
    assert_eq!(loaded.usual_seconds("broken"), None);
    assert!(loaded.seconds("broken").is_empty());

    // A unit that passed before keeps its prior pass times when it later fails
    // (failing does not erase prior pass history, nor does it add a new time).
    let mut store = loaded;
    store.record_pass("flaky", own("flaky"));
    store.record_seconds("flaky", 4.0);
    store.save().unwrap();

    store.record_fail("flaky");
    store.save().unwrap();
    let reloaded = folder.load();
    assert!(reloaded.is_failed("flaky"));
    assert_eq!(reloaded.usual_seconds("flaky"), Some(4.0));
}
