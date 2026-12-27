//! Tests for the trace model of traced test selection (T-198): merging trace

#[path = "support/select_trace.rs"]
mod support;

use phase::select::engine::{Reason, TraceContext, select_traced};
use phase::select::store::{PassStore, TracedPassInput};
use phase::select::trace::{
    ABSENT, DigestContext, TraceLog, TraceRoots, digest, digest_all, digest_matches, env_digest,
    normalize,
};
use phase::select::{Deps, FileUniverse, Project, RunSpec, Stack, TestUnit};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use support::*;

/// Why the unit that started `pnpm` runs, `None` when it is skipped.
fn reason_to_run(root: &Path, project: &Project, env: &str, store: &PassStore) -> Option<Reason> {
    let selection = select_traced(
        std::slice::from_ref(project),
        &FileUniverse::from_git(root).unwrap(),
        &[],
        &[],
        store,
        false,
        TraceContext::new(root, env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(selection.selected.len() + selection.skipped.len(), 1);
    selection.selected.into_iter().next().map(|c| c.reason)
}

#[test]
fn each_path_is_looked_up_once_per_context() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("a.cfg");
    fs::write(&file, "one").unwrap();
    let abs_file = format!("abs:{}", file.display());
    let abs_dir = format!("abs:{}", outside.path().display());
    let abs_gone = format!("abs:{}", outside.path().join("gone").display());
    let list = [
        read(&abs_file),
        written(&abs_file),
        read(&abs_dir),
        listed(&abs_dir),
        absent(&abs_gone),
        // Tracked by git: answered by the universe, without a look-up.
        read("src/a.py"),
    ];
    let universe = FileUniverse::from_git(root).unwrap();
    let on_demand = DigestContext::new(root, &universe);
    let digests = digest_all(list.iter(), &on_demand).unwrap();
    assert_eq!(on_demand.lookups(), 3);

    let ahead = DigestContext::new(root, &universe);
    ahead.look_up(list.iter());
    assert_eq!(ahead.lookups(), 3);
    ahead.look_up(list.iter());

    // The context answers from memory: a change on disk is seen by a new one.
    fs::write(&file, "longer").unwrap();
    fs::write(outside.path().join("b.cfg"), "new").unwrap();
    fs::write(outside.path().join("gone"), "back").unwrap();
    for ctx in [&on_demand, &ahead] {
        for _ in 0..3 {
            assert!(digest_matches(&digests[&read(&abs_file)], &abs_file, ctx));
            assert!(digest_matches(ABSENT, &abs_gone, ctx));
            assert_eq!(
                digest(&listed(&abs_dir), ctx).unwrap(),
                digests[&listed(&abs_dir)]
            );
        }
        assert_eq!(ctx.lookups(), 3);
    }
    let fresh = DigestContext::new(root, &universe);
    assert!(!digest_matches(
        &digests[&read(&abs_file)],
        &abs_file,
        &fresh
    ));
    assert!(!digest_matches(ABSENT, &abs_gone, &fresh));
    assert_ne!(
        digest(&listed(&abs_dir), &fresh).unwrap(),
        digests[&listed(&abs_dir)]
    );
}

#[test]
fn looking_up_many_paths_ahead_gives_the_same_digests() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    let mut list = vec![listed(&format!("abs:{}", outside.path().display()))];
    for index in 0..400 {
        let path = outside.path().join(format!("f{index}"));
        // Every fourth path is missing.
        if index % 4 != 0 {
            fs::write(&path, format!("{index}")).unwrap();
        }
        list.push(read(&format!("abs:{}", path.display())));
    }
    let universe = FileUniverse::from_git(root).unwrap();
    let on_demand = DigestContext::new(root, &universe);
    let ahead = DigestContext::new(root, &universe);
    ahead.look_up(list.iter());
    assert_eq!(ahead.lookups(), list.len());
    assert_eq!(
        digest_all(list.iter(), &ahead).unwrap(),
        digest_all(list.iter(), &on_demand).unwrap()
    );
    assert_eq!(ahead.lookups(), list.len());
}

#[test]
fn a_searched_repo_folder_counts_only_the_names_that_match() {
    let tmp = repo();
    let root = tmp.path();
    let texts = searched("data", "<.txt");
    let logs = searched("data", "<.log");
    let before = digest_of(root, &texts);
    let no_logs = digest_of(root, &logs);
    assert_eq!(before.len(), 64, "{before}");

    // Another kind of file, other content, and a folder for compiled output.
    fs::write(root.join("data/notes.md"), "new\n").unwrap();
    fs::write(root.join("data/one.txt"), "changed\n").unwrap();
    fs::create_dir_all(root.join("data/__pycache__")).unwrap();
    assert_eq!(digest_of(root, &texts), before);
    assert_ne!(digest_of(root, &listed("data")), before);

    // The rules for ignored names are those of a listing.
    fs::write(root.join("data/run.log"), "log").unwrap();
    assert_eq!(digest_of(root, &logs), no_logs);
    git_ok(root, &["add", "-f", "data/run.log"]);
    assert_ne!(digest_of(root, &logs), no_logs);

    // A new file that matches, tracked or not.
    fs::write(root.join("data/TWO.TXT"), "two\n").unwrap();
    let added = digest_of(root, &texts);
    assert_ne!(added, before);
    git_ok(root, &["add", "data/TWO.TXT"]);
    assert_eq!(digest_of(root, &texts), added);
    fs::remove_file(root.join("data/TWO.TXT")).unwrap();
    assert_eq!(digest_of(root, &texts), before);

    // A missing folder is absent; the root can be searched.
    assert_eq!(digest_of(root, &searched("nope", "<.txt")), ABSENT);
    let root_files = searched("", "<.txt");
    let none = digest_of(root, &root_files);
    fs::write(root.join("top.txt"), "").unwrap();
    assert_ne!(digest_of(root, &root_files), none);
}

