//! Tests for the comparison of a changed `PATH` by the programs that a unit
//! looked for (T-496, DEC-102).

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::{PathFolders, TraceContext, select_traced};
use phase::select::store::PassStore;
use phase::select::trace::{ABS_PREFIX, DigestContext, EnvSnapshot, Observation, digest_all};
use phase::select::trace::{env_snapshot, search_finds};
use phase::select::{Deps, FileUniverse, Project, Stack, TestUnit};
use std::fs;
use std::path::PathBuf;
use support::*;

const UNIT: &str = "python:tests/test_a.py";
const SAME: &str = "skipped";
const PATH_CHANGED: &str = "environment changed: PATH";
const ANOTHER_TOOL: &str = "environment changed: PATH finds another tool.exe";

/// A repository with one unit, and folders for `PATH` outside it.
struct Fixture {
    repo: tempfile::TempDir,
    bins: tempfile::TempDir,
    store_dir: tempfile::TempDir,
    unit: TestUnit,
}

impl Fixture {
    /// The folders `a`, `b` and `c` are there and empty.
    fn new() -> Self {
        let (repo, _outside, _) = init_traced_repo();
        let bins = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            fs::create_dir(bins.path().join(name)).unwrap();
        }
        Self {
            repo,
            bins,
            store_dir: tempfile::tempdir().unwrap(),
            unit: py_unit(UNIT, "", "tests/test_a.py", Deps::Global),
        }
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.bins.path().join(name)
    }

    fn put(&self, folder: &str, file: &str) {
        fs::write(self.bin(folder).join(file), folder).unwrap();
    }

    fn path(&self, folders: &[&str]) -> String {
        let folders = folders.iter().map(|name| self.bin(name));
        let joined = std::env::join_paths(folders).unwrap();
        joined.into_string().unwrap()
    }

    fn env(&self, folders: &[&str]) -> EnvSnapshot {
        env_snapshot([("PATH", self.path(folders).as_str()), ("MODE", "test")])
    }

    /// `folder` or `folder/file` as a trace names it.
    fn seen(&self, folder: &str, file: &str) -> String {
        let path = match file {
            "" => self.bin(folder),
            file => self.bin(folder).join(file),
        };
        format!("{ABS_PREFIX}{}", path.display())
    }

    fn read(&self, folder: &str, file: &str) -> Observation {
        Observation::Read(self.seen(folder, file))
    }

    fn absent(&self, folder: &str, file: &str) -> Observation {
        Observation::Absent(self.seen(folder, file))
    }

    /// A pass of the unit in `env` that observed its own file and `observed`.
    fn pass(&self, env: &EnvSnapshot, observed: &[Observation]) -> PassStore {
        let root = self.repo.path();
        let universe = FileUniverse::from_git(root).unwrap();
        let own = Observation::Read("tests/test_a.py".to_string());
        let ctx = DigestContext::new(root, &universe);
        let observations = digest_all(observed.iter().chain([&own]), &ctx).unwrap();
        let mut store = store_in(self.store_dir.path());
        store.record_env(env);
        store.record_traced_result(
            phase::select::store::TracedPassInput {
                unit: &self.unit,
                toolchain: "Python 3.13.0",
                universe: &universe,
                observations,
                env: env.digest.clone(),
                untraceable: None,
                executable: None,
            },
            true,
            SHA_A,
            AT,
        );
        store
    }

    /// [`SAME`], or why the unit runs in `env`.
    fn verdict(&self, store: &PassStore, env: &EnvSnapshot) -> String {
        self.verdict_with(store, env, &PathFolders::default())
    }

    fn verdict_with(&self, store: &PassStore, env: &EnvSnapshot, folders: &PathFolders) -> String {
        let root = self.repo.path();
        let projects: Vec<Project> = vec![py_project("", vec![self.unit.clone()], &[])];
        let selection = select_traced(
            &projects,
            &FileUniverse::from_git(root).unwrap(),
            &ignore(),
            &[],
            store,
            false,
            TraceContext::with_env(root, env).with_path_folders(folders),
            &[],
            &[],
        )
        .unwrap();
        match selection.selected.first() {
            Some(choice) => choice.reason.to_string(),
            None => SAME.to_string(),
        }
    }
}

