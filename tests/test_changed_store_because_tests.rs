//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::test_changed::OLD_ENV_DIGEST_NOTE;
use phase::select::mark::LastAudit;
use phase::select::store::PassStore;
use phase::select::trace::current_env_digest;
use serde_json::json;
use std::fs;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

// ------------------------- session env stripping & env diff (T-340)

#[test]
fn old_store_with_another_env_digest_prints_one_line_update_note() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);

    // Record normal traced passes, then rewrite passes.json into a pre-T-340
    // v3 store (no `envs` table and an older env digest).
    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);

    let store_path = PassStore::path_in(&project.repo.phase_dir());
    let text = fs::read_to_string(&store_path).expect("read store");
    let mut json_store: serde_json::Value = serde_json::from_str(&text).expect("parse store");
    json_store.as_object_mut().expect("object").remove("envs");
    for record in json_store["units"]
        .as_object_mut()
        .expect("units")
        .values_mut()
    {
        record["trace"]["env"] = json!("old-pre-t340-env-digest");
    }
    fs::write(
        &store_path,
        serde_json::to_string_pretty(&json_store).expect("serialize"),
    )
    .expect("write legacy store");

    // Dry run loads the old store, selects every unit with plain
    // "environment changed", and explains the one-time rerun in one line.
    let dry = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&dry, "selected"), [PY_A, PY_B]);
    assert_eq!(reason_of(&dry, "selected", PY_A), "environment changed");
    assert_eq!(reason_of(&dry, "selected", PY_B), "environment changed");
    assert_eq!(dry.data["note"], OLD_ENV_DIGEST_NOTE);
    assert_eq!(
        dry.human
            .lines()
            .filter(|line| *line == OLD_ENV_DIGEST_NOTE)
            .count(),
        1,
        "{}",
        dry.human
    );

    // Running updates the store; the run report also carries the one-line note.
    let rerun = project.run(&args(), &tracer.factory()).expect("rerun");
    assert!(rerun.failed.is_none(), "{}", rerun.human);
    assert_eq!(rerun.data["note"], OLD_ENV_DIGEST_NOTE);
    assert!(rerun.human.contains(OLD_ENV_DIGEST_NOTE), "{}", rerun.human);

    // After the update, everything is skipped and the note is gone.
    let after = project
        .run(&dry_run(), &tracer.factory())
        .expect("dry run after");
    assert!(ids(&after, "selected").is_empty(), "{}", after.data);
    assert!(after.data.get("note").is_none(), "{}", after.data);
    assert!(
        !after.human.contains(OLD_ENV_DIGEST_NOTE),
        "{}",
        after.human
    );

    // When a real variable (PATH) changes and `envs` knows the old digest,
    // the reason names PATH and the old-digest update note is NOT printed.
    let text = fs::read_to_string(&store_path).expect("read updated store");
    let mut json_store: serde_json::Value = serde_json::from_str(&text).expect("parse store");
    let current_digest = current_env_digest();
    let old_vars = json_store["envs"][&current_digest]
        .as_object()
        .expect("stored current env")
        .clone();
    let mut modified_vars = old_vars;
    let path_key = modified_vars
        .keys()
        .find(|key| key.eq_ignore_ascii_case("PATH"))
        .cloned()
        .unwrap_or_else(|| "PATH".to_string());
    modified_vars.insert(path_key.clone(), json!("0000000000000000"));
    json_store["envs"] = json!({ "other-known-env-digest": modified_vars });
    for record in json_store["units"]
        .as_object_mut()
        .expect("units")
        .values_mut()
    {
        record["trace"]["env"] = json!("other-known-env-digest");
    }
    fs::write(
        &store_path,
        serde_json::to_string_pretty(&json_store).expect("serialize"),
    )
    .expect("write modified store");

    let path_changed = project
        .run(&dry_run(), &tracer.factory())
        .expect("dry run with changed PATH");
    assert_eq!(ids(&path_changed, "selected"), [PY_A, PY_B]);
    assert_eq!(
        reason_of(&path_changed, "selected", PY_A),
        format!("environment changed: {path_key}")
    );
    assert!(
        path_changed.data.get("note").is_none(),
        "{}",
        path_changed.data
    );
    assert!(
        !path_changed.human.contains(OLD_ENV_DIGEST_NOTE),
        "{}",
        path_changed.human
    );
}

#[test]
fn an_audit_writes_its_result_next_to_the_pass_store() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&args(), &tracer.factory()).expect("first run");
    let path = LastAudit::path_in(&project.repo.phase_dir());
    assert_eq!(path.file_name().expect("name"), "last-audit.json");
    assert_eq!(path.parent(), project.store().path().parent());
    assert!(!path.exists(), "only an audit writes it");
    let read = || -> LastAudit {
        serde_json::from_str(&fs::read_to_string(&path).expect("last-audit.json"))
            .expect("an audit")
    };

    let failing = project.tracer(&["tests/test_b.py"], Duration::ZERO);
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);
    project
        .run_with(&audit(), &failing.factory(), &untraced.runner())
        .expect("report of a failed audit");
    let missed = read();
    assert_eq!(missed.commit, project.repo.head_sha().expect("HEAD"));
    assert_eq!((missed.units, missed.missed), (2, vec![PY_B.to_string()]));
    assert!(!missed.at.is_empty());

    project.run(&audit(), &tracer.factory()).expect("audit");
    assert!(read().missed.is_empty());
}

// ------------------------- targets left out by required features (T-390)

#[test]
fn a_dry_run_names_the_targets_left_out_because_of_required_features() {
    let project = Project::new();
    let root = project.root();
    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"gated_bin\"\npath = \"src/bin/gated_bin.rs\"\nrequired-features = [\"x\"]\n\n[[test]]\nname = \"gated_it\"\nrequired-features = [\"x\"]\n",
    );
    write(root, "src/bin/gated_bin.rs", "fn main() {}\n");
    write(root, "tests/gated_it.rs", "#[test]\nfn t() {}\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add gated targets"]);

    let report = project.run(&dry_run()).expect("dry run");
    assert!(
        report
            .human
            .contains("Left out, because a required feature is off: gated_bin (x), gated_it (x)"),
        "{}",
        report.human
    );
    assert_eq!(report.data["left_out_targets"][1]["target"], "gated_it");
}

// ------------------------- saving a large pass store (GitHub #51)

#[test]
fn a_save_that_takes_long_is_followed_by_a_long_pause() {
    use phase::cmd::test_changed::pause_after_save;
    let seconds = Duration::from_secs;
    assert_eq!(pause_after_save(Duration::from_millis(5)), seconds(2));
    assert_eq!(pause_after_save(Duration::from_millis(100)), seconds(2));
    assert_eq!(pause_after_save(seconds(17)), seconds(340));
}
