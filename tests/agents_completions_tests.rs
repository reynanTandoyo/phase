//! Integration tests for `phase agents install|check` (DEC-007) and
//! `phase completions <shell>` (T-026).
//!
//! The agents tests call the command module directly inside temporary git
//! repositories, so they do not depend on todo or dossier being installed. The
//! completions tests run the real binary, because completions skip the
//! prerequisite check.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use clap_complete::aot::Shell;
use phase::cli::{AgentsAction, AgentsArgs, AgentsCheckArgs, AgentsInstallArgs, CompletionsArgs};
use phase::cmd::agents::{BEGIN_MARKER, END_MARKER, FILE_NAME};
use phase::cmd::{Ctx, Report, agents, completions};
use phase::error::PhaseError;
use serde_json::Value;
use tempfile::TempDir;

/// A fresh git repository in a temporary directory.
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
        json: false,
        dir: dir.to_path_buf(),
        quiet: true,
    }
}

/// Runs `phase agents install` in `dir`.
fn install_in(dir: &Path) -> Result<Report, PhaseError> {
    agents::run(
        &AgentsArgs {
            action: AgentsAction::Install(AgentsInstallArgs {}),
        },
        &ctx(dir),
    )
}

/// Runs `phase agents check` in `dir`.
fn check_in(dir: &Path) -> Result<Report, PhaseError> {
    agents::run(
        &AgentsArgs {
            action: AgentsAction::Check(AgentsCheckArgs {}),
        },
        &ctx(dir),
    )
}

fn agents_file(dir: &Path) -> std::path::PathBuf {
    dir.join(FILE_NAME)
}

fn read_agents(dir: &Path) -> String {
    fs::read_to_string(agents_file(dir)).unwrap()
}

fn write_agents(dir: &Path, text: &str) {
    fs::write(agents_file(dir), text).unwrap();
}

fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

/// The stale block used to test replacement: same markers, old wording.
fn stale_block() -> String {
    format!("{BEGIN_MARKER}\nold wording that install must replace\n{END_MARKER}\n")
}

const TODO_BLOCK: &str = "<!-- todo:begin -->\nTODO RULES\n<!-- todo:end -->\n";
const DOSSIER_BLOCK: &str = "<!-- dossier:begin -->\nDOSSIER RULES\n<!-- dossier:end -->\n";

#[test]
fn install_creates_agents_md_with_the_block_when_missing() {
    let dir = repo();
    let report = install_in(dir.path()).unwrap();

    let text = read_agents(dir.path());
    assert!(text.starts_with(BEGIN_MARKER), "{text}");
    assert!(text.ends_with(&format!("{END_MARKER}\n")), "{text}");
    assert_eq!(count(&text, BEGIN_MARKER), 1);
    assert_eq!(count(&text, END_MARKER), 1);
    assert!(text.contains("phase help orchestrator"), "{text}");
    assert!(text.contains("phase help worker"), "{text}");
    assert!(text.contains("phase dispatch"), "{text}");
    assert!(
        text.contains("Tests are chosen by `phase test-changed`. Never write your own selection and never set a whole-suite `test_cmd`."),
        "{text}"
    );
    assert!(!text.contains("PHASE_CHANGED_FILES"), "{text}");
    assert_eq!(report.data["placement"], "created");
    assert_eq!(report.data["changed"], true);
    assert_eq!(report.next, vec!["phase agents check".to_owned()]);
}

#[test]
fn install_twice_changes_nothing_the_second_time() {
    let dir = repo();
    install_in(dir.path()).unwrap();
    let first = read_agents(dir.path());

    let report = install_in(dir.path()).unwrap();

    assert_eq!(read_agents(dir.path()), first);
    assert_eq!(report.data["placement"], "current");
    assert_eq!(report.data["changed"], false);
}