#[test]
fn a_search_and_a_listing_of_one_folder_share_one_look_up() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    for name in ["pnpm.cmd", "node.exe"] {
        fs::write(outside.path().join(name), "").unwrap();
    }
    let folder = format!("abs:{}", outside.path().display());
    let list = [
        listed(&folder),
        searched(&folder, "pnpm\"*"),
        searched(&folder, "node\"*"),
        searched(&folder, "yarn\"*"),
        read(&folder),
    ];
    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);
    ctx.look_up(list.iter());
    let all = digest_all(list.iter(), &ctx).unwrap();
    assert_eq!(ctx.lookups(), 1);
    let distinct: BTreeSet<&String> = all.values().collect();
    assert_eq!(distinct.len(), list.len(), "{all:?}");

    // The names count, not how they were asked for.
    let either = digest(&searched(&folder, "<"), &ctx).unwrap();
    assert_eq!(either, all[&searched(&folder, "yarn\"*")]);
    let every = digest(&searched(&folder, "<<"), &ctx).unwrap();
    assert_eq!(every, all[&listed(&folder)]);

    let gone = searched(&format!("{folder}-gone"), "pnpm\"*");
    assert_eq!(digest(&gone, &ctx).unwrap(), ABSENT);
}

/// GitHub #65: phase.old.exe in a `PATH` folder selected every JavaScript test.
#[test]
fn a_new_program_in_a_path_folder_selects_only_a_unit_that_looked_for_its_name() {
    let tmp = repo();
    let root = tmp.path();
    let tools = tempfile::tempdir().unwrap();
    fs::write(tools.path().join("phase.exe"), "1.13").unwrap();
    let folder = tools.path().display().to_string();
    let unit = TestUnit {
        id: "js:src/a.py".to_string(),
        stack: Stack::Js,
        project_dir: String::new(),
        run: RunSpec {
            target: "src/a.py".to_string(),
            ..RunSpec::default()
        },
        deps: Deps::Global,
    };
    let project = Project {
        dir: String::new(),
        stack: Stack::Js,
        units: vec![unit.clone()],
        global_files: BTreeSet::new(),
        toolchain: "node v24".to_string(),
        left_out_targets: Vec::new(),
        workspace_features: Default::default(),
        workspace_features_unknown: None,
    };
    let env = env_digest([("MODE", "test")]);
    let universe = FileUniverse::from_git(root).unwrap();

    // Records a pass with this log and reads it back from disk.
    let stores = tempfile::tempdir().unwrap();
    let record = |name: &str, log: TraceLog| -> PassStore {
        let log = TraceLog {
            opened: set(&[&root.join("src/a.py").to_string_lossy()]),
            ..log
        };
        let observed = normalize(&log, &TraceRoots::new(root), &universe);
        assert_eq!(observed.untraceable, None);
        let context = DigestContext::new(root, &universe);
        let observations = digest_all(&observed.observations, &context).unwrap();
        let file = stores.path().join(name);
        let mut store = PassStore::empty(&file);
        store.record_traced_result(
            TracedPassInput {
                unit: &unit,
                toolchain: &project.toolchain,
                universe: &universe,
                observations: observations.clone(),
                env: env.clone(),
                untraceable: None,
                executable: None,
            },
            true,
            "aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa",
            "2026-12-27T06:00:00Z",
        );
        store.save().unwrap();
        let store = PassStore::load_file(&file).unwrap();
        let trace = store.get(&unit.id).and_then(|pass| pass.trace.clone());
        assert_eq!(*trace.unwrap().observations, observations);
        store
    };
    let by_name = record(
        "by_name.json",
        searching(&[(&folder, "pnpm\"*"), (&folder, "npx\"*")]),
    );
    // What an older phase recorded: the whole folder.
    let whole = record(
        "whole.json",
        TraceLog {
            listed: set(&[&folder]),
            ..TraceLog::default()
        },
    );
    let reason = |store: &PassStore| reason_to_run(root, &project, &env, store);
    assert_eq!(reason(&by_name), None);
    assert_eq!(reason(&whole), None);

    fs::write(tools.path().join("phase.old.exe"), "1.12").unwrap();
    assert_eq!(reason(&by_name), None);
    let changed = format!("changed: abs:{folder}");
    assert_eq!(reason(&whole).unwrap().to_string(), changed);

    fs::write(tools.path().join("pnpm.cmd"), "@echo off").unwrap();
    assert_eq!(
        reason(&by_name).unwrap().to_string(),
        format!("{changed} (pnpm.*)")
    );
    fs::remove_file(tools.path().join("pnpm.cmd")).unwrap();
    assert_eq!(reason(&by_name), None);
}
