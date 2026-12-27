#[path = "support/guard_rules.rs"]
mod support;

use phase::config::PhaseConfig;
use phase::guard::rules::{evaluate, is_inside};
use phase::state::{CycleState, PhaseKind, StampOutcome};
use support::*;

fn live_edit_blocked(path: &str) -> bool {
    blocked(&decide(
        &edit(path),
        PhaseKind::LiveTest,
        &CycleState::default(),
        false,
    ))
}

// ---- BUILD and the test stamp (DEC-019) ----

#[test]
fn build_blocks_release_builds_without_a_test_stamp() {
    let decision = decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state_with(None),
        false,
    );
    assert!(blocked(&decision));
    assert!(
        reason(&decision).contains("no test run"),
        "{}",
        reason(&decision)
    );
}

#[test]
fn build_blocks_release_builds_when_the_last_test_run_failed() {
    let state = state_with(Some(stamp(StampOutcome::Fail)));
    let decision = decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state,
        true,
    );
    assert!(blocked(&decision));
    assert!(
        reason(&decision).contains("failed"),
        "{}",
        reason(&decision)
    );
}

#[test]
fn build_blocks_release_builds_when_the_test_stamp_is_stale() {
    let state = state_with(Some(stamp(StampOutcome::Pass)));
    let decision = decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state,
        false,
    );
    assert!(blocked(&decision));
    assert!(reason(&decision).contains("stale"), "{}", reason(&decision));
}

#[test]
fn build_allows_release_builds_only_with_a_fresh_passing_stamp() {
    let state = state_with(Some(stamp(StampOutcome::Pass)));
    assert!(!blocked(&decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state,
        true
    )));
}

#[test]
fn build_never_blocks_tests_debug_builds_or_edits() {
    // Without any stamp, only release and app builds are held back in BUILD.
    let state = state_with(None);
    for command in ["cargo test", "cargo build", "cargo fmt"] {
        assert!(
            !blocked(&decide(&shell(command), PhaseKind::Build, &state, false)),
            "BUILD should allow `{command}` without a stamp"
        );
    }
    assert!(!blocked(&decide(
        &edit(&inside("src/lib.rs")),
        PhaseKind::Build,
        &state,
        false
    )));
}

// ---- LIVE_TEST (live_edit_allowlist) ----

#[test]
fn live_test_allows_edits_to_the_allowlisted_files() {
    assert!(!live_edit_blocked(&inside("TODO.md")));
    assert!(!live_edit_blocked(&inside("TODO-archive.md")));
    assert!(!live_edit_blocked(&inside("DOSSIER/decisions/DEC-020.md")));
    assert!(!live_edit_blocked("TODO.md"));
    assert!(!live_edit_blocked("./DOSSIER/assumptions/ASM-001.md"));
}

#[test]
fn live_test_blocks_edits_to_source_and_config_files() {
    assert!(live_edit_blocked(&inside("src/guard/rules.rs")));
    assert!(live_edit_blocked(&inside("Cargo.toml")));
    assert!(live_edit_blocked("Cargo.lock"));
    assert!(live_edit_blocked(&inside("DOSSIER-old/note.md")));
    assert!(live_edit_blocked(&inside("TODO.md.rs")));
}

#[test]
fn live_test_blocks_paths_with_parent_segments() {
    assert!(live_edit_blocked("DOSSIER/../src/lib.rs"));
    assert!(live_edit_blocked(&inside("DOSSIER/../src/lib.rs")));
    assert!(live_edit_blocked("../phase/TODO.md"));
    assert!(live_edit_blocked(&inside("DOSSIER/../../phase/TODO.md")));
    assert!(live_edit_blocked("DOSSIER\\..\\src\\lib.rs"));
}

#[test]
fn live_test_blocks_files_outside_the_repository() {
    assert!(live_edit_blocked(&outside()));
    assert!(live_edit_blocked("/elsewhere/TODO.md"));
    assert!(live_edit_blocked("C:/elsewhere/DOSSIER/x.md"));
}

#[test]
fn live_test_blocks_an_edit_that_names_no_file() {
    let decision = decide(
        &edit(""),
        PhaseKind::LiveTest,
        &CycleState::default(),
        false,
    );
    assert!(blocked(&decision));
    assert!(
        reason(&decision).contains("names no file"),
        "{}",
        reason(&decision)
    );
}

#[test]
fn live_test_allows_every_edit_when_block_edits_in_live_test_is_off() {
    let config = compiled(PhaseConfig {
        block_edits_in_live_test: false,
        ..base()
    });
    let decision = evaluate(
        &edit(&inside("src/guard/rules.rs")),
        PhaseKind::LiveTest,
        &config,
        &CycleState::default(),
        false,
        &root(),
    );
    assert!(!blocked(&decision));
}

#[test]
fn live_test_uses_a_custom_allowlist_in_place_of_the_default() {
    let config = compiled(PhaseConfig {
        live_edit_allowlist: vec!["docs/notes.md".to_string(), "logs/".to_string()],
        ..base()
    });
    let check = |path: &str| {
        blocked(&evaluate(
            &edit(path),
            PhaseKind::LiveTest,
            &config,
            &CycleState::default(),
            false,
            &root(),
        ))
    };
    assert!(!check(&inside("docs/notes.md")));
    assert!(!check(&inside("logs/run.log")));
    assert!(check(&inside("TODO.md")), "default entries are replaced");
    assert!(check(&inside("src/lib.rs")));
}

