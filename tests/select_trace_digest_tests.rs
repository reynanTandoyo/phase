//! Tests for the trace model of traced test selection (T-198): merging trace

#[path = "support/select_trace.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{
    ABSENT, DIR, DigestContext, MAX_CONTENT_HASH_BYTES, OUTPUT, Observation, TraceLog, TraceRoots,
    digest, digest_all, digest_matches, normalize,
};
use std::fs;
use std::path::Path;
use std::time::Duration;
use support::*;

fn bump_mtime(path: &Path, secs: u64) {
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime + Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn a_repo_file_digests_to_its_blob_id_and_a_missing_one_to_absent() {
    let tmp = repo();
    let root = tmp.path();
    let universe = FileUniverse::from_git(root).unwrap();
    let blob = universe.blob("src/a.py").unwrap().to_string();
    assert_eq!(digest_of(root, &read("src/a.py")), blob);
    assert_eq!(digest_of(root, &written("src/a.py")), blob);
    assert_eq!(digest_of(root, &read("src/gone.py")), ABSENT);
    assert_eq!(digest_of(root, &read("src")), DIR);

    fs::write(root.join("src/a.py"), "x = 2\n").unwrap();
    let changed = digest_of(root, &read("src/a.py"));
    assert_ne!(changed, blob);
    assert_eq!(changed.len(), 40, "{changed}");
}

#[test]
fn a_git_ignored_repo_file_digests_by_length_mtime_and_sha256() {
    let tmp = repo();
    let root = tmp.path();
    fs::create_dir_all(root.join("build")).unwrap();
    fs::write(root.join("build/out.bin"), "1234").unwrap();
    let first = digest_of(root, &read("build/out.bin"));
    assert!(first.starts_with("len:4:mtime:"), "{first}");
    let (_, hash1) = first.split_once(":sha256:").expect("sha256 suffix");
    assert_eq!(hash1.len(), 64, "{first}");

    fs::write(root.join("build/out.bin"), "123456").unwrap();
    let second = digest_of(root, &read("build/out.bin"));
    assert!(second.starts_with("len:6:mtime:"), "{second}");
    let (_, hash2) = second.split_once(":sha256:").expect("sha256 suffix");
    assert_eq!(hash2.len(), 64, "{second}");
    assert_ne!(hash1, hash2);
}

#[test]
fn an_outside_file_digests_by_length_mtime_and_sha256_or_absent() {
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("tool.cfg");
    fs::write(&file, "abc").unwrap();
    let tmp = repo();
    let root = tmp.path();
    let obs = read(&format!("abs:{}", file.display()));
    let meta = fs::metadata(&file).unwrap();
    let ns = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // SHA-256("abc")
    let expected_sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(
        digest_of(root, &obs),
        format!("len:3:mtime:{ns}:sha256:{expected_sha}")
    );

    let missing = read(&format!(
        "abs:{}",
        outside.path().join("missing.cfg").display()
    ));
    assert_eq!(digest_of(root, &missing), ABSENT);
    let folder = read(&format!("abs:{}", outside.path().display()));
    assert_eq!(digest_of(root, &folder), DIR);
}

#[test]
fn digest_matches_compares_ignored_and_outside_files_by_content_when_mtime_changes() {
    let tmp = repo();
    let root = tmp.path();
    fs::create_dir_all(root.join("build")).unwrap();
    let ignored = root.join("build/unit_test_assets.bin");
    fs::write(&ignored, "same").unwrap();

    let outside = tempfile::tempdir().unwrap();
    let ext = outside.path().join("external.cfg");
    fs::write(&ext, "same").unwrap();
    let abs_ext = format!("abs:{}", ext.display());

    let recorded_ignored = digest_of(root, &read("build/unit_test_assets.bin"));
    let recorded_ext = digest_of(root, &read(&abs_ext));
    let universe = FileUniverse::from_git(root).unwrap();

    // Rewritten with the same content and a newer mtime: still matches.
    fs::write(&ignored, "same").unwrap();
    bump_mtime(&ignored, 2);
    fs::write(&ext, "same").unwrap();
    bump_mtime(&ext, 2);
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(
        &recorded_ignored,
        "build/unit_test_assets.bin",
        &ctx
    ));
    assert!(digest_matches(&recorded_ext, &abs_ext, &ctx));

    // Rewritten with different content of the same length: changed.
    fs::write(&ignored, "diff").unwrap();
    bump_mtime(&ignored, 4);
    fs::write(&ext, "diff").unwrap();
    bump_mtime(&ext, 4);
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(
        &recorded_ignored,
        "build/unit_test_assets.bin",
        &ctx
    ));
    assert!(!digest_matches(&recorded_ext, &abs_ext, &ctx));

    // Rewritten with different length: changed.
    fs::write(&ignored, "longer").unwrap();
    fs::write(&ext, "longer").unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(
        &recorded_ignored,
        "build/unit_test_assets.bin",
        &ctx
    ));
    assert!(!digest_matches(&recorded_ext, &abs_ext, &ctx));
}

