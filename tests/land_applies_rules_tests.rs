//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::cmd::land::CleanMainWait;
use phase::state::PhaseKind;
use std::fs;
use std::time::Duration;
use support1::*;
use support2::*;

#[test]
fn second_land_applies_moved_target_rules_to_saved_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let wt1 = env.add_empty_worktree("t-001");
    fs::write(wt1.join("app.txt"), "branch 1\n").unwrap();
    git(&wt1, &["commit", "-am", "T-001: edit app"]);

    let wt2 = env.add_empty_worktree("t-002");
    fs::write(wt2.join("other.txt"), "branch 2\n").unwrap();
    git(&wt2, &["add", "other.txt"]);
    git(&wt2, &["commit", "-m", "T-002: add other"]);

    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    let short_wait = CleanMainWait {
        retry_interval: Duration::from_millis(20),
        wait_limit: Duration::from_millis(50),
    };

    // Part 1: T-001 fails on dirty app.txt; then main moves only in TODO.md (clean_ignore).
    fs::write(env.root().join("app.txt"), "local edit\n").unwrap();
    env.land_with_wait("T-001", &wt1, short_wait).unwrap_err();
    assert_eq!(count_lines(&log), 1);

    git(env.root(), &["checkout", "--", "app.txt"]);
    env.commit_on_main("TODO.md", "- note\n", "main: update TODO");

    let landed1 = env.land("T-001", &wt1).unwrap();
    assert_eq!(
        count_lines(&log),
        1,
        "TODO.md move between lands must keep saved check"
    );
    assert_eq!(landed1.data["land_check"]["status"], "reused");
    assert_eq!(landed1.data["land_check"]["runs"], 0);
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-001.json")
            .exists()
    );

    // Part 2: T-002 fails on dirty untracked other.txt; then main moves in src/a.rs (non-ignored).
    fs::write(env.root().join("other.txt"), "local other\n").unwrap();
    env.land_with_wait("T-002", &wt2, short_wait).unwrap_err();
    assert_eq!(count_lines(&log), 2);

    fs::remove_file(env.root().join("other.txt")).unwrap();
    fs::create_dir_all(env.root().join("src")).unwrap();
    env.commit_on_main("src/a.rs", "pub fn a() {}\n", "main: add src/a.rs");

    let landed2 = env.land("T-002", &wt2).unwrap();
    assert_eq!(
        count_lines(&log),
        3,
        "non-ignored target move between lands must repeat check"
    );
    assert_eq!(landed2.data["land_check"]["status"], "repeated");
    assert_eq!(landed2.data["land_check"]["runs"], 1);
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-002.json")
            .exists()
    );
}