#[test]
fn a_new_folder_counts_only_when_it_has_a_used_name() {
    let fixture = Fixture::new();
    fixture.put("b", "tool.exe");
    fixture.put("a", "unused.exe");
    let store = fixture.pass(&fixture.env(&["b"]), &[fixture.read("b", "tool.exe")]);

    assert_eq!(fixture.verdict(&store, &fixture.env(&["a", "b"])), SAME);
    // Behind the folder with the program nothing can change it.
    fixture.put("c", "tool.exe");
    assert_eq!(fixture.verdict(&store, &fixture.env(&["b", "c"])), SAME);
    assert_eq!(
        fixture.verdict(&store, &fixture.env(&["c", "b"])),
        ANOTHER_TOOL
    );
}

#[test]
fn a_removed_folder_counts_only_when_it_had_a_used_name() {
    let fixture = Fixture::new();
    fixture.put("a", "other.exe");
    fixture.put("b", "tool.exe");
    fixture.put("c", "tool.exe");
    let old = fixture.env(&["a", "b", "c"]);
    let observed = [
        fixture.absent("a", "tool.exe"),
        fixture.read("b", "tool.exe"),
    ];
    let store = fixture.pass(&old, &observed);

    assert_eq!(fixture.verdict(&store, &fixture.env(&["b"])), SAME);
    assert_eq!(
        fixture.verdict(&store, &fixture.env(&["a", "c"])),
        ANOTHER_TOOL
    );
    // Found before, now nowhere.
    assert_eq!(fixture.verdict(&store, &fixture.env(&["a"])), ANOTHER_TOOL);
}

#[test]
fn another_order_counts_only_when_it_finds_another_file() {
    let fixture = Fixture::new();
    fixture.put("a", "tool.exe");
    fixture.put("b", "other.exe");
    let old = fixture.env(&["a", "b"]);
    let store = fixture.pass(&old, &[fixture.read("a", "tool.exe")]);
    let turned = fixture.env(&["b", "a"]);

    assert_eq!(fixture.verdict(&store, &turned), SAME);
    fixture.put("b", "tool.exe");
    assert_eq!(fixture.verdict(&store, &turned), ANOTHER_TOOL);
}

#[test]
fn a_name_that_was_missing_counts_when_a_new_folder_has_it() {
    let fixture = Fixture::new();
    let store = fixture.pass(&fixture.env(&["a"]), &[fixture.absent("a", "tool.exe")]);

    assert_eq!(fixture.verdict(&store, &fixture.env(&["a", "b"])), SAME);
    fixture.put("b", "tool.exe");
    assert_eq!(
        fixture.verdict(&store, &fixture.env(&["a", "b"])),
        ANOTHER_TOOL
    );
}

#[test]
fn a_search_counts_by_the_first_program_that_its_pattern_finds() {
    let fixture = Fixture::new();
    fixture.put("b", "tool.exe");
    let searched = |folder: &str| Observation::Searched {
        folder: fixture.seen(folder, ""),
        pattern: "tool.*".to_string(),
    };
    let store = fixture.pass(&fixture.env(&["a", "b"]), &[searched("a"), searched("b")]);

    fixture.put("c", "toolbox.exe");
    let env = fixture.env(&["c", "a", "b"]);
    assert_eq!(fixture.verdict(&store, &env), SAME);
    let found = fixture.bin("c").join("tool.cmd");
    fs::write(&found, "").unwrap();
    assert!(search_finds("tool.*", &found));
    assert_eq!(
        fixture.verdict(&store, &env),
        "environment changed: PATH finds another tool.*"
    );
}

#[test]
fn the_program_of_the_runner_counts_without_an_observation() {
    let fixture = Fixture::new();
    let python = if cfg!(windows) {
        "python.exe"
    } else {
        "python"
    };
    fixture.put("b", python);
    let store = fixture.pass(&fixture.env(&["b"]), &[]);
    let env = fixture.env(&["a", "b"]);

    assert_eq!(fixture.verdict(&store, &env), SAME);
    fixture.put("a", python);
    assert_eq!(
        fixture.verdict(&store, &env),
        "environment changed: PATH finds another python"
    );

    // Not the program of a Python unit.
    assert_eq!(fixture.unit.stack, Stack::Python);
    fs::remove_file(fixture.bin("a").join(python)).unwrap();
    fixture.put("a", "cargo.exe");
    assert_eq!(fixture.verdict(&store, &env), SAME);
}

#[cfg(windows)]
#[test]
fn names_and_folders_match_without_case_and_a_script_in_front_counts() {
    let fixture = Fixture::new();
    fixture.put("b", "Tool.EXE");
    let store = fixture.pass(&fixture.env(&["b"]), &[fixture.read("b", "tool.exe")]);
    // The same folder in another spelling, repeated, with empty entries.
    let folder = fixture.path(&["b"]);
    let text = format!(";{}\\;;{folder}", folder.to_uppercase());
    let env = env_snapshot([("PATH", text.as_str()), ("MODE", "test")]);
    assert_eq!(fixture.verdict(&store, &env), SAME);

    // The unit never asked for tool.cmd, because tool.exe came first.
    fixture.put("a", "tool.cmd");
    assert_eq!(
        fixture.verdict(&store, &fixture.env(&["a", "b"])),
        ANOTHER_TOOL
    );
}

