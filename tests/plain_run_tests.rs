//! Tests of `phase run test|build|live-check` with no cycle running: a plain
//! run in DONE or OFF (GitHub #40).

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs, StartArgs};
use phase::cmd::lifecycle::{Lifecycle, run_in};
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::cmd::{Ctx, Report};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::integrity;
use phase::select::mark::root_key;
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{
    CycleOutcome, CycleState, JournalEntry, PhaseKind, RunRecord, Stamp, StampOutcome, StateStore,
};
use phase::steps::{StepResult, StepStatus};
use phase::todo_cli::{PendingCheck, TaskInfo, VerifyWaveOutcome};
use serde_json::{Value, json};
use tempfile::TempDir;

const TEST: RunTarget = RunTarget::Test(RunTestArgs {
    alone: false,
    all: false,
});
const TEST_ALL: RunTarget = RunTarget::Test(RunTestArgs {
    alone: false,
    all: true,
});
const TEST_ALL_ALONE: RunTarget = RunTarget::Test(RunTestArgs {
    alone: true,
    all: true,
});
const TARGETS: [(RunTarget, &str); 3] = [
    (TEST, "test"),
    (RunTarget::Build, "build"),
    (RunTarget::LiveCheck, "live-check"),
];

/// A todo without tasks. Its task checks must never run in a plain run.
struct NoChecks;

impl WaveVerifier for NoChecks {
    fn verify_wave(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        panic!("a plain run must not run the task checks");
    }

    fn retry_given_back(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        panic!("a plain run must not retry task checks");
    }

    fn pending_checks(&self) -> Result<Vec<PendingCheck>, PhaseError> {
        panic!("a plain run must not read the task checks");
    }
}

impl TodoInspector for NoChecks {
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

struct Env {
    _tmp: TempDir,
    repo: Repo,
    store: StateStore,
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A `phase.toml` in which every target runs `cmd`.
fn config(cmd: &str) -> String {
    format!("test_cmd = {cmd:?}\nbuild_cmd = {cmd:?}\nlive_check_cmd = {cmd:?}\n")
}

impl Env {
    /// A finished cycle in `phase` whose live check had failed, with `toml` as
    /// both the working and the accepted configuration.
    fn new(phase: PhaseKind, toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "Test User"]);
        git(root, &["config", "user.email", "test@example.com"]);
        fs::write(root.join("phase.toml"), toml).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "initial commit"]);
        let repo = Repo::discover(root).unwrap();
        accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
        let store = StateStore::from_repo(&repo);
        let env = Self {
            _tmp: tmp,
            repo,
            store,
        };
        let sha = env.head();
        let stamp = |outcome| Stamp {
            sha: "a".repeat(40),
            at: "2026-12-26T08:00:00Z".to_owned(),
            command: "old".to_owned(),
            exit_code: 0,
            outcome,
        };
        env.set_state(|state| {
            state.phase = phase;
            state.cycle_id = Some("cycle-1".to_owned());
            state.start_sha = Some(sha.clone());
            state.open_at_start = vec!["T-001".to_owned()];
            state.test_stamp = Some(stamp(StampOutcome::Pass));
            state.live_stamp = Some(stamp(StampOutcome::Fail));
            state.runs.record_test(RunRecord {
                sha,
                at: "2026-12-26T08:00:00Z".to_owned(),
                duration_ms: 10,
                exit_code: 0,
                outcome: StampOutcome::Pass,
                steps: Vec::new(),
                selection: None,
            });
            state.outcome = Some(CycleOutcome::BugsFiled);
        });
        env
    }

    fn head(&self) -> String {
        self.repo.head_sha().unwrap()
    }

    fn set_state(&self, mutate: impl FnOnce(&mut CycleState)) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                mutate(state);
                Ok(())
            })
            .unwrap();
    }

    fn state(&self) -> CycleState {
        self.store.read_unlocked().unwrap()
    }

    fn run(&self, target: RunTarget) -> Result<Report, PhaseError> {
        let ctx = Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
            quiet: true,
        };
        let args = RunArgs {
            target,
            no_wait: false,
        };
        run_with_verifier(&args, &ctx, &NoChecks)
    }

    fn last_entry(&self) -> JournalEntry {
        self.store.read_journal().unwrap().pop().unwrap()
    }

    /// The last run of the target `name` in `after_cycle`.
    fn after(&self, name: &str) -> Option<RunRecord> {
        let after = self.state().after_cycle;
        match name {
            "test" => after.test,
            "build" => after.build,
            _ => after.live_check,
        }
    }

    /// Everything but `after_cycle` is as in `before`, and the chain is intact.
    fn assert_only_after_cycle_changed(&self, before: &CycleState) {
        let now = self.state();
        let expected = CycleState {
            after_cycle: now.after_cycle.clone(),
            journal_head: now.journal_head.clone(),
            ..before.clone()
        };
        assert_eq!(now, expected);
        integrity::verify(&self.store).unwrap();
    }
}