#[test]
fn a_path_the_unit_wrote_is_an_output_that_matches_whatever_it_holds_later() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    let log = outside.path().join("app.log");
    fs::write(&log, "run 1").unwrap();
    let abs_log = format!("abs:{}", log.display());
    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);

    // The unit read the old log and overwrote it: the read is dropped and the
    // write stays, so the input digest is the recorded output marker.
    let raw = log.to_string_lossy().into_owned();
    let roots = TraceRoots::new(root);
    let observed = normalize(
        &TraceLog {
            opened: set(&[&raw]),
            written: set(&[&raw]),
            absent: set(&[&raw]),
            ..TraceLog::default()
        },
        &roots,
        &universe,
    );
    let kinds: Vec<&str> = observed
        .observations
        .iter()
        .map(Observation::kind)
        .collect();
    assert_eq!(kinds, ["written"], "{observed:?}");

    // An output matches a changed, a longer and a removed file alike.
    assert!(digest_matches(OUTPUT, &abs_log, &ctx));
    fs::write(&log, "a much longer second run").unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(OUTPUT, &abs_log, &ctx));
    fs::remove_file(&log).unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(OUTPUT, &abs_log, &ctx));

    // A unit that only reads the file is still changed by it.
    fs::write(&log, "run 1").unwrap();
    let recorded = digest_of(root, &read(&abs_log));
    fs::write(&log, "run 2, longer").unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(&recorded, &abs_log, &ctx));
}

#[test]
fn a_file_above_the_size_limit_keeps_len_and_mtime_only() {
    let tmp = repo();
    let root = tmp.path();
    fs::create_dir_all(root.join("build")).unwrap();
    let huge = root.join("build/huge.bin");
    fs::File::create(&huge)
        .unwrap()
        .set_len(MAX_CONTENT_HASH_BYTES + 1)
        .unwrap();

    let recorded = digest_of(root, &read("build/huge.bin"));
    assert!(
        recorded.starts_with(&format!("len:{}:mtime:", MAX_CONTENT_HASH_BYTES + 1)),
        "{recorded}"
    );
    assert!(!recorded.contains(":sha256:"), "{recorded}");

    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(&recorded, "build/huge.bin", &ctx));

    // A new mtime on a file above the size limit counts as changed.
    bump_mtime(&huge, 2);
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(&recorded, "build/huge.bin", &ctx));
}

#[test]
fn an_absent_path_stays_absent_until_something_is_there() {
    let tmp = repo();
    let root = tmp.path();
    assert_eq!(digest_of(root, &absent("conftest.py")), ABSENT);
    fs::write(root.join("conftest.py"), "import os\n").unwrap();
    let now = digest_of(root, &absent("conftest.py"));
    assert_ne!(now, ABSENT);
    assert_eq!(now, digest_of(root, &read("conftest.py")));

    let outside = tempfile::tempdir().unwrap();
    let path = outside.path().join("site.cfg");
    let obs = absent(&format!("abs:{}", path.display()));
    assert_eq!(digest_of(root, &obs), ABSENT);
    fs::write(&path, "x").unwrap();
    assert!(digest_of(root, &obs).starts_with("len:1:mtime:"));
}

#[test]
fn a_listed_repo_folder_ignores_git_ignored_entries_and_pycache() {
    let tmp = repo();
    let root = tmp.path();
    let before = digest_of(root, &listed("data"));
    assert_eq!(before.len(), 64, "{before}");

    // Ignored by git, or compiled output: the listing does not change.
    fs::write(root.join("data/run.log"), "log").unwrap();
    fs::create_dir_all(root.join("data/build")).unwrap();
    fs::write(root.join("data/build/x"), "x").unwrap();
    fs::create_dir_all(root.join("data/__pycache__")).unwrap();
    fs::write(root.join("data/__pycache__/m.cpython-313.pyc"), "b").unwrap();
    assert_eq!(digest_of(root, &listed("data")), before);

    // Changing a file's content does not change the listing either.
    fs::write(root.join("data/one.txt"), "changed\n").unwrap();
    assert_eq!(digest_of(root, &listed("data")), before);

    // A new untracked file does.
    fs::write(root.join("data/two.txt"), "two\n").unwrap();
    let added = digest_of(root, &listed("data"));
    assert_ne!(added, before);

    // So does a new empty folder: git does not ignore it.
    fs::create_dir_all(root.join("data/empty")).unwrap();
    assert_ne!(digest_of(root, &listed("data")), added);

    // A missing folder is absent; the root can be listed.
    assert_eq!(digest_of(root, &listed("nope")), ABSENT);
    assert_eq!(digest_of(root, &listed("")).len(), 64);
}

