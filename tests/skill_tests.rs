//! Integration tests for `phase skill install|uninstall` (DEC-007). The command
//! runs against temporary git repositories; the prerequisite check (todo and
//! dossier on `PATH`) is not part of the command, so these call it directly.

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::cli::{Harness, HarnessArgs, SkillAction, SkillArgs};
use phase::cmd::Ctx;
use phase::cmd::Report;
use phase::cmd::help::{ORCHESTRATOR_PLAYBOOK, WORKER_PLAYBOOK};
use phase::cmd::skill::{self, SKILL_MD};
use phase::error::PhaseError;
use serde_json::json;
use tempfile::TempDir;

const CLAUDE_FILE: &str = ".claude/skills/phase/SKILL.md";
const ANTIGRAVITY_FILE: &str = ".agents/skills/phase/SKILL.md";
const CLAUDE_SETTINGS: &str = ".claude/settings.json";

/// A fresh git repository.
fn repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let status = Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["init", "-q", "-b", "main"])
        .status()
        .unwrap();
    assert!(status.success());
    dir
}

fn ctx(dir: &Path) -> Ctx {
    Ctx {
        json: true,
        dir: dir.to_path_buf(),
        quiet: true,
    }
}

fn install(dir: &Path, harness: Harness) -> Result<Report, PhaseError> {
    skill::run(
        &SkillArgs {
            action: SkillAction::Install(HarnessArgs { harness }),
        },
        &ctx(dir),
    )
}

fn uninstall(dir: &Path, harness: Harness) -> Result<Report, PhaseError> {
    skill::run(
        &SkillArgs {
            action: SkillAction::Uninstall(HarnessArgs { harness }),
        },
        &ctx(dir),
    )
}