#[test]
fn every_target_runs_in_done_and_off_and_changes_only_after_cycle() {
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config("exit 0"));
        let before = env.state();
        for (target, name) in TARGETS {
            let report = env.run(target).unwrap();
            assert_eq!(report.command, format!("run {name}"));
            assert_eq!(report.data["outcome"], "pass");
            assert_eq!(report.data["warnings"], json!([]));
            assert!(report.data.get("stamp").is_none(), "{}", report.data);
            assert!(report.human.contains("no stamp"), "{}", report.human);

            let record = env.after(name).unwrap();
            assert_eq!(record.sha, env.head());
            assert_eq!(record.outcome, StampOutcome::Pass);

            let entry = env.last_entry();
            assert_eq!(entry.action, "plain_run");
            assert_eq!(entry.details["target"], name);
            assert_eq!(entry.details["sha"], env.head());
            assert_eq!(entry.details["outcome"], "pass");
            assert!(entry.details["duration_ms"].is_u64());
            assert!(entry.details["waited_ms"].is_u64());
            assert_eq!(entry.details["shared_with"], json!([]));
        }
        env.assert_only_after_cycle_changed(&before);
    }
}

#[test]
fn a_failed_plain_run_exits_1_keeps_its_output_and_changes_no_phase() {
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config("echo broken part&& exit 3"));
        let before = env.state();
        for (target, name) in TARGETS {
            let err = env.run(target).unwrap_err();
            assert_eq!(err.exit_code(), EXIT_REFUSED);
            assert_eq!(err.code(), "command_failed");
            assert!(err.to_string().contains("exit code 3"), "{err}");

            let record = env.after(name).unwrap();
            assert_eq!(record.exit_code, 3);
            assert_eq!(record.outcome, StampOutcome::Fail);
            let entry = env.last_entry();
            assert_eq!(entry.action, "plain_run");
            assert_eq!(entry.details["outcome"], "fail");
            let tail = entry.details["output_tail"].as_str().unwrap();
            assert!(tail.contains("broken part"), "{tail}");
        }
        env.assert_only_after_cycle_changed(&before);
    }
}

#[test]
fn a_plain_test_runs_the_stages_first_and_stops_at_a_failing_one() {
    let toml = |stage: &str| {
        format!(
            "{}[[test_stages]]\nname = \"quick\"\ncmd = {stage:?}\n",
            config("echo x> ran.txt")
        )
    };
    let env = Env::new(PhaseKind::Done, &toml("exit 4"));
    let err = env.run(TEST).unwrap_err();
    assert!(err.to_string().contains("test stage `quick`"), "{err}");
    assert!(!env.repo.root().join("ran.txt").exists());
    assert_eq!(env.last_entry().details["failed_stage"], "quick");
    assert_eq!(env.after("test").unwrap().exit_code, 4);

    let env = Env::new(PhaseKind::Done, &toml("echo PHASE-STEP lint ok 1.5"));
    let report = env.run(TEST).unwrap();
    assert!(env.repo.root().join("ran.txt").exists());
    assert_eq!(report.data["stages"][0]["passed"], true);
    assert_eq!(report.data["changed_by_command"], json!(["ran.txt"]));
    assert_eq!(env.after("test").unwrap().steps[0].name, "lint");
}

