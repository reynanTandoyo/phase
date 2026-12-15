//! Integration tests for the `dossier` CLI adapter in `phase::dossier_cli`
//! (DEC-027): JSON parsing of `dossier list --kind finding --task <id> --json`
//! and the fail-closed error paths.

use std::fs;
use std::path::PathBuf;

use phase::dossier_cli::DossierCli;
use tempfile::TempDir;

/// A fake `dossier` script that prints fixed stdout and stderr, exits with a
/// fixed code and records its arguments.
struct FakeDossier {
    dir: TempDir,
    script: PathBuf,
}

impl FakeDossier {
    fn new(stdout: &str, stderr: &str, exit_code: i32) -> Self {
        let dir = TempDir::new().expect("create temp dir");
        let stdout_path = dir.path().join("stdout.txt");
        let stderr_path = dir.path().join("stderr.txt");
        let args_path = dir.path().join("args.txt");
        fs::write(&stdout_path, stdout).expect("write stdout fixture");
        fs::write(&stderr_path, stderr).expect("write stderr fixture");

        #[cfg(windows)]
        let script = {
            let path = dir.path().join("fake_dossier.cmd");
            let content = format!(
                "@echo off\r\necho %*> \"{}\"\r\ntype \"{}\"\r\ntype \"{}\" 1>&2\r\nexit /b {exit_code}\r\n",
                args_path.display(),
                stdout_path.display(),
                stderr_path.display()
            );
            fs::write(&path, content).expect("write fake_dossier.cmd");
            path
        };

        #[cfg(unix)]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join("fake_dossier.sh");
            let content = format!(
                "#!/bin/sh\necho \"$@\" > \"{}\"\ncat \"{}\"\ncat \"{}\" >&2\nexit {exit_code}\n",
                args_path.display(),
                stdout_path.display(),
                stderr_path.display()
            );
            fs::write(&path, content).expect("write fake_dossier.sh");
            let mut perms = fs::metadata(&path).expect("metadata").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).expect("chmod +x");
            path
        };

        Self { dir, script }
    }

    fn cli(&self) -> DossierCli {
        DossierCli::new(&self.script).with_cwd(self.dir.path())
    }

    fn args(&self) -> String {
        fs::read_to_string(self.dir.path().join("args.txt"))
            .expect("read recorded args")
            .trim()
            .to_string()
    }
}

const EMPTY_SAMPLE: &str = r#"{"data":[],"ok":true,"schema":"dossier.list.v1","warnings":[]}"#;

const ENTRIES_SAMPLE: &str = r#"{"data":[
  {"approved":"2026-12-15T21:54:23+01:00 by reyna","author":"reyna","created":"2026-12-15T21:54:23+01:00","id":"FND-010","kind":"finding","status":"approved","tags":[],"title":"Custom-launcher worktree not recorded","topic":"cli"},
  {"approved":null,"author":"reyna","created":"2026-12-15T21:55:47+01:00","id":"FND-011","kind":"finding","status":"draft","tags":["a","b"],"title":"A draft finding","topic":"cli","extra_unknown_field":true},
  {"approved":"2026-12-15T21:55:29+01:00 by reyna","author":"reyna","created":"2026-12-15T21:55:29+01:00","id":"FND-012","kind":"finding","status":"retired","tags":[],"title":"A retired finding","topic":"cli"}
],"ok":true,"schema":"dossier.list.v1","warnings":[]}"#;

const ERROR_SAMPLE: &str = r#"{"error":{"code":"NO_DOSSIER","message":"no DOSSIER folder found here or above; create one with: dossier init --code <code>"},"ok":false,"schema":"dossier.list.v1","warnings":[]}"#;

#[test]
fn findings_for_task_returns_empty_for_an_empty_list() {
    let fake = FakeDossier::new(EMPTY_SAMPLE, "", 0);
    let findings = fake.cli().findings_for_task("T-041").unwrap();
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn findings_for_task_returns_every_entry_id_of_any_status() {
    let fake = FakeDossier::new(ENTRIES_SAMPLE, "", 0);
    let findings = fake.cli().findings_for_task("T-066").unwrap();
    assert_eq!(findings, vec!["FND-010", "FND-011", "FND-012"]);
}

#[test]
fn findings_for_task_lists_findings_of_the_task_including_drafts() {
    let fake = FakeDossier::new(EMPTY_SAMPLE, "", 0);
    fake.cli().findings_for_task("T-066").unwrap();
    let args = fake.args();
    for expected in ["list", "--kind finding", "--task T-066", "--all", "--json"] {
        assert!(args.contains(expected), "missing `{expected}` in `{args}`");
    }
}

#[test]
fn findings_for_task_fails_on_an_error_envelope() {
    let fake = FakeDossier::new(ERROR_SAMPLE, "", 4);
    let err = fake.cli().findings_for_task("T-041").unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
    let message = err.to_string();
    assert!(message.contains("NO_DOSSIER"), "{message}");
    assert!(message.contains("no DOSSIER folder found"), "{message}");
}

#[test]
fn findings_for_task_fails_on_an_error_envelope_even_with_exit_zero() {
    let fake = FakeDossier::new(ERROR_SAMPLE, "", 0);
    let err = fake.cli().findings_for_task("T-041").unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
}

#[test]
fn findings_for_task_fails_on_a_non_zero_exit_with_text_output() {
    let fake = FakeDossier::new("", "error: unexpected argument '--task'\n", 2);
    let err = fake.cli().findings_for_task("T-041").unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
    assert!(
        err.to_string().contains("unexpected argument"),
        "{}",
        err.to_string()
    );
}

#[test]
fn findings_for_task_fails_on_ok_without_a_data_list() {
    let fake = FakeDossier::new(r#"{"ok":true}"#, "", 0);
    let err = fake.cli().findings_for_task("T-041").unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
}

#[test]
fn findings_for_task_fails_on_unparsable_output() {
    let fake = FakeDossier::new("not json at all", "", 0);
    let err = fake.cli().findings_for_task("T-041").unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
    assert!(err.to_string().contains("parse"), "{}", err.to_string());
}

#[test]
fn findings_for_task_fails_when_the_program_is_missing() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("no-such-dossier-binary");
    let err = DossierCli::new(&missing)
        .findings_for_task("T-041")
        .unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
    assert!(
        err.to_string().contains("failed to run dossier"),
        "{}",
        err.to_string()
    );
}