#[test]
fn install_appends_after_existing_todo_and_dossier_blocks() {
    let dir = repo();
    let existing = format!("# Rules\n\n{TODO_BLOCK}\n{DOSSIER_BLOCK}");
    write_agents(dir.path(), &existing);

    let report = install_in(dir.path()).unwrap();

    let text = read_agents(dir.path());
    assert!(text.starts_with(&existing), "{text}");
    assert!(text.contains(&format!("\n\n{BEGIN_MARKER}\n")), "{text}");
    assert_eq!(count(&text, BEGIN_MARKER), 1);
    assert_eq!(report.data["placement"], "appended");
}

#[test]
fn install_replaces_a_stale_block_in_place_and_keeps_every_other_line() {
    let dir = repo();
    let before = format!("intro line\n\n{TODO_BLOCK}\n");
    let after = "\ntrailer line\n";
    let existing = format!("{before}{}{after}", stale_block());
    write_agents(dir.path(), &existing);

    let report = install_in(dir.path()).unwrap();

    let text = read_agents(dir.path());
    assert!(!text.contains("old wording"), "{text}");
    assert!(text.starts_with(&before), "{text}");
    assert!(text.ends_with(after), "{text}");
    assert!(text.contains(TODO_BLOCK), "{text}");
    assert_eq!(count(&text, BEGIN_MARKER), 1);
    assert_eq!(count(&text, END_MARKER), 1);
    assert_eq!(report.data["placement"], "replaced");
    assert_eq!(report.data["changed"], true);

    let again = install_in(dir.path()).unwrap();
    assert_eq!(again.data["placement"], "current");
    assert_eq!(read_agents(dir.path()), text);
}

#[test]
fn install_keeps_crlf_line_endings_throughout() {
    let dir = repo();
    write_agents(dir.path(), "one\r\ntwo\r\n");

    install_in(dir.path()).unwrap();

    let text = read_agents(dir.path());
    assert!(text.contains(&format!("{BEGIN_MARKER}\r\n")), "{text:?}");
    assert_eq!(
        count(&text, "\n"),
        count(&text, "\r\n"),
        "a bare LF crept in: {text:?}"
    );

    let again = install_in(dir.path()).unwrap();
    assert_eq!(again.data["placement"], "current");
}

#[test]
fn install_from_a_subdirectory_writes_to_the_repository_root() {
    let dir = repo();
    let sub = dir.path().join("nested");
    fs::create_dir(&sub).unwrap();

    install_in(&sub).unwrap();

    assert!(agents_file(dir.path()).exists());
    assert!(!agents_file(&sub).exists());
}

#[test]
fn check_passes_after_install_and_writes_nothing() {
    let dir = repo();
    install_in(dir.path()).unwrap();
    let before = read_agents(dir.path());

    let report = check_in(dir.path()).unwrap();

    assert_eq!(report.data["current"], true);
    assert_eq!(read_agents(dir.path()), before);
}

#[test]
fn check_fails_with_exit_1_when_agents_md_is_missing_and_creates_nothing() {
    let dir = repo();

    let error = check_in(dir.path()).unwrap_err();

    assert_eq!(error.exit_code(), 1);
    assert_eq!(error.code(), "gate_refused");
    assert_eq!(error.to_string(), "AGENTS.md does not exist");
    assert_eq!(error.fixes(), ["phase agents install".to_owned()]);
    assert!(!agents_file(dir.path()).exists());
}

#[test]
fn check_fails_with_exit_1_when_the_block_is_absent() {
    let dir = repo();
    let existing = format!("# Rules\n\n{TODO_BLOCK}");
    write_agents(dir.path(), &existing);

    let error = check_in(dir.path()).unwrap_err();

    assert_eq!(error.exit_code(), 1);
    assert_eq!(error.to_string(), "AGENTS.md has no phase block");
    assert_eq!(read_agents(dir.path()), existing);
}