#[cfg(windows)]
#[test]
fn a_plain_test_gets_the_variables_of_a_normal_run() {
    let cmd = "echo [%PHASE_RERUN_STEPS%] [%PHASE_CHANGED_SINCE%] [%PHASE_CHANGED_FILES%]> vars.txt& type \"%PHASE_TASK_CHECKS_PATH%\"> checks.txt";
    let env = Env::new(PhaseKind::Done, &config(cmd));
    let start = env.head();
    fs::write(env.repo.root().join("fix.txt"), "fix").unwrap();
    git(env.repo.root(), &["add", "fix.txt"]);
    git(env.repo.root(), &["commit", "-q", "-m", "small fix"]);

    // Without a plain run before it, the last test of the cycle counts.
    env.run(TEST).unwrap();
    let read = |name: &str| fs::read_to_string(env.repo.root().join(name)).unwrap();
    // cmd prints the name of a variable that is set to an empty value.
    assert_eq!(
        read("vars.txt").trim(),
        format!("[%PHASE_RERUN_STEPS%] [{start}] [fix.txt]")
    );
    assert_eq!(read("checks.txt"), "");

    // Afterwards the last plain run counts.
    let head = env.head();
    env.set_state(|state| {
        let last = state.after_cycle.test.as_mut().unwrap();
        last.steps = vec![StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Failed,
            seconds: 1.0,
        }];
    });
    env.run(TEST).unwrap();
    let vars = read("vars.txt");
    assert!(vars.starts_with(&format!("[unit] [{head}] [")), "{vars}");
}

#[test]
fn a_changed_phase_toml_warns_and_the_accepted_commands_run() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    let working = env.repo.root().join("phase.toml");
    for text in [config("exit 9"), "not toml".to_owned()] {
        fs::write(&working, text).unwrap();
        let report = env.run(RunTarget::Build).unwrap();
        assert_eq!(report.data["command"], "exit 0");
        let warnings: &Value = &report.data["warnings"];
        let warning = warnings[0].as_str().unwrap();
        assert!(warning.contains("phase start"), "{warning}");
    }
}

#[test]
fn a_plain_run_without_an_accepted_config_is_refused() {
    let env = Env::new(PhaseKind::Off, &config("exit 0"));
    fs::remove_file(accepted::accepted_path(&env.repo)).unwrap();
    for (target, _) in TARGETS {
        let err = env.run(target).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(err.fixes().iter().any(|fix| fix == "phase start"));
    }
    assert!(env.state().after_cycle.is_empty());
}

#[test]
fn an_unknown_live_check_program_records_nothing() {
    let env = Env::new(PhaseKind::Done, &config("no-such-program-t314"));
    let entries = env.store.read_journal().unwrap().len();
    let err = env.run(RunTarget::LiveCheck).unwrap_err();
    assert_eq!(err.code(), "config_error");
    assert_eq!(env.store.read_journal().unwrap().len(), entries);
    assert!(env.state().after_cycle.is_empty());
}

#[test]
fn the_phases_of_a_cycle_still_refuse_the_wrong_target() {
    let env = Env::new(PhaseKind::Code, &config("exit 0"));
    for (target, _) in TARGETS {
        let err = env.run(target).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(err.to_string().contains("in phase CODE"), "{err}");
    }
    assert!(env.state().after_cycle.is_empty());
}

#[test]
fn phase_start_clears_the_plain_runs() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    for (target, _) in TARGETS {
        env.run(target).unwrap();
    }
    assert!(!env.state().after_cycle.is_empty());

    let args = StartArgs {
        only: Vec::new(),
        exclude: Vec::new(),
    };
    run_in(&Lifecycle::Start(&args), &env.repo, &NoChecks).unwrap();
    let state = env.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.after_cycle.is_empty());
    let raw = fs::read_to_string(env.store.state_path()).unwrap();
    assert!(!raw.contains("after_cycle"), "{raw}");
    integrity::verify(&env.store).unwrap();
}

