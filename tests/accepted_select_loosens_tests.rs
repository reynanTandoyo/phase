//! Integration tests for frozen accepted `phase.toml` and `phase config accept|diff` (DEC-017).

#[path = "support/accepted.rs"]
mod support;

use phase::accepted::{ChangeKind, accept_for_start, accepted_path, classify, diff_working};
use phase::config::PhaseConfig;

use support::*;

/// The base config with one `[[test_select.exception]]` for Rust.
fn with_exception(reason: &str, until: &str) -> PhaseConfig {
    let text = format!(
        "{BASE_TOML}\n[[test_select.exception]]\nstack = \"rust\"\nreason = \"{reason}\"\nuntil = \"{until}\"\n"
    );
    PhaseConfig::from_toml(&text, "phase.toml").expect("parse exception")
}

#[test]
fn classify_test_select_runner_and_python_roots_changes_are_neutral() {
    let old = base_config();

    let mut runners = old.clone();
    runners.test_select.python_runner = Some("pytest -q".to_string());
    runners.test_select.js_runner = Some("npm test".to_string());
    let changes = classify(&old, &runners);
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| c.kind == ChangeKind::Neutral));
    let keys: Vec<&str> = changes.iter().map(|c| c.key.as_str()).collect();
    assert!(keys.contains(&"test_select.python_runner"));
    assert!(keys.contains(&"test_select.js_runner"));

    let mut replaced = runners.clone();
    replaced.test_select.python_runner = Some("uv run pytest".to_string());
    let changes = classify(&runners, &replaced);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.python_runner");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);

    let mut roots = old.clone();
    roots.test_select.python_roots.push("src".to_string());
    let changes = classify(&old, &roots);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.python_roots");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
    let changes = classify(&roots, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
}

#[test]
fn classify_test_select_rust_args_loosens_only_when_features_go_away() {
    let kind = |old: &[&str], new: &[&str]| {
        let config = |args: &[&str]| {
            let mut config = base_config();
            config.test_select.rust_args = args.iter().map(ToString::to_string).collect();
            config
        };
        let changes = classify(&config(old), &config(new));
        assert_eq!(changes.len(), 1, "{old:?} -> {new:?}: {changes:?}");
        assert_eq!(changes[0].key, "test_select.rust_args");
        changes[0].kind
    };

    for (old, new) in [
        (&[][..], &["--all-features"][..]),
        (&[], &["--features", "a"]),
        (&["--features", "a"], &["--features=b,a"]),
        (&["--features", "a,b"], &["-F", "b", "-Fa"]),
        (&["--features", "a"], &["--all-features"]),
        (&["--no-default-features"], &[]),
        (&[], &["--locked"]),
        (&["--release"], &[]),
    ] {
        assert_eq!(kind(old, new), ChangeKind::Neutral, "{old:?} -> {new:?}");
    }
    for (old, new) in [
        (&["--all-features"][..], &[][..]),
        (&["--all-features"], &["--features", "a"]),
        (&["--features", "a,b"], &["--features", "a"]),
        (&["-F", "a"], &[]),
        (&[], &["--no-default-features"]),
    ] {
        assert_eq!(kind(old, new), ChangeKind::Loosening, "{old:?} -> {new:?}");
    }
}

#[test]
fn classify_test_select_dart_integration_tests_off_loosens_and_on_tightens() {
    let old = base_config();

    let mut on = old.clone();
    on.test_select.dart_integration_tests = true;
    let changes = classify(&old, &on);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.dart_integration_tests");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);

    let changes = classify(&on, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.dart_integration_tests");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "turned off");
}

#[test]
fn classify_test_select_dart_batch_is_neutral_both_ways() {
    let on = base_config();
    let mut off = on.clone();
    off.test_select.dart_batch = false;
    for (old, new, summary) in [(&on, &off, "true -> false"), (&off, &on, "false -> true")] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.dart_batch");
        assert_eq!(changes[0].kind, ChangeKind::Neutral);
        assert_eq!(changes[0].summary, summary);
    }
}

#[test]
fn classify_test_select_vitest_batch_is_neutral_every_way() {
    let unset = base_config();
    let mut on = unset.clone();
    on.test_select.vitest_batch = Some(true);
    let mut off = unset.clone();
    off.test_select.vitest_batch = Some(false);
    for (old, new, summary) in [
        (&unset, &off, "unset -> false"),
        (&off, &on, "false -> true"),
        (&on, &unset, "true -> unset"),
    ] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.vitest_batch");
        assert_eq!(changes[0].kind, ChangeKind::Neutral);
        assert_eq!(changes[0].summary, summary);
    }
}