fn read(dir: &Path, file: &str) -> String {
    fs::read_to_string(dir.join(file)).unwrap()
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn skill_text_has_frontmatter_the_five_states_and_both_playbooks() {
    let mut lines = SKILL_MD.lines();
    assert_eq!(lines.next(), Some("---"));
    let frontmatter: Vec<&str> = lines.by_ref().take_while(|line| *line != "---").collect();
    assert!(frontmatter.contains(&"name: phase"), "{frontmatter:?}");
    assert!(
        frontmatter
            .iter()
            .any(|line| line.starts_with("description: ")),
        "{frontmatter:?}"
    );

    for state in ["CODE", "TEST", "BUILD", "LIVE_TEST", "DONE"] {
        assert!(SKILL_MD.contains(state), "missing state {state}");
    }
    assert!(SKILL_MD.contains(ORCHESTRATOR_PLAYBOOK));
    assert!(SKILL_MD.contains(WORKER_PLAYBOOK));
    assert!(SKILL_MD.contains("todo verify --wave"));

    // Header first, then the orchestrator playbook, then the worker playbook.
    let orchestrator = SKILL_MD.find(ORCHESTRATOR_PLAYBOOK).unwrap();
    let worker = SKILL_MD.find(WORKER_PLAYBOOK).unwrap();
    assert!(orchestrator > 0);
    assert!(orchestrator < worker);
}

#[test]
fn install_all_writes_both_skill_files_with_the_embedded_text() {
    let dir = repo();
    let report = install(dir.path(), Harness::All).unwrap();

    assert_eq!(read(dir.path(), CLAUDE_FILE), SKILL_MD);
    assert_eq!(read(dir.path(), ANTIGRAVITY_FILE), SKILL_MD);
    assert_eq!(report.command, "skill install");
    assert_eq!(report.next, vec!["phase status --json".to_owned()]);
    assert_eq!(
        report.data,
        json!({
            "harnesses": [
                {"harness": "claude", "file": CLAUDE_FILE, "changed": true, "installed": true},
                {"harness": "antigravity", "file": ANTIGRAVITY_FILE, "changed": true, "installed": true},
            ]
        })
    );
}

#[test]
fn install_one_harness_writes_only_its_own_directory() {
    let dir = repo();
    install(dir.path(), Harness::Claude).unwrap();
    assert!(dir.path().join(CLAUDE_FILE).is_file());
    assert!(!dir.path().join(".agents").exists());

    let other = repo();
    install(other.path(), Harness::Antigravity).unwrap();
    assert!(other.path().join(ANTIGRAVITY_FILE).is_file());
    assert!(!other.path().join(".claude").exists());
}

#[test]
fn second_install_reports_no_change() {
    let dir = repo();
    install(dir.path(), Harness::All).unwrap();
    let report = install(dir.path(), Harness::All).unwrap();

    assert_eq!(read(dir.path(), CLAUDE_FILE), SKILL_MD);
    assert_eq!(report.data["harnesses"][0]["changed"], false);
    assert_eq!(report.data["harnesses"][1]["changed"], false);
    assert!(report.human.contains("already installed, no change"));
}

#[test]
fn install_overwrites_a_stale_skill_file() {
    let dir = repo();
    write(dir.path(), CLAUDE_FILE, "an older playbook\n");

    let report = install(dir.path(), Harness::Claude).unwrap();

    assert_eq!(read(dir.path(), CLAUDE_FILE), SKILL_MD);
    assert_eq!(report.data["harnesses"][0]["changed"], true);
}

#[test]
fn install_leaves_other_harness_config_alone() {
    let dir = repo();
    let settings = "{\n  \"hooks\": {}\n}\n";
    write(dir.path(), CLAUDE_SETTINGS, settings);

    install(dir.path(), Harness::All).unwrap();

    assert_eq!(read(dir.path(), CLAUDE_SETTINGS), settings);
}

#[test]
fn uninstall_removes_skill_files_and_their_empty_directories() {
    let dir = repo();
    install(dir.path(), Harness::All).unwrap();

    let report = uninstall(dir.path(), Harness::All).unwrap();

    assert!(!dir.path().join(CLAUDE_FILE).exists());
    assert!(!dir.path().join(ANTIGRAVITY_FILE).exists());
    assert!(!dir.path().join(".claude/skills/phase").exists());
    assert!(!dir.path().join(".agents/skills/phase").exists());
    assert_eq!(report.command, "skill uninstall");
    assert_eq!(report.data["harnesses"][0]["changed"], true);
    assert_eq!(report.data["harnesses"][0]["installed"], false);
    assert_eq!(report.data["harnesses"][1]["changed"], true);
}

#[test]
fn uninstall_keeps_other_files_in_the_skill_directory() {
    let dir = repo();
    install(dir.path(), Harness::Claude).unwrap();
    write(dir.path(), ".claude/skills/phase/notes.md", "keep me\n");

    uninstall(dir.path(), Harness::Claude).unwrap();

    assert!(!dir.path().join(CLAUDE_FILE).exists());
    assert_eq!(
        read(dir.path(), ".claude/skills/phase/notes.md"),
        "keep me\n"
    );
}

#[test]
fn uninstall_without_an_install_is_a_no_op() {
    let dir = repo();

    let report = uninstall(dir.path(), Harness::All).unwrap();

    assert_eq!(report.data["harnesses"][0]["changed"], false);
    assert_eq!(report.data["harnesses"][1]["changed"], false);
    assert!(report.human.contains("no phase skill to remove"));
    assert!(!dir.path().join(".claude").exists());
    assert!(!dir.path().join(".agents").exists());
}

#[test]
fn install_then_uninstall_then_install_writes_the_skill_again() {
    let dir = repo();
    install(dir.path(), Harness::All).unwrap();
    uninstall(dir.path(), Harness::All).unwrap();

    let report = install(dir.path(), Harness::All).unwrap();

    assert_eq!(read(dir.path(), CLAUDE_FILE), SKILL_MD);
    assert_eq!(read(dir.path(), ANTIGRAVITY_FILE), SKILL_MD);
    assert_eq!(report.data["harnesses"][0]["changed"], true);
}

#[test]
fn install_outside_a_git_repository_is_refused() {
    let dir = tempfile::tempdir().unwrap();

    let error = install(dir.path(), Harness::All).unwrap_err();

    assert_eq!(error.code(), "git_error");
    assert!(!dir.path().join(CLAUDE_FILE).exists());
}

#[test]
fn skill_text_describes_the_machine_queue() {
    assert!(SKILL_MD.contains("## The machine queue"));
    assert!(SKILL_MD.contains("skip the line"));
    assert!(SKILL_MD.contains("phase advance"));
    assert!(SKILL_MD.contains("phase queue free-screen"));
    assert!(SKILL_MD.contains("do not start the app or test"));
    assert!(SKILL_MD.contains("without pauses"));
    assert!(SKILL_MD.contains("other projects wait"));
}

#[test]
fn skill_text_describes_covered_task_checks() {
    assert!(SKILL_MD.contains("PHASE_COVERED_CHECKS_PATH"));
    assert!(SKILL_MD.contains("PHASE_TASK_CHECKS_PATH"));
    assert!(!SKILL_MD.contains("before the deferred task checks and `test_cmd`"));
}

#[test]
fn skill_text_mentions_phase_history() {
    assert!(SKILL_MD.contains("phase history"));
    assert!(SKILL_MD.contains("how long things take"));
    assert!(SKILL_MD.contains("failed before"));
}

#[test]
fn skill_text_describes_plain_runs_and_probes() {
    assert!(SKILL_MD.contains("## Plain runs and probes"));
    assert!(SKILL_MD.contains("phase run probe"));
    assert!(SKILL_MD.contains("passed only"));
    assert!(SKILL_MD.contains("cargo build --release --example probe"));
}

#[test]
fn skill_text_states_the_single_test_selection_rule() {
    assert!(
        SKILL_MD.contains(
            "Tests are chosen by `phase test-changed`. Never write your own selection and never set a whole-suite `test_cmd`."
        )
    );
    assert!(SKILL_MD.contains("phase run test --all"));
    assert!(!SKILL_MD.contains("PHASE_CHANGED_FILES"));
}