#[test]
fn status_names_the_runs_since_the_cycle_and_marks_changed_files_stale() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    for (target, _) in TARGETS {
        env.run(target).unwrap();
    }
    let short = env.head()[..7].to_owned();
    let line = format!("Since the cycle: test pass, build pass, live-check pass at {short}.");

    let report = phase::cmd::status::run_in(&env.repo, &NoChecks).unwrap();
    assert!(report.human.contains(&line), "{}", report.human);
    assert_eq!(report.data["after_cycle"]["build"]["fresh"], true);

    fs::write(env.repo.root().join("fix.txt"), "changed").unwrap();
    let report = phase::cmd::status::run_in(&env.repo, &NoChecks).unwrap();
    assert!(
        report.human.contains("test pass (stale)"),
        "{}",
        report.human
    );
    assert_eq!(report.data["after_cycle"]["test"]["fresh"], false);
}

#[test]
fn phase_start_names_a_passed_plain_test_run_and_gives_no_stamp() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    env.run(TEST).unwrap();
    let head = env.head();

    let args = StartArgs {
        only: Vec::new(),
        exclude: Vec::new(),
    };
    let report = run_in(&Lifecycle::Start(&args), &env.repo, &NoChecks).unwrap();
    assert_eq!(report.data["plain_test"]["sha"], head.as_str());
    assert!(
        report.human.contains("a plain test run passed"),
        "{}",
        report.human
    );
    assert!(env.state().test_stamp.is_none());
}

#[test]
fn a_plain_test_records_what_test_changed_picked() {
    let cmd = if cfg!(windows) {
        "type .git\\marks >> \"%PHASE_TEST_SELECTION_PATH%\""
    } else {
        "cat .git/marks >> \"$PHASE_TEST_SELECTION_PATH\""
    };
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config(cmd));
        let mark = json!({
            "root": root_key(env.repo.root()),
            "all": true,
            "audit": false,
            "traced": false,
            "stacks": { "rust": { "units": 2, "picked": 2, "skipped": 0, "picked_ids": ["a", "b"] } },
        });
        fs::write(env.repo.root().join(".git/marks"), format!("{mark}\n")).unwrap();

        let report = env.run(TEST).unwrap();

        let expected = json!({
            "all": true,
            "audit": false,
            "traced": false,
            "stacks": { "rust": { "units": 2, "picked": 2, "skipped": 0 } },
            "whole": ["rust"],
        });
        assert_eq!(report.data["selection"], expected);
        assert_eq!(env.last_entry().details["selection"], expected);
        assert_eq!(json!(env.after("test").unwrap().selection), expected);
        assert!(
            report.human.contains("tests: 2 of 2 picked, 0 skipped"),
            "{}",
            report.human
        );
        integrity::verify(&env.store).unwrap();
    }
}

/// Adds a JS project with one test file.
fn add_js_test(env: &Env) {
    let root = env.repo.root();
    fs::write(root.join("package.json"), "{\"name\":\"demo\"}\n").unwrap();
    fs::write(root.join("a.test.js"), "export {};\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "a test"]);
}

#[test]
fn a_plain_test_run_that_a_cycle_would_refuse_passes_with_a_warning() {
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config("exit 0"));
        add_js_test(&env);

        let report = env.run(TEST).unwrap();

        assert_eq!(report.data["outcome"], "pass");
        let warnings = report.data["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{}", report.data);
        let warning = warnings[0].as_str().unwrap();
        assert!(
            warning.starts_with(
                "warning: neither test_cmd nor a test stage starts `phase test-changed`"
            ),
            "{warning}"
        );
        assert!(
            warning.contains("the tests of js") && warning.contains(TEST_CMD_LINE),
            "{warning}"
        );
        assert!(report.human.contains(warning), "{}", report.human);
        assert_eq!(env.after("test").unwrap().outcome, StampOutcome::Pass);

        // A build is no test run.
        let build = env.run(RunTarget::Build).unwrap();
        assert_eq!(build.data["warnings"], json!([]));
    }
}

