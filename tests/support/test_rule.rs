//! Shared helpers of the `test_rule_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs, StartArgs, StatusArgs};
use phase::cmd::lifecycle::{Lifecycle, run_in};
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::cmd::{Ctx, Report, status};
use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::integrity;
use phase::select::mark::root_key;
use phase::state::{CycleState, JournalEntry, PhaseKind, StampOutcome, StateStore};
use phase::todo_cli::{TaskInfo, VerifyWaveOutcome};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

pub type Files<'a> = &'a [(&'a str, &'a str)];

pub const JS: Files = &[
    ("web/package.json", "{\"name\":\"demo\"}\n"),
    ("web/a.test.js", "export {};\n"),
];

pub const PYTHON: Files = &[
    (
        "api/pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    ),
    ("api/tests/test_a.py", "def test_a():\n    assert True\n"),
];

pub const NO_TESTS: Files = &[("notes.txt", "nothing to test\n")];

pub const CHECK_FILE: &str = if cfg!(windows) {
    "check.cmd"
} else {
    "check.sh"
};

/// The command that runs [`CHECK_FILE`].
pub const CHECK: &str = if cfg!(windows) {
    ".\\check.cmd"
} else {
    "sh ./check.sh"
};

/// A call that phase reads in a script and that never runs.
pub const UNUSED_CALL: &str = if cfg!(windows) {
    "if defined PHASE_TEST_NEVER phase test-changed"
} else {
    "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi"
};

/// The text of [`CHECK_FILE`]: `line`, then it passes on the marks of
/// [`Fixture::write_marks`] as `phase test-changed` would write them.
pub fn check_script(line: &str) -> String {
    if cfg!(windows) {
        format!(
            "@echo off\r\n{line}\r\nif exist .git\\marks type .git\\marks >> \"%PHASE_TEST_SELECTION_PATH%\"\r\nexit /b 0\r\n"
        )
    } else {
        format!(
            "{line}\nif [ -f .git/marks ]; then cat .git/marks >> \"$PHASE_TEST_SELECTION_PATH\"; fi\nexit 0\n"
        )
    }
}

/// A `phase.toml` with `test_cmd` and more lines.
pub fn toml(test_cmd: &str, rest: &str) -> String {
    format!("live_check_cmd = \"exit 0\"\ntest_cmd = {test_cmd:?}\n{rest}")
}

pub fn stage(name: &str, cmd: &str) -> String {
    format!("[[test_stages]]\nname = {name:?}\ncmd = {cmd:?}\n")
}

pub fn exception(stack: &str, until: &str) -> String {
    format!(
        "[[test_select.exception]]\nstack = {stack:?}\nreason = \"needs a device\"\nuntil = {until:?}\n"
    )
}

/// A todo without tasks.
pub struct NoTasks;

impl WaveVerifier for NoTasks {
    fn verify_wave(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        Ok(VerifyWaveOutcome::Off)
    }

    fn retry_given_back(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        Ok(VerifyWaveOutcome::Off)
    }
}

impl TodoInspector for NoTasks {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("no task {id}")))
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

pub struct Fixture {
    pub _tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
}

impl Fixture {
    /// A repository with `files`, the working `phase.toml` and a [`CHECK_FILE`]
    /// whose call of `phase test-changed` never runs. Nothing is accepted yet.
    pub fn new(files: &[Files], toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        new_repo(
            root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
            ],
        );
        let repo = Repo::discover(root).unwrap();
        let fx = Self {
            store: StateStore::from_repo(&repo),
            repo,
            _tmp: tmp,
        };
        for (path, text) in files.iter().copied().flatten() {
            fx.write(path, text);
        }
        fx.write(CHECK_FILE, &check_script(UNUSED_CALL));
        fx.write("phase.toml", toml);
        git(fx.repo.root(), &["add", "."]);
        git(fx.repo.root(), &["commit", "-q", "-m", "initial commit"]);
        fx
    }

    /// The same, with a started cycle in TEST.
    pub fn in_test(files: &[Files], toml: &str) -> Self {
        let fx = Self::new(files, toml);
        // Only the owner accepts a first file with a weakened rule (DEC-079).
        fx.accept(toml);
        fx.start().unwrap();
        fx.set_state(|state| state.phase = PhaseKind::Test);
        fx
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.repo.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn accept(&self, toml: &str) {
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// What the script passes on as marks: for each entry one call that found
    /// `stacks` and ran with `flag`.
    pub fn write_marks(&self, calls: &[(&[&str], &str)]) {
        let lines: Vec<String> = calls
            .iter()
            .map(|(stacks, flag)| {
                let mut found = json!({});
                for stack in *stacks {
                    found[*stack] = json!({
                        "units": 1,
                        "picked": 1,
                        "skipped": 0,
                        "picked_ids": [format!("{stack}:a")],
                    });
                }
                let mark = json!({
                    "root": root_key(self.repo.root()),
                    "all": *flag == "--all",
                    "audit": *flag == "--audit",
                    "traced": true,
                    "stacks": found,
                });
                format!("{mark}\n")
            })
            .collect();
        fs::write(self.repo.root().join(".git/marks"), lines.concat()).unwrap();
    }

    pub fn set_state(&self, mutate: impl FnOnce(&mut CycleState)) {
        self.store
            .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
                mutate(state);
                Ok(())
            })
            .unwrap();
    }

    pub fn state(&self) -> CycleState {
        self.store.read_unlocked().unwrap()
    }

    pub fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
            quiet: true,
        }
    }

    pub fn start(&self) -> Result<Report, PhaseError> {
        let args = StartArgs {
            only: Vec::new(),
            exclude: Vec::new(),
        };
        run_in(&Lifecycle::Start(&args), &self.repo, &NoTasks)
    }

    pub fn run_test(&self) -> Result<Report, PhaseError> {
        let args = RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        };
        run_with_verifier(&args, &self.ctx(), &NoTasks)
    }

    pub fn status_warnings(&self) -> Vec<String> {
        let report = status::run_in(&self.repo, &NoTasks).unwrap();
        texts(&report.data["warnings"])
    }

    /// `phase run test` gave a stamp for HEAD.
    pub fn assert_stamped(&self) {
        let state = self.state();
        let stamp = state.test_stamp.expect("a test stamp");
        assert_eq!(stamp.outcome, StampOutcome::Pass);
        assert_eq!(stamp.sha, self.repo.head_sha().unwrap());
        integrity::verify(&self.store).unwrap();
    }
}

pub fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|text| text.as_str().unwrap().to_owned())
        .collect()
}

pub fn assert_contains(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "`{part}` is missing in: {text}");
    }
}

pub fn status_report(fx: &Fixture, full: bool) -> Report {
    let args = StatusArgs {
        full,
        ..StatusArgs::default()
    };
    status::run_in_with_args(&fx.repo, &NoTasks, &args).unwrap()
}