// ---- allowlist matching ----

#[test]
fn file_entries_match_only_that_file() {
    assert!(allowlisted("TODO.md", &["TODO.md"]));
    assert!(!allowlisted("TODO.md.bak", &["TODO.md"]));
    assert!(!allowlisted("docs/TODO.md", &["TODO.md"]));
    assert!(!allowlisted("TODO", &["TODO.md"]));
}

#[test]
fn directory_entries_match_files_below_them_only() {
    assert!(allowlisted("DOSSIER/decisions/DEC-001.md", &["DOSSIER/"]));
    assert!(!allowlisted("DOSSIER", &["DOSSIER/"]));
    assert!(!allowlisted("DOSSIER-old/x.md", &["DOSSIER/"]));
    assert!(!allowlisted("DOSSIERX", &["DOSSIER/"]));
}

#[test]
fn dot_segments_are_ignored_in_entries_and_paths() {
    assert!(allowlisted("TODO.md", &["./TODO.md"]));
    assert!(allowlisted("./TODO.md", &["TODO.md"]));
    assert!(allowlisted("./DOSSIER/x.md", &["./DOSSIER/"]));
}

#[test]
fn entries_with_parent_segments_never_match() {
    assert!(!allowlisted("TODO.md", &["../TODO.md"]));
    assert!(!allowlisted("src/lib.rs", &["DOSSIER/../src/"]));
    assert!(!allowlisted("DOSSIER/../src/lib.rs", &["DOSSIER/../src/"]));
}

#[test]
fn empty_and_dot_paths_are_never_allowed() {
    assert!(!allowlisted("", &["./"]));
    assert!(!allowlisted(".", &["./"]));
    assert!(!allowlisted("", &[""]));
}

#[test]
fn absolute_paths_are_measured_from_the_repository_root() {
    let list = ["TODO.md", "DOSSIER/"];
    assert!(allowlisted(&inside("TODO.md"), &list));
    assert!(allowlisted(&inside("DOSSIER/x.md"), &list));
    assert!(!allowlisted(&inside("src/lib.rs"), &list));
    assert!(!allowlisted(&outside(), &list));
}

#[test]
fn absolute_entries_inside_the_repository_match_too() {
    assert!(allowlisted("TODO.md", &[inside("TODO.md").as_str()]));
    assert!(!allowlisted(&outside(), &[inside("TODO.md").as_str()]));
}

#[test]
fn windows_paths_accept_either_separator_and_ignore_case() {
    if cfg!(windows) {
        assert!(allowlisted("dossier\\decisions\\x.md", &["DOSSIER/"]));
        assert!(allowlisted("todo.md", &["TODO.md"]));
        assert!(allowlisted("c:\\Project\\phase\\TODO.md", &["TODO.md"]));
        assert!(!allowlisted(
            "c:\\Project\\phase\\src\\lib.rs",
            &["DOSSIER/"]
        ));
    } else {
        // Off Windows a backslash is an ordinary file-name character.
        assert!(!allowlisted("DOSSIER\\x.md", &["DOSSIER/"]));
    }
}

// ---- is_inside (T-075) ----

#[test]
fn is_inside_accepts_absolute_paths_under_the_root() {
    assert!(is_inside(&inside("src/x.rs"), &root()));
    assert!(is_inside(&inside("TODO.md"), &root()));
    assert!(is_inside(&inside("./src/x.rs"), &root()));
    assert!(is_inside(&root().display().to_string(), &root()));
}

#[test]
fn is_inside_rejects_absolute_paths_outside_the_root() {
    assert!(!is_inside(&outside(), &root()));
    assert!(!is_inside("/elsewhere/notes.md", &root()));
    assert!(!is_inside("C:/elsewhere/notes.md", &root()));
    let parent = root().parent().map(|path| path.display().to_string());
    assert!(!is_inside(&parent.unwrap_or_default(), &root()));
}

#[test]
fn is_inside_rejects_paths_with_parent_segments() {
    assert!(!is_inside(&inside("src/../x.rs"), &root()));
    assert!(!is_inside(&inside("../phase/x.rs"), &root()));
    assert!(!is_inside(&inside("../../elsewhere/x.rs"), &root()));
}

#[test]
fn is_inside_never_accepts_a_relative_or_empty_path() {
    assert!(!is_inside("src/x.rs", &root()));
    assert!(!is_inside("./TODO.md", &root()));
    assert!(!is_inside("", &root()));
    assert!(!is_inside(".", &root()));
}

#[test]
fn is_inside_ignores_case_and_separator_differences_on_windows() {
    if cfg!(windows) {
        assert!(is_inside("c:\\project\\PHASE\\src\\x.rs", &root()));
        assert!(is_inside("C:\\Project\\phase/src\\x.rs", &root()));
        assert!(!is_inside("c:\\project\\phase-other\\x.rs", &root()));
    } else {
        assert!(!is_inside("/project/PHASE/src/x.rs", &root()));
        assert!(!is_inside("/Project\\phase\\src\\x.rs", &root()));
    }
}
