#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust::RustGraph;
use phase::select::rust_run::{RustBuild, RustRunner};
use phase::select::{FileUniverse, StackGraph, StackRunner};
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

struct DirectTracer;

impl phase::select::trace::Tracer for DirectTracer {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(
        &self,
        command: &str,
        options: &phase::runner::RunOptions,
        _log_dir: &Path,
    ) -> Result<(phase::runner::RunOutcome, phase::select::trace::TraceLog), phase::error::PhaseError>
    {
        let outcome = phase::runner::run_shell(command, options)?;
        Ok((outcome, phase::select::trace::TraceLog::default()))
    }
}

// ----------------- bins, examples, benches and skip-on-rerun (T-353)

#[test]
fn bin_with_tests_behind_a_macro_runs_untraced_and_traced() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/main.rs",
            "macro_rules! declare {\n    ($name:ident) => {\n        mod $name;\n    };\n}\ndeclare!(checks);\nfn main() {}\n",
        ),
        (
            "src/checks.rs",
            r#"#[cfg(test)]
mod tests {
    #[test]
    fn hidden_in_bin() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/ran.txt");
        std::fs::write(path, "ok\n").unwrap();
    }
}
"#,
        ),
    ];
    for (rel, content) in files {
        write_file(root, rel, content);
    }
    let universe = FileUniverse::from_entries(files.map(|(rel, _)| (rel, "blob")));
    let mut projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1);
    let project = projects.remove(0);
    let unit = project
        .units
        .iter()
        .find(|u| u.id == "rust:demo:bin:demo")
        .expect("bin unit");

    let results = RustRunner::default()
        .run(root, &project, &[unit], Echo::Silent)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].passed);
    assert_eq!(fs::read_to_string(root.join("ran.txt")).unwrap(), "ok\n");

    fs::remove_file(root.join("ran.txt")).unwrap();
    let build = RustBuild::build(
        root,
        &project,
        &[unit],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
    assert_eq!(build.failed(unit), None);
    let inputs = build.unit_inputs(unit);
    assert_eq!(inputs.untraceable, None);
    assert!(has_file(&inputs.files, "src/main.rs"), "{:?}", inputs.files);
    assert!(
        has_file(&inputs.files, "src/checks.rs"),
        "{:?}",
        inputs.files
    );
    let command = build.unit_command(unit).expect("bin command");
    let options = command.env.iter().fold(
        phase::runner::RunOptions::new().cwd(&command.cwd),
        |options, (name, value)| options.env(name, value),
    );
    let outcome = phase::runner::run_shell(&command.command, &options).unwrap();
    assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
    assert_eq!(fs::read_to_string(root.join("ran.txt")).unwrap(), "ok\n");

    // Failing hidden test fails the bin unit.
    write_file(
        root,
        "src/checks.rs",
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn hidden_in_bin() {\n        panic!(\"boom\");\n    }\n}\n",
    );
    let results = RustRunner::default()
        .run(root, &project, &[unit], Echo::Silent)
        .unwrap();
    assert!(!results[0].passed);
}

#[test]
fn bin_without_tests_runs_once_then_is_skipped() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test User"]);
    write_file(root, ".gitignore", "target/\n");
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"plain\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(root, "src/main.rs", "fn main() {}\n");
    write_file(root, "phase.toml", "live_check_cmd = \"true\"\n");
    let lock = std::process::Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        lock.status.success(),
        "cargo generate-lockfile failed: {}",
        String::from_utf8_lossy(&lock.stderr)
    );
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "initial commit"]);

    let ctx = phase::cmd::Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let tracers = || Box::new(DirectTracer) as Box<dyn phase::select::trace::Tracer>;
    let ids = |report: &phase::cmd::Report, key: &str| -> Vec<String> {
        report.data[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    };

    // First run builds and runs the empty bin test binary and records its pass.
    let first = phase::cmd::test_changed::run_with_tracer(
        &phase::cli::TestChangedArgs::default(),
        &ctx,
        &tracers,
    )
    .unwrap();
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(ids(&first, "selected"), ["rust:plain:bin:plain"]);
    assert!(ids(&first, "skipped").is_empty());

    // Second run with nothing changed skips it.
    let second = phase::cmd::test_changed::run_with_tracer(
        &phase::cli::TestChangedArgs::default(),
        &ctx,
        &tracers,
    )
    .unwrap();
    assert!(second.failed.is_none(), "{}", second.human);
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(ids(&second, "skipped"), ["rust:plain:bin:plain"]);

    // Changing src/main.rs selects it again.
    write_file(root, "src/main.rs", "fn main() { let _ = 1; }\n");
    let after_edit = phase::cmd::test_changed::run_with_tracer(
        &phase::cli::TestChangedArgs {
            dry_run: true,
            ..phase::cli::TestChangedArgs::default()
        },
        &ctx,
        &tracers,
    )
    .unwrap();
    assert_eq!(ids(&after_edit, "selected"), ["rust:plain:bin:plain"]);
}