#[test]
fn a_listed_folder_must_be_in_both_lists() {
    let fixture = Fixture::new();
    let listed = Observation::Listed(fixture.seen("a", ""));
    let store = fixture.pass(&fixture.env(&["a", "b"]), &[listed]);

    assert_eq!(fixture.verdict(&store, &fixture.env(&["b", "a"])), SAME);
    assert_eq!(fixture.verdict(&store, &fixture.env(&["b"])), PATH_CHANGED);
}

#[test]
fn a_folder_that_cannot_be_judged_runs_the_unit() {
    let fixture = Fixture::new();
    fixture.put("b", "tool.exe");
    let old = fixture.env(&["gone", "b"]);
    let store = fixture.pass(&old, &[fixture.read("b", "tool.exe")]);

    // What the unit found in a recorded folder that is gone is not known.
    assert_eq!(fixture.verdict(&store, &fixture.env(&["b"])), PATH_CHANGED);
    // In both lists it is the same, and a new one that is not there is empty.
    assert_eq!(
        fixture.verdict(&store, &fixture.env(&["gone", "missing", "b"])),
        SAME
    );
    // The place of a relative folder depends on the current folder.
    let text = std::env::join_paths([PathBuf::from("tools"), fixture.bin("b")]).unwrap();
    let env = env_snapshot([("PATH", text.to_str().unwrap()), ("MODE", "test")]);
    let store = fixture.pass(&fixture.env(&["b"]), &[fixture.read("b", "tool.exe")]);
    assert_eq!(fixture.verdict(&store, &env), PATH_CHANGED);
}

#[test]
fn another_changed_variable_and_a_changed_file_still_count() {
    let fixture = Fixture::new();
    fixture.put("b", "tool.exe");
    let store = fixture.pass(&fixture.env(&["b"]), &[fixture.read("b", "tool.exe")]);

    let path = fixture.path(&["a", "b"]);
    let env = env_snapshot([("PATH", path.as_str()), ("MODE", "other")]);
    assert_eq!(
        fixture.verdict(&store, &env),
        "environment changed: MODE, PATH"
    );

    // The same file found by PATH, but with other content.
    fs::write(fixture.bin("b").join("tool.exe"), "a new version").unwrap();
    let reason = fixture.verdict(&store, &fixture.env(&["a", "b"]));
    assert!(reason.starts_with("changed: "), "{reason}");
}

#[test]
fn the_store_keeps_the_path_and_a_record_without_it_runs() {
    let fixture = Fixture::new();
    let old = fixture.env(&["a"]);
    let env = fixture.env(&["a", "b"]);
    let mut store = fixture.pass(&old, &[]);
    store.save().unwrap();
    let file = store.path().to_path_buf();
    let loaded = PassStore::load_file(&file).unwrap();
    assert_eq!(loaded.env_path(&old.digest), old.path.as_deref());
    assert_eq!(fixture.verdict(&loaded, &env), SAME);

    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("env_paths").unwrap();
    fs::write(&file, json.to_string()).unwrap();
    let mut older = PassStore::load_file(&file).unwrap();
    assert_eq!(older.env_path(&old.digest), None);
    assert_eq!(fixture.verdict(&older, &env), PATH_CHANGED);

    // The next pass in the same environment adds it, also as an added line.
    older.record_env(&old);
    older.add().unwrap();
    let loaded = PassStore::load_file(&file).unwrap();
    assert_eq!(loaded.env_path(&old.digest), old.path.as_deref());
}

#[test]
fn each_folder_is_read_once_for_all_selections_of_a_run() {
    let fixture = Fixture::new();
    fixture.put("b", "tool.exe");
    let store = fixture.pass(&fixture.env(&["b"]), &[fixture.read("b", "tool.exe")]);
    let env = fixture.env(&["a", "b"]);
    let folders = PathFolders::default();

    assert_eq!(fixture.verdict_with(&store, &env, &folders), SAME);
    fixture.put("a", "tool.exe");
    assert_eq!(fixture.verdict_with(&store, &env, &folders), SAME);
    assert_eq!(fixture.verdict(&store, &env), ANOTHER_TOOL);
}
