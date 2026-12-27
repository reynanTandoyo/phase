//! The two files of the pass store (T-382): the form of the main file, the
//! lines a run adds to the second file, and several runs at once.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use phase::git::Repo;
use phase::select::Stack;
use phase::select::store::{
    Observations, PassRecord, PassStore, STORE_VERSION, TRACER_ONLY_FAILURE_REASON, TestList,
    TracedPass, listed_files,
};
use phase::select::trace::{Observation, env_snapshot};
use serde_json::{Value, json};
use tempfile::TempDir;

const AT: &str = "2026-12-27T00:00:00Z";
const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// A folder with a pass store.
struct Folder(TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// A folder whose store has the unit `base`. It observed so many files that
    /// the lines of a few units stay below a quarter of the main file.
    fn with_large_store() -> Self {
        let folder = Self::new();
        let mut store = folder.load();
        store.record_pass("base", record(shared_files(2000).into()));
        store.save().unwrap();
        folder
    }

    fn main(&self) -> PathBuf {
        self.0.path().join("passes.json")
    }

    fn second(&self) -> PathBuf {
        self.0.path().join("passes.added.jsonl")
    }

    fn load(&self) -> PassStore {
        PassStore::load_file(self.main()).unwrap()
    }

    fn main_json(&self) -> Value {
        serde_json::from_slice(&fs::read(self.main()).unwrap()).unwrap()
    }
}

/// `count` package files that every unit reads.
fn shared_files(count: usize) -> BTreeMap<Observation, String> {
    (0..count)
        .map(|n| {
            (
                Observation::Read(format!("abs:C:/web/node_modules/package-{n:04}/index.js")),
                format!("len:{n}:mtime:1766800000000000000:sha256:{n:064x}"),
            )
        })
        .collect()
}

/// A traced pass with `observations`.
fn record(observations: Observations) -> PassRecord {
    PassRecord {
        digest: "digest of the inputs".to_string(),
        toolchain: "node v24.1.0".to_string(),
        inputs: BTreeMap::from([("package.json".to_string(), "p1".to_string())]),
        trace: Some(TracedPass {
            observations,
            ignored: BTreeSet::new(),
            env: "env-1".to_string(),
            untraceable: None,
            phase_version: None,
            build_inputs: false,
        }),
        at: AT.to_string(),
        sha: SHA.to_string(),
    }
}

/// A traced pass that read only `path`, with the digest `digest`.
fn read(path: &str, digest: &str) -> PassRecord {
    let observation = Observation::Read(path.to_string());
    record(Observations::from_iter([(observation, digest.to_string())]))
}

/// The pass of the unit `id`, which read a file of its own.
fn own(id: &str) -> PassRecord {
    read(&format!("src/{id}.js"), &format!("blob of {id}"))
}

fn units(store: &PassStore) -> Vec<&str> {
    store.records().keys().map(String::as_str).collect()
}

fn list(file: &str) -> TestList {
    TestList {
        digest: "d".to_string(),
        files: BTreeSet::from([file.to_string()]),
        at: AT.to_string(),
        ..TestList::default()
    }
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

// --------------------------------------------------------------------- size

#[test]
fn five_hundred_units_with_the_same_files_need_a_small_store_and_few_rewrites() {
    let folder = Folder::new();
    let mut store = folder.load();
    let shared = shared_files(6000);
    // Ten different sets, so the test itself needs little memory.
    let observed: Vec<Observations> = (0..10)
        .map(|n| {
            let mut observations = shared.clone();
            let group = Observation::Read(format!("src/group_{n}.js"));
            observations.insert(group, format!("{n:040x}"));
            observations.into()
        })
        .collect();

    let size = |path: PathBuf| fs::metadata(path).map_or(0, |file| file.len());
    let mut main = Vec::new();
    let mut rewrites = 0;
    let mut count_rewrite = |path: &Path| {
        let now = fs::read(path).unwrap();
        rewrites += usize::from(now != main);
        main = now;
    };
    for n in 0..500 {
        let file = format!("tests/unit_{n:03}.test.js");
        let mut pass = record(observed[n % observed.len()].clone());
        pass.inputs.insert(file.clone(), format!("{n:040x}"));
        store.record_pass(&format!("js:{file}"), pass);
        if n % 5 == 4 {
            store.add().unwrap();
            count_rewrite(&folder.main());
            assert!(size(folder.second()) <= size(folder.main()) / 4);
        }
    }
    store.save().unwrap();
    count_rewrite(&folder.main());

    // The first and the last time, and at most twice in between.
    assert!(rewrites <= 4, "the main file was written {rewrites} times");
    // In full, the paths and digests alone are more than 400 MB.
    assert!(size(folder.main()) < 2_000_000, "{}", size(folder.main()));
    assert!(!folder.second().exists());
    assert_eq!(folder.load(), store);
}