#[test]
fn a_listed_outside_folder_hashes_its_sorted_names_without_pycache() {
    let tmp = repo();
    let root = tmp.path();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    // Same names, different content and creation order: same digest.
    for name in ["b.txt", "a.txt"] {
        fs::write(first.path().join(name), "1").unwrap();
    }
    for name in ["a.txt", "b.txt"] {
        fs::write(second.path().join(name), "22").unwrap();
    }
    fs::create_dir_all(second.path().join("__pycache__")).unwrap();
    let one = digest_of(root, &listed(&format!("abs:{}", first.path().display())));
    let two = digest_of(root, &listed(&format!("abs:{}", second.path().display())));
    assert_eq!(one, two);
    // `*.log` is git-ignored in the repo but counts outside it.
    fs::write(first.path().join("c.log"), "").unwrap();
    assert_ne!(
        digest_of(root, &listed(&format!("abs:{}", first.path().display()))),
        one
    );
    let gone = listed(&format!("abs:{}", first.path().join("gone").display()));
    assert_eq!(digest_of(root, &gone), ABSENT);
}

#[test]
fn a_listed_cargo_target_folder_leaves_rustc_info_out_of_its_listing() {
    let tmp = repo();
    let root = tmp.path();
    // Outside the repository: cargo rewrites the file, the listing stays.
    let outside = tempfile::tempdir().unwrap();
    cargo_target(outside.path());
    let outside_dir = listed(&format!("abs:{}", outside.path().display()));
    let before = digest_of(root, &outside_dir);
    fs::write(outside.path().join(".rustc_info.json"), r#"{"rustc":1}"#).unwrap();
    assert_eq!(digest_of(root, &outside_dir), before);
    fs::write(
        outside.path().join(".rustc_info.json"),
        r#"{"rustc":2,"x":3}"#,
    )
    .unwrap();
    assert_eq!(digest_of(root, &outside_dir), before);
    // Any other new entry still changes it.
    fs::write(outside.path().join("output.txt"), "x").unwrap();
    assert_ne!(digest_of(root, &outside_dir), before);

    // Inside the repository, where git does not ignore the file either.
    cargo_target(&root.join("data/target"));
    let inside = listed("data/target");
    let inside_before = digest_of(root, &inside);
    fs::write(root.join("data/target/.rustc_info.json"), "{}").unwrap();
    assert_eq!(digest_of(root, &inside), inside_before);

    // A folder without CACHEDIR.TAG counts the name.
    let plain = tempfile::tempdir().unwrap();
    let plain_dir = listed(&format!("abs:{}", plain.path().display()));
    let plain_before = digest_of(root, &plain_dir);
    fs::write(plain.path().join(".rustc_info.json"), "{}").unwrap();
    assert_ne!(digest_of(root, &plain_dir), plain_before);
}

#[test]
fn a_listed_vitest_folder_leaves_its_manifest_and_results_out_of_its_listing() {
    let tmp = repo();
    let root = tmp.path();
    // Outside the repository: Vitest rewrites the manifest, the listing stays.
    let outside = tempfile::tempdir().unwrap();
    let cache = outside.path().join(".vitest-cache");
    fs::create_dir_all(&cache).unwrap();
    let cache_dir = listed(&format!("abs:{}", cache.display()));
    let before = digest_of(root, &cache_dir);
    fs::write(cache.join("_manifest-v5-30733348.json"), "[]").unwrap();
    assert_eq!(digest_of(root, &cache_dir), before);
    fs::write(cache.join("_manifest-v5-30733348.json"), r#"[["a",1]]"#).unwrap();
    assert_eq!(digest_of(root, &cache_dir), before);
    // Any other new entry, a cached module, still changes it.
    fs::write(cache.join("0f3a9c1e.js"), "export {}").unwrap();
    assert_ne!(digest_of(root, &cache_dir), before);

    // The results folder and the folder below it leave results.json out too.
    let results = outside.path().join(".vite").join("vitest");
    let hashed = results.join("4b2e9d01");
    fs::create_dir_all(&hashed).unwrap();
    let results_dir = listed(&format!("abs:{}", results.display()));
    let hashed_dir = listed(&format!("abs:{}", hashed.display()));
    let results_before = digest_of(root, &results_dir);
    let hashed_before = digest_of(root, &hashed_dir);
    fs::write(results.join("results.json"), "{}").unwrap();
    fs::write(hashed.join("results.json"), "{}").unwrap();
    assert_eq!(digest_of(root, &results_dir), results_before);
    assert_eq!(digest_of(root, &hashed_dir), hashed_before);
    fs::write(hashed.join("output.txt"), "x").unwrap();
    assert_ne!(digest_of(root, &hashed_dir), hashed_before);
}

#[test]
fn digest_all_digests_every_observation_at_once() {
    let tmp = repo();
    let root = tmp.path();
    fs::write(root.join("data/x.log"), "x").unwrap();
    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);
    let list = [
        read("src/a.py"),
        listed("data"),
        listed("src"),
        absent("missing.txt"),
        written("out.txt"),
    ];
    let all = digest_all(list.iter(), &ctx).unwrap();
    assert_eq!(all.len(), list.len());
    for observation in &list {
        assert_eq!(all[observation], digest(observation, &ctx).unwrap());
    }
    assert_eq!(all[&absent("missing.txt")], ABSENT);
    assert_eq!(all[&written("out.txt")], ABSENT);
}