#[test]
fn classify_test_select_separate_added_loosens_and_removed_tightens() {
    let old = base_config();

    let mut added = old.clone();
    added.test_select.separate.push("mobile/".to_string());
    let changes = classify(&old, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.separate");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "added separate folder `mobile/`");

    let changes = classify(&added, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.separate");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "removed separate folder `mobile/`");
}

#[test]
fn classify_probe_minutes_raise_loosens_and_lower_tightens() {
    let old = base_config();

    let mut raised = old.clone();
    raised.probe_minutes = 15.0;
    let changes = classify(&old, &raised);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from 10 min to 15 min");

    let mut lowered = old.clone();
    lowered.probe_minutes = 5.0;
    let changes = classify(&old, &lowered);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from 10 min to 5 min");

    // 0 switches probes off: stricter than any positive limit, and turning back on is loosening.
    let mut off = old.clone();
    off.probe_minutes = 0.0;
    let changes = classify(&old, &off);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from 10 min to off");

    let changes = classify(&off, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from off to 10 min");

    assert!(classify(&old, &old.clone()).is_empty());
    assert!(classify(&off, &off.clone()).is_empty());
}

#[test]
fn classify_probes_per_cycle_raise_loosens_and_lower_tightens() {
    let old = base_config();

    let mut raised = old.clone();
    raised.probes_per_cycle = 8;
    let changes = classify(&old, &raised);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probes_per_cycle");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from 5 to 8");

    let mut lowered = old.clone();
    lowered.probes_per_cycle = 2;
    let changes = classify(&old, &lowered);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probes_per_cycle");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from 5 to 2");

    let mut zero = old.clone();
    zero.probes_per_cycle = 0;
    let changes = classify(&old, &zero);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    let changes = classify(&zero, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
}

#[test]
fn classify_test_select_enforce_off_loosens_and_on_tightens() {
    let on = base_config();
    let mut off = on.clone();
    off.test_select.enforce = false;
    for (old, new, kind) in [
        (&on, &off, ChangeKind::Loosening),
        (&off, &on, ChangeKind::Stricter),
    ] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.enforce");
        assert_eq!(changes[0].kind, kind);
    }
}

#[test]
fn classify_test_select_exception_added_loosens_and_removed_tightens() {
    let none = base_config();
    let one = with_exception("why", "1.9.0");
    for (old, new, kind) in [
        (&none, &one, ChangeKind::Loosening),
        (&one, &none, ChangeKind::Stricter),
    ] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.exception.rust");
        assert_eq!(changes[0].kind, kind);
    }
}

#[test]
fn classify_test_select_exception_end_and_reason() {
    for (old, new, kind) in [
        ("1.9.0", "1.10.0", ChangeKind::Loosening),
        ("1.10.0", "1.9.0", ChangeKind::Stricter),
        ("2027-01-31", "2027-02-01", ChangeKind::Loosening),
        ("2027-02-01", "2027-01-31", ChangeKind::Stricter),
        ("1.9.0", "2027-01-31", ChangeKind::Loosening),
        ("2027-01-31", "1.9.0", ChangeKind::Loosening),
    ] {
        let changes = classify(&with_exception("why", old), &with_exception("why", new));
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.exception.rust");
        assert_eq!(changes[0].kind, kind, "{old} -> {new}");
    }

    let old = with_exception("why", "1.9.0");
    let changes = classify(&old, &with_exception("other", "1.9.0"));
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);

    // A new reason does not hide a later end.
    let changes = classify(&old, &with_exception("other", "2.0.0"));
    let kinds: Vec<ChangeKind> = changes.iter().map(|change| change.kind).collect();
    assert_eq!(kinds, [ChangeKind::Loosening, ChangeKind::Neutral]);
}

#[test]
fn first_file_with_enforce_false_needs_owner() {
    let toml = format!("{BASE_TOML}\n[test_select]\nenforce = false\n");
    assert_first_file_needs_owner(&toml, "test_select.enforce");
}

#[test]
fn first_file_with_exception_needs_owner() {
    let toml = format!(
        "{BASE_TOML}\n[[test_select.exception]]\nstack = \"rust\"\nreason = \"slow\"\nuntil = \"9999-12-31\"\n"
    );
    assert_first_file_needs_owner(&toml, "test_select.exception.rust");
}

#[test]
fn first_file_without_a_weakened_test_rule_is_accepted() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    assert!(!diff_working(&repo).expect("diff").has_loosening);
    let outcome = accept_for_start(&repo).expect("first accept");
    assert!(outcome.first_accept);
    assert!(accepted_path(&repo).exists());
}
