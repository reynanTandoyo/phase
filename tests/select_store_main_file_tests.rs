//! The two files of the pass store (T-382): the form of the main file, the

#[path = "support/select_store.rs"]
mod support;

use phase::select::Stack;
use phase::select::store::{Observations, PassRecord, STORE_VERSION, TRACER_ONLY_FAILURE_REASON};
use phase::select::trace::Observation;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use support::*;

/// `a.js` and three files below `node_modules`, one of them outside the
/// repository.
fn with_packages() -> PassRecord {
    record(Observations::from_iter([
        (Observation::Read("a.js".to_string()), "a1".to_string()),
        (
            Observation::Read("node_modules/x/index.js".to_string()),
            "x1".to_string(),
        ),
        (
            Observation::Listed("web/node_modules".to_string()),
            "l1".to_string(),
        ),
        (
            Observation::Read("abs:C:/tools/node_modules/y.js".to_string()),
            "y1".to_string(),
        ),
    ]))
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}

// ------------------------------------------------------------- the main file

#[test]
fn a_file_of_the_old_version_is_read_and_written_in_the_new_form() {
    let folder = Folder::new();
    let old = json!({
        "version": 3,
        "units": {
            "js:web/a.test.js": {
                "digest": "d-a",
                "toolchain": "node v24.1.0",
                "inputs": { "web/a.test.js": "a1" },
                "trace": {
                    "observations": [
                        { "observation": { "read": "web/a.test.js" }, "digest": "a1" },
                        { "observation": { "listed": "web" }, "digest": "l1" },
                        { "observation": { "absent": "web/a.ts" }, "digest": "absent" },
                        { "observation": { "written": "web/out.log" }, "digest": "output" },
                    ],
                    "env": "env-1",
                    "untraceable": "why not",
                    "phase_version": "1.12.0",
                },
                "at": AT,
                "sha": SHA,
            },
            "rust:demo:lib": {
                "digest": "d-r",
                "toolchain": "rustc 1.89.0",
                "inputs": { "src/lib.rs": "r1" },
                "at": AT,
                "sha": SHA,
            },
        },
        "failed": ["js:web/b.test.js"],
        "serial_units": ["js:web/a.test.js"],
        "envs": { "env-1": { "PATH": "0123456789abcdef" } },
        "lists": { "js:web": list("web/a.test.js") },
    });
    fs::write(folder.main(), old.to_string()).unwrap();

    let before = folder.load();
    assert_eq!(units(&before), ["js:web/a.test.js", "rust:demo:lib"]);
    let traced = before.get("js:web/a.test.js").unwrap();
    let trace = traced.trace.as_ref().unwrap();
    assert_eq!(trace.observations.len(), 4);
    assert_eq!(
        trace.observations[&Observation::Listed("web".to_string())],
        "l1"
    );
    assert_eq!(trace.untraceable.as_deref(), Some("why not"));
    assert!(before.is_failed("js:web/b.test.js"));
    assert!(before.is_serial("js:web/a.test.js"));
    assert_eq!(before.env("env-1").unwrap()["PATH"], "0123456789abcdef");
    assert_eq!(
        before.test_list(Stack::Js, "web"),
        Some(&list("web/a.test.js"))
    );
    assert!(!before.is_dirty());

    // Adding one unit is enough to replace the file, and nothing gets lost.
    let mut store = before.clone();
    store.record_pass("js:web/c.test.js", own("c"));
    store.add().unwrap();
    assert_eq!(folder.main_json()["version"], STORE_VERSION);
    assert!(!folder.second().exists());
    let after = folder.load();
    assert_eq!(after, store);
    for unit in units(&before) {
        assert_eq!(after.get(unit), before.get(unit), "{unit}");
    }
    assert_eq!(after.failed(), before.failed());
    assert_eq!(after.serial(), before.serial());
    assert_eq!(after.envs(), before.envs());

    // So is the end of a run in which nothing changed.
    fs::write(folder.main(), old.to_string()).unwrap();
    folder.load().save().unwrap();
    assert_eq!(folder.main_json()["version"], STORE_VERSION);
    assert_eq!(folder.load(), before);
}

#[test]
fn every_kind_of_record_comes_back_from_both_files() {
    let everything = Observations::from_iter([
        (Observation::Read("a.js".to_string()), "a1".to_string()),
        (Observation::Written("a.js".to_string()), "output".into()),
        (Observation::Listed(String::new()), "l1".to_string()),
        (Observation::Absent("a.js".to_string()), "absent".into()),
        (
            Observation::Read("abs:C:\\Größe \"1\"\nx".to_string()),
            "len:1".to_string(),
        ),
    ]);
    let mut untraceable = record(everything);
    if let Some(trace) = &mut untraceable.trace {
        trace.untraceable = Some("fails only under the tracer".to_string());
        trace.phase_version = Some("1.13.0".to_string());
        trace.ignored = BTreeSet::from(["node_modules/".to_string()]);
    }
    let untraced = PassRecord {
        trace: None,
        inputs: BTreeMap::new(),
        ..own("x")
    };
    let records = [
        ("untraceable", untraceable),
        ("untraced", untraced),
        ("saw nothing", record(Observations::default())),
        ("other", own("other")),
    ];

    for at_end in [true, false] {
        let folder = Folder::with_large_store();
        let mut store = folder.load();
        for (unit, record) in &records {
            store.record_pass(unit, record.clone());
        }
        if at_end {
            store.save().unwrap();
        } else {
            store.add().unwrap();
        }
        assert_eq!(folder.second().exists(), !at_end);
        let loaded = folder.load();
        assert_eq!(loaded, store);
        for (unit, record) in &records {
            assert_eq!(loaded.get(unit), Some(record), "{unit}, {at_end}");
        }
    }
}