#[test]
fn a_plain_test_run_has_no_warning_with_enforce_false() {
    let toml = format!("{}[test_select]\nenforce = false\n", config("exit 0"));
    let env = Env::new(PhaseKind::Done, &toml);
    add_js_test(&env);

    let report = env.run(TEST).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn a_plain_test_all_run_sets_env_records_all_and_allows_alone() {
    let cmd = if cfg!(windows) {
        "echo [%PHASE_TEST_ALL%]> all.txt"
    } else {
        "printf '[%s]\n' \"$PHASE_TEST_ALL\" > all.txt"
    };
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config(cmd));

        let report = env.run(TEST_ALL_ALONE).unwrap();

        assert_eq!(report.data["outcome"], "pass");
        assert_eq!(report.data["all"], true);
        assert!(
            report.human.contains("All tests ran (--all)."),
            "{}",
            report.human
        );
        let entry = env.last_entry();
        assert_eq!(entry.action, "plain_run");
        assert_eq!(entry.details["all"], true);
        let captured = fs::read_to_string(env.repo.root().join("all.txt")).unwrap();
        assert_eq!(captured.trim(), "[1]");
        integrity::verify(&env.store).unwrap();

        // A normal run without `--all` leaves PHASE_TEST_ALL unset and omits `all`.
        let normal = env.run(TEST).unwrap();
        assert!(normal.data.get("all").is_none(), "{}", normal.data);
        assert!(env.last_entry().details.get("all").is_none());
        let captured = fs::read_to_string(env.repo.root().join("all.txt")).unwrap();
        let expected_unset = if cfg!(windows) {
            "[%PHASE_TEST_ALL%]"
        } else {
            "[]"
        };
        assert_eq!(captured.trim(), expected_unset);
    }
}

#[test]
fn a_plain_test_all_run_exempts_whole_selection_warning_and_marks_report() {
    let script = if cfg!(windows) {
        "check.cmd"
    } else {
        "check.sh"
    };
    let script_text = if cfg!(windows) {
        "@echo off\r\nif defined PHASE_TEST_NEVER phase test-changed\r\ntype .git\\marks >> \"%PHASE_TEST_SELECTION_PATH%\"\r\nexit /b 0\r\n"
    } else {
        "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi\ncat .git/marks >> \"$PHASE_TEST_SELECTION_PATH\"\nexit 0\n"
    };
    let cmd = if cfg!(windows) {
        ".\\check.cmd"
    } else {
        "sh ./check.sh"
    };
    let env = Env::new(PhaseKind::Done, &config(cmd));
    add_js_test(&env);
    fs::write(env.repo.root().join(script), script_text).unwrap();
    git(env.repo.root(), &["add", script]);
    git(env.repo.root(), &["commit", "-q", "-m", "check script"]);

    let mark = json!({
        "root": root_key(env.repo.root()),
        "all": true,
        "audit": false,
        "traced": true,
        "stacks": { "js": { "units": 3, "picked": 3, "skipped": 0, "picked_ids": ["j1", "j2", "j3"] } },
    });
    fs::write(env.repo.root().join(".git/marks"), format!("{mark}\n")).unwrap();

    // With `--all`, running every test is requested, so there is no warning.
    let report = env.run(TEST_ALL).unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    assert_eq!(report.data["all"], true);
    assert_eq!(report.data["selection"]["all"], true);
    assert!(
        report
            .human
            .contains("tests: 3 of 3 picked, 0 skipped (all tests)"),
        "{}",
        report.human
    );
    let entry = env.last_entry();
    assert_eq!(entry.details["all"], true);
    assert_eq!(entry.details["selection"]["all"], true);

    // Without `--all`, a script that ran `--all` still warns in DONE.
    let normal = env.run(TEST).unwrap();
    let warnings = normal.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", normal.data);
    assert!(
        warnings[0]
            .as_str()
            .unwrap()
            .contains("ran only with --all or --audit"),
        "{:?}",
        warnings
    );

    // A failing `--all` plain run still records `all: true` in the journal.
    let failing = Env::new(PhaseKind::Done, &config("exit 2"));
    failing.run(TEST_ALL).unwrap_err();
    assert_eq!(failing.last_entry().details["all"], true);
}