#[test]
fn check_fails_with_exit_1_when_the_block_is_out_of_date_and_leaves_it_alone() {
    let dir = repo();
    let existing = format!("intro\n\n{}", stale_block());
    write_agents(dir.path(), &existing);

    let error = check_in(dir.path()).unwrap_err();

    assert_eq!(error.exit_code(), 1);
    assert_eq!(
        error.to_string(),
        "the phase block in AGENTS.md is out of date"
    );
    assert_eq!(read_agents(dir.path()), existing);
}

#[test]
fn check_passes_again_once_install_has_fixed_a_stale_block() {
    let dir = repo();
    write_agents(dir.path(), &stale_block());
    assert_eq!(check_in(dir.path()).unwrap_err().exit_code(), 1);

    install_in(dir.path()).unwrap();

    assert!(check_in(dir.path()).is_ok());
}

#[test]
fn an_unclosed_block_is_refused_by_install_and_check_without_writing() {
    let dir = repo();
    let existing = format!("{TODO_BLOCK}\n{BEGIN_MARKER}\nno end marker here\n");
    write_agents(dir.path(), &existing);

    let install_error = install_in(dir.path()).unwrap_err();
    assert_eq!(install_error.exit_code(), 2);
    assert_eq!(install_error.code(), "config_error");
    assert!(install_error.hint().is_some());

    let check_error = check_in(dir.path()).unwrap_err();
    assert_eq!(check_error.exit_code(), 2);

    assert_eq!(read_agents(dir.path()), existing);
}

#[test]
fn a_repeated_block_is_refused_instead_of_guessed_at() {
    let dir = repo();
    let existing = format!("{}{}", stale_block(), stale_block());
    write_agents(dir.path(), &existing);

    let error = install_in(dir.path()).unwrap_err();

    assert_eq!(error.exit_code(), 2);
    assert_eq!(read_agents(dir.path()), existing);
}

/// Runs `phase <args>` with the real binary and no stdin.
fn phase(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_phase"))
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

/// The shells completions are generated for, with the text each script must contain.
fn shell_markers() -> [(&'static str, Shell, &'static str); 5] {
    [
        (
            "powershell",
            Shell::PowerShell,
            "Register-ArgumentCompleter -Native -CommandName 'phase'",
        ),
        ("bash", Shell::Bash, "complete -F _phase"),
        ("zsh", Shell::Zsh, "#compdef phase"),
        ("fish", Shell::Fish, "complete -c phase"),
        (
            "elvish",
            Shell::Elvish,
            "set edit:completion:arg-completer[phase]",
        ),
    ]
}

#[test]
fn completions_print_a_script_for_each_supported_shell() {
    for (name, _, marker) in shell_markers() {
        let output = phase(&["completions", name]);

        assert!(output.status.success(), "{name}: {output:?}");
        let script = String::from_utf8(output.stdout).unwrap();
        assert!(script.contains(marker), "{name} script lacks {marker:?}");
        assert!(output.stderr.is_empty(), "{name} wrote to stderr");
    }
}

#[test]
fn completions_report_the_shell_and_script_in_json() {
    let output = phase(&["--json", "completions", "zsh"]);

    assert!(output.status.success(), "{output:?}");
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "completions");
    assert_eq!(envelope["data"]["shell"], "zsh");
    let script = envelope["data"]["script"].as_str().unwrap();
    assert!(script.contains("#compdef phase"), "{script}");
}

#[test]
fn completions_library_report_matches_the_shell_it_was_given() {
    for (name, shell, marker) in shell_markers() {
        let report = completions::run(&CompletionsArgs { shell }, &ctx(Path::new("."))).unwrap();

        assert_eq!(report.command, "completions");
        assert_eq!(report.data["shell"], name);
        let script = report.data["script"].as_str().unwrap();
        assert!(script.contains(marker), "{name}: {script}");
    }
}

#[test]
fn completions_reject_a_shell_that_is_not_supported() {
    let output = phase(&["completions", "tcsh"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}