#[test]
fn units_that_observed_the_same_share_one_set() {
    let folder = Folder::new();
    let mut store = folder.load();
    store.record_pass("a", record(shared_files(50).into()));
    store.record_pass("b", record(shared_files(50).into()));
    store.save().unwrap();

    let main = folder.main_json();
    // One set for the static inputs of both and one for their observations.
    assert_eq!(main["tables"]["sets"].as_array().unwrap().len(), 2);
    assert_eq!(main["tables"]["paths"].as_array().unwrap().len(), 51);
    assert_eq!(
        main["units"]["a"]["trace"]["observations"],
        main["units"]["b"]["trace"]["observations"]
    );
    assert_eq!(folder.load(), store);
}

#[test]
fn nothing_is_stored_for_an_ignored_folder() {
    let folder = Folder::new();
    let mut store = folder.load();
    let mut pass = with_packages();
    // The second entry matches nothing that the first one does not, and the
    // third one nothing at all.
    pass.leave_out(&strings(&["node_modules/", "node_modules/x/", "docs/"]));
    store.record_pass("a", pass);
    store.save().unwrap();

    let loaded = folder.load();
    assert_eq!(loaded, store);
    let trace = loaded.get("a").unwrap().trace.as_ref().unwrap();
    let seen: Vec<&str> = trace.observations.keys().map(Observation::path).collect();
    assert_eq!(seen, ["a.js", "abs:C:/tools/node_modules/y.js"]);
    assert_eq!(trace.ignored, BTreeSet::from(["node_modules/".to_string()]));
    let text = fs::read_to_string(folder.main()).unwrap();
    assert!(!text.contains("node_modules/x"), "{text}");
    assert!(!text.contains("web/node_modules"), "{text}");
}

#[test]
fn a_record_without_ignored_paths_stays_as_it_is() {
    let mut pass = with_packages();
    pass.leave_out(&[]);
    pass.leave_out(&strings(&["docs/"]));
    assert_eq!(pass, with_packages());

    // Its one observation tells when to try the tracer again.
    let mut tracer_only = read("tests/a.js", "a1");
    if let Some(trace) = &mut tracer_only.trace {
        trace.untraceable = Some(TRACER_ONLY_FAILURE_REASON.to_string());
    }
    let before = tracer_only.clone();
    tracer_only.leave_out(&strings(&["tests/"]));
    assert_eq!(tracer_only, before);
}

#[test]
fn leaving_out_ignored_paths_does_not_lift_a_serial_mark() {
    let mut store = Folder::new().load();
    store.record_pass("a", with_packages());
    store.mark_serial("a");

    let mut pass = with_packages();
    pass.leave_out(&strings(&["node_modules/"]));
    store.record_pass("a", pass);
    assert!(store.is_serial("a"));
    store.record_pass("a", with_packages());
    assert!(store.is_serial("a"));

    let mut other = own("a");
    other.leave_out(&strings(&["node_modules/"]));
    store.record_pass("a", other);
    assert!(!store.is_serial("a"));
}

#[test]
fn writing_the_main_file_drops_what_no_unit_uses() {
    let folder = Folder::with_large_store();
    let mut store = folder.load();
    store.record_pass("a", read("src/old.js", "old blob"));
    store.record_pass("b", read("src/kept.js", "kept blob"));
    store.save().unwrap();
    let has = |text: &str| fs::read_to_string(folder.main()).unwrap().contains(text);
    assert!(has("src/old.js") && has("old blob"));

    // The second file only grows; the row stays until the end of the run.
    store.record_pass("a", read("src/new.js", "new blob"));
    store.add().unwrap();
    assert!(has("src/old.js"));

    store.save().unwrap();
    assert!(!has("src/old.js") && !has("old blob"));
    assert!(has("src/new.js") && has("new blob"));
    assert!(has("src/kept.js") && has("kept blob"));
    assert_eq!(folder.load(), store);

    // A unit that fails takes its rows with it.
    store.record_fail("a");
    store.save().unwrap();
    assert!(!has("src/new.js"));
    assert!(folder.load().is_failed("a"));
}

#[test]
fn a_main_file_that_refers_to_missing_rows_is_corrupt() {
    let folder = Folder::new();
    let mut store = folder.load();
    store.record_pass("a", own("a"));
    store.save().unwrap();
    let good = folder.main_json();

    let mut no_set = good.clone();
    no_set["units"]["a"]["inputs"] = json!(9);
    let mut no_path = good.clone();
    no_path["tables"]["seen"][0][1] = json!(9);
    let mut no_kind = good.clone();
    no_kind["tables"]["seen"][0][0] = json!(9);
    let mut no_row = good.clone();
    no_row["tables"]["sets"][0] = json!([0, 9]);
    let mut half_a_pair = good.clone();
    half_a_pair["tables"]["sets"][0] = json!([0]);
    let mut endless = good.clone();
    endless["tables"]["sets"][0] = json!([usize::MAX, usize::MAX]);
    for bad in [no_set, no_path, no_kind, no_row, half_a_pair, endless] {
        fs::write(folder.main(), bad.to_string()).unwrap();
        assert!(folder.load().is_empty(), "{bad}");
    }

    // Written by hand, with other spaces and another order, it is still good.
    fs::write(folder.main(), format!(" {good:#}")).unwrap();
    let mut store = folder.load();
    assert_eq!(units(&store), ["a"]);
    store.record_pass("b", own("b"));
    store.add().unwrap();
    assert_eq!(units(&folder.load()), ["a", "b"]);
}
