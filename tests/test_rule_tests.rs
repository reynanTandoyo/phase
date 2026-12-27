//! Tests of the rule that a cycle runs its tests through `phase test-changed`
//! (DEC-079): `phase start`, `phase run test`, `phase status` and the stacks
//! that `phase test-changed` leaves out.
//!
//! The projects have JS and Python test files that never run. Where a test
//! needs the marks of `phase test-changed`, `test_cmd` is a script that writes
//! them ([`Fixture::write_marks`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs, StartArgs, StatusArgs, TestChangedArgs};
use phase::cmd::lifecycle::{Lifecycle, run_in};
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::cmd::{Ctx, Report, status, test_changed};
use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::integrity;
use phase::select::Stack;
use phase::select::mark::{LastAudit, StackCounts, TestSelection, root_key};
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{
    CycleState, JournalEntry, PhaseKind, RunRecord, StampOutcome, StateStore, TestRule,
};
use phase::todo_cli::{TaskInfo, VerifyWaveOutcome};
use serde_json::{Value, json};
use tempfile::TempDir;

type Files<'a> = &'a [(&'a str, &'a str)];

const JS: Files = &[
    ("web/package.json", "{\"name\":\"demo\"}\n"),
    ("web/a.test.js", "export {};\n"),
];
const PYTHON: Files = &[
    (
        "api/pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    ),
    ("api/tests/test_a.py", "def test_a():\n    assert True\n"),
];
const NO_TESTS: Files = &[("notes.txt", "nothing to test\n")];

const CHECK_FILE: &str = if cfg!(windows) {
    "check.cmd"
} else {
    "check.sh"
};
/// The command that runs [`CHECK_FILE`].
const CHECK: &str = if cfg!(windows) {
    ".\\check.cmd"
} else {
    "sh ./check.sh"
};
/// A call that phase reads in a script and that never runs.
const UNUSED_CALL: &str = if cfg!(windows) {
    "if defined PHASE_TEST_NEVER phase test-changed"
} else {
    "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi"
};

/// The text of [`CHECK_FILE`]: `line`, then it passes on the marks of
/// [`Fixture::write_marks`] as `phase test-changed` would write them.
fn check_script(line: &str) -> String {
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
fn toml(test_cmd: &str, rest: &str) -> String {
    format!("live_check_cmd = \"exit 0\"\ntest_cmd = {test_cmd:?}\n{rest}")
}

fn stage(name: &str, cmd: &str) -> String {
    format!("[[test_stages]]\nname = {name:?}\ncmd = {cmd:?}\n")
}

fn exception(stack: &str, until: &str) -> String {
    format!(
        "[[test_select.exception]]\nstack = {stack:?}\nreason = \"needs a device\"\nuntil = {until:?}\n"
    )
}

/// A todo without tasks.
struct NoTasks;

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

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

struct Fixture {
    _tmp: TempDir,
    repo: Repo,
    store: StateStore,
}

impl Fixture {
    /// A repository with `files`, the working `phase.toml` and a [`CHECK_FILE`]
    /// whose call of `phase test-changed` never runs. Nothing is accepted yet.
    fn new(files: &[Files], toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "Test User"]);
        git(root, &["config", "user.email", "test@example.com"]);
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
    fn in_test(files: &[Files], toml: &str) -> Self {
        let fx = Self::new(files, toml);
        // Only the owner accepts a first file with a weakened rule (DEC-079).
        fx.accept(toml);
        fx.start().unwrap();
        fx.set_state(|state| state.phase = PhaseKind::Test);
        fx
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.repo.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn accept(&self, toml: &str) {
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// What the script passes on as marks: for each entry one call that found
    /// `stacks` and ran with `flag`.
    fn write_marks(&self, calls: &[(&[&str], &str)]) {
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

    fn set_state(&self, mutate: impl FnOnce(&mut CycleState)) {
        self.store
            .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
                mutate(state);
                Ok(())
            })
            .unwrap();
    }

    fn state(&self) -> CycleState {
        self.store.read_unlocked().unwrap()
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
            quiet: true,
        }
    }

    fn start(&self) -> Result<Report, PhaseError> {
        let args = StartArgs {
            only: Vec::new(),
            exclude: Vec::new(),
        };
        run_in(&Lifecycle::Start(&args), &self.repo, &NoTasks)
    }

    fn run_test(&self) -> Result<Report, PhaseError> {
        let args = RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        };
        run_with_verifier(&args, &self.ctx(), &NoTasks)
    }

    fn status_warnings(&self) -> Vec<String> {
        let report = status::run_in(&self.repo, &NoTasks).unwrap();
        texts(&report.data["warnings"])
    }

    /// `phase run test` gave a stamp for HEAD.
    fn assert_stamped(&self) {
        let state = self.state();
        let stamp = state.test_stamp.expect("a test stamp");
        assert_eq!(stamp.outcome, StampOutcome::Pass);
        assert_eq!(stamp.sha, self.repo.head_sha().unwrap());
        integrity::verify(&self.store).unwrap();
    }
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|text| text.as_str().unwrap().to_owned())
        .collect()
}

fn assert_contains(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "`{part}` is missing in: {text}");
    }
}

// ---------------------------------------------------------------- phase start

#[test]
fn start_refuses_a_whole_suite_test_cmd_and_changes_nothing() {
    let fx = Fixture::new(&[JS], &toml("npm test", ""));

    let err = fx.start().unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert_contains(
        &err.to_string(),
        &[
            "cannot start a cycle: neither test_cmd nor a test stage starts `phase test-changed`",
            "the tests of js",
            TEST_CMD_LINE,
        ],
    );
    assert_eq!(err.fixes(), [TEST_CMD_LINE]);
    assert_contains(
        err.hint().unwrap(),
        &[
            "[[test_stages]]",
            "[[test_select.exception]]",
            "phase config accept",
        ],
    );
    assert_eq!(fx.state(), CycleState::default());
    assert!(accepted::load_accepted(&fx.repo).unwrap().is_none());
}

#[test]
fn start_reads_the_script_that_test_cmd_names() {
    let fx = Fixture::new(&[JS], &toml(CHECK, ""));
    fx.write(CHECK_FILE, &check_script("npm test"));

    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &[&format!("(also read: {CHECK_FILE})")]);

    fx.write(CHECK_FILE, &check_script("phase test-changed"));
    fx.start().unwrap();
    assert_eq!(fx.state().test_rule, Some(TestRule::default()));
}

#[test]
fn start_accepts_test_changed_in_test_cmd_and_in_a_stage() {
    for (test_cmd, rest) in [
        ("phase test-changed", String::new()),
        (
            "\"C:/Program Files/phase.exe\" test-changed --no-wait",
            String::new(),
        ),
        ("npm run lint", stage("tests", "phase test-changed")),
    ] {
        let fx = Fixture::new(&[JS], &toml(test_cmd, &rest));
        fx.start().unwrap();
        let state = fx.state();
        assert_eq!(state.phase, PhaseKind::Code, "{test_cmd}");
        assert_eq!(state.test_rule, Some(TestRule::default()), "{test_cmd}");
    }
}

#[test]
fn start_refuses_a_run_of_every_test() {
    for flag in ["--all", "--audit"] {
        let whole = format!("phase test-changed {flag}");
        let in_script = format!("{CHECK_FILE} (named by test_cmd)");
        for (test_cmd, rest, place) in [
            (whole.as_str(), String::new(), "test_cmd"),
            (
                "phase test-changed",
                stage("full", &whole),
                "test stage `full`",
            ),
            (CHECK, String::new(), in_script.as_str()),
        ] {
            let fx = Fixture::new(&[JS], &toml(test_cmd, &rest));
            fx.write(CHECK_FILE, &check_script(&whole));

            let err = fx.start().unwrap_err();

            assert_eq!(err.code(), "gate_refused");
            let problem = format!("{place} starts `{whole}`, which runs every test");
            assert_contains(&err.to_string(), &[&problem, TEST_CMD_LINE]);
        }

        // Which branch of a script runs is only known after the run.
        let fx = Fixture::new(&[JS], &toml(CHECK, ""));
        fx.write(
            CHECK_FILE,
            &check_script(&format!("{UNUSED_CALL}\n{whole}")),
        );
        fx.start().unwrap();
    }
}

#[test]
fn start_names_every_stack_but_not_an_ignored_one() {
    let fx = Fixture::new(&[JS, PYTHON], &toml("npm test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of python and js"]);

    let ignore = "[test_select]\nignore = [\"web/\"]\n";
    let fx = Fixture::new(&[JS, PYTHON], &toml("npm test", ignore));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of python in a cycle"]);

    let fx = Fixture::new(&[JS], &toml("npm test", ignore));
    fx.start().unwrap();
}

#[test]
fn a_stack_whose_search_fails_counts_when_it_has_files() {
    let broken = ("Cargo.toml", "[package\n");
    let with_code: Files = &[broken, ("src/lib.rs", "pub fn a() {}\n")];
    let fx = Fixture::new(&[with_code], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(
        &err.to_string(),
        &["the tests of rust could not be searched, so its files count: "],
    );

    let fx = Fixture::new(&[&[broken]], &toml("cargo test", ""));
    fx.start().unwrap();
}

#[test]
fn a_repository_without_tests_starts_and_gets_its_stamp() {
    let fx = Fixture::in_test(&[NO_TESTS], &toml("exit 0", ""));

    let report = fx.run_test().unwrap();

    assert_eq!(report.data["warnings"], json!([]));
    fx.assert_stamped();
}

#[test]
fn start_accepts_a_rust_repo_with_only_bins_without_visible_tests() {
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let plain_bin: Files = &[("Cargo.toml", manifest), ("src/main.rs", "fn main() {}\n")];
    let fx = Fixture::new(&[plain_bin], &toml("cargo test", ""));
    fx.start().unwrap();

    // A plain example and a plain bench (test = false by default) still do not
    // make it a stack with tests.
    let with_plain_example: Files = &[
        ("Cargo.toml", manifest),
        ("src/main.rs", "fn main() {}\n"),
        ("examples/demo.rs", "fn main() {}\n"),
        ("benches/perf.rs", "#[test]\nfn b() {}\n"),
    ];
    let fx = Fixture::new(&[with_plain_example], &toml("cargo test", ""));
    fx.start().unwrap();

    // A bin with a visible test does count as a stack with tests.
    let tested_bin: Files = &[
        ("Cargo.toml", manifest),
        ("src/main.rs", "fn main() {}\n#[test]\nfn ok() {}\n"),
    ];
    let fx = Fixture::new(&[tested_bin], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);

    // An example with test = true counts as a stack with tests.
    let tested_example_manifest =
        format!("{manifest}\n[[example]]\nname = \"demo\"\ntest = true\n");
    let tested_example: Files = &[
        ("Cargo.toml", tested_example_manifest.as_str()),
        ("src/main.rs", "fn main() {}\n"),
        ("examples/demo.rs", "fn main() {}\n"),
    ];
    let fx = Fixture::new(&[tested_example], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);

    // A bench with test = true counts as a stack with tests.
    let bench_manifest = format!("{manifest}\n[[bench]]\nname = \"perf\"\ntest = true\n");
    let with_bench: Files = &[
        ("Cargo.toml", bench_manifest.as_str()),
        ("src/main.rs", "fn main() {}\n"),
        ("benches/perf.rs", "#[test]\nfn b() {}\n"),
    ];
    let fx = Fixture::new(&[with_bench], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);

    // A tested bin whose required-features are off does not count until the feature is on.
    let gated_manifest = format!(
        "{manifest}\n[features]\nx = []\n\n[[bin]]\nname = \"gated\"\npath = \"src/bin/gated.rs\"\nrequired-features = [\"x\"]\n"
    );
    let gated_bin: Files = &[
        ("Cargo.toml", gated_manifest.as_str()),
        ("src/main.rs", "fn main() {}\n"),
        ("src/bin/gated.rs", "fn main() {}\n#[test]\nfn ok() {}\n"),
    ];
    let fx = Fixture::new(&[gated_bin], &toml("cargo test", ""));
    fx.start().unwrap();

    let fx = Fixture::new(
        &[gated_bin],
        &toml(
            "cargo test",
            "[test_select]\nrust_args = [\"--features\", \"x\"]\n",
        ),
    );
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);
}

// ----------------------------------------------------------------- exceptions

#[test]
fn a_valid_exception_takes_its_stack_out_of_the_rule() {
    let fx = Fixture::new(&[JS], &toml("npm test", &exception("js", "999.0.0")));
    fx.accept(&toml("npm test", &exception("js", "999.0.0")));
    fx.start().unwrap();

    let toml = toml(CHECK, &exception("python", "9999-12-31"));
    let fx = Fixture::in_test(&[JS, PYTHON], &toml);
    let rule = TestRule {
        exceptions: vec![Stack::Python],
    };
    assert_eq!(fx.state().test_rule, Some(rule));
    fx.write_marks(&[(&["js"], "")]);
    fx.run_test().unwrap();
    fx.assert_stamped();
}

#[test]
fn an_expired_exception_of_a_stack_with_tests_stops_the_start() {
    for until in ["1.0.0", "2020-01-01"] {
        let ended = format!(
            "the [[test_select.exception]] for js has ended (until {until}, reason: needs a device)"
        );
        let expired = exception("js", until);

        // Also when the commands are right.
        let fx = Fixture::new(&[JS], &toml("phase test-changed", &expired));
        let err = fx.start().unwrap_err();
        assert_eq!(err.code(), "gate_refused");
        assert_contains(&err.to_string(), &[&ended]);
        assert_eq!(err.fixes(), ["phase config accept"]);

        let fx = Fixture::new(&[JS], &toml("npm test", &expired));
        let err = fx.start().unwrap_err();
        assert_contains(&err.to_string(), &["neither test_cmd nor", &ended]);
        assert_eq!(err.fixes(), [TEST_CMD_LINE, "phase config accept"]);

        let fx = Fixture::new(
            &[JS],
            &toml("phase test-changed", &exception("dart", until)),
        );
        fx.accept(&toml("phase test-changed", &exception("dart", until)));
        fx.start().unwrap();
    }
}

#[test]
fn an_exception_that_held_at_the_start_holds_for_the_whole_cycle() {
    let fx = Fixture::in_test(
        &[JS, PYTHON],
        &toml(CHECK, &exception("python", "9999-12-31")),
    );
    fx.write_marks(&[(&["js"], "")]);
    // The same exception after its end.
    fx.accept(&toml(CHECK, &exception("python", "2020-01-01")));

    fx.run_test().unwrap();
    fx.assert_stamped();

    fx.set_state(|state| state.test_rule = Some(TestRule::default()));
    let err = fx.run_test().unwrap_err();
    assert_contains(&err.to_string(), &["did not run for python"]);
}

#[test]
fn test_changed_leaves_out_a_stack_only_when_the_owner_accepted_it() {
    let rest = format!(
        "[test_select]\ntracer = \"off\"\n{}",
        exception("python", "9999-12-31")
    );
    let toml = toml("phase test-changed", &rest);
    let fx = Fixture::new(&[JS, PYTHON], &toml);
    let stacks = |report: &Report| -> Vec<String> {
        let selected = report.data["selected"].as_array().unwrap();
        let stacks = selected.iter().map(|unit| unit["stack"].as_str().unwrap());
        stacks.map(str::to_owned).collect()
    };
    let dry_run = TestChangedArgs {
        dry_run: true,
        ..TestChangedArgs::default()
    };

    // Anyone can write an exception into the working file.
    let report = test_changed::run(&dry_run, &fx.ctx()).unwrap();
    assert_eq!(stacks(&report), ["js", "python"]);
    assert!(report.data.get("left_out").is_none(), "{}", report.data);

    fx.accept(&toml);
    let line = "Left out by an accepted exception, the project runs these tests itself: python (until 9999-12-31: needs a device)";
    let report = test_changed::run(&dry_run, &fx.ctx()).unwrap();
    assert_eq!(stacks(&report), ["js"]);
    assert_eq!(report.data["left_out"][0]["stack"], "python");
    assert_eq!(report.human.matches(line).count(), 1, "{}", report.human);

    let explain = TestChangedArgs {
        explain: vec!["api/tests/test_a.py".to_owned()],
        ..TestChangedArgs::default()
    };
    let report = test_changed::run(&explain, &fx.ctx()).unwrap();
    assert_contains(&report.human, &[line]);
}

// ------------------------------------------------------------- phase run test

#[test]
fn a_run_without_a_mark_for_a_stack_gets_no_stamp() {
    let fx = Fixture::in_test(&[JS, PYTHON], &toml(CHECK, ""));

    // The script names `phase test-changed`, but it did not run.
    let err = fx.run_test().unwrap_err();
    assert_contains(&err.to_string(), &["did not run for python and js"]);

    fx.write_marks(&[(&["js"], "")]);
    let err = fx.run_test().unwrap_err();
    assert_eq!(err.code(), "command_failed");
    assert_contains(
        &err.to_string(),
        &[
            "the tests passed, but `phase test-changed` did not run for python (DEC-079)",
            TEST_CMD_LINE,
            "no stamp is written; TEST remains open",
        ],
    );
    assert_eq!(
        err.fixes(),
        [TEST_CMD_LINE, "phase config accept", "phase run test"]
    );
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
    let run = state.runs.test.unwrap();
    assert_eq!((run.outcome, run.exit_code), (StampOutcome::Fail, 0));
    let entry = fx.store.read_journal().unwrap().pop().unwrap();
    assert_eq!(entry.action, "run_test");
    assert_eq!(entry.details["outcome"], "fail");
    assert_contains(
        entry.details["unselected"].as_str().unwrap(),
        &["did not run for python"],
    );
    integrity::verify(&fx.store).unwrap();

    fx.write_marks(&[(&["js"], ""), (&["python"], "")]);
    let report = fx.run_test().unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    fx.assert_stamped();
}

#[test]
fn a_run_of_every_test_counts_only_beside_a_normal_one() {
    for flag in ["--all", "--audit"] {
        let fx = Fixture::in_test(&[JS, PYTHON], &toml(CHECK, ""));

        fx.write_marks(&[(&["js", "python"], flag), (&["js"], "")]);
        let err = fx.run_test().unwrap_err();
        assert_contains(
            &err.to_string(),
            &[
                "every test of python ran, because `phase test-changed` ran only with --all or --audit",
            ],
        );
        assert!(!err.to_string().contains("did not run for"), "{err}");
        let run = fx.state().runs.test.unwrap();
        let whole = run.selection.unwrap().whole;
        assert_eq!(whole, ["python".to_owned()].into(), "{flag}");
        assert!(fx.state().test_stamp.is_none());

        fx.write_marks(&[(&["js", "python"], flag), (&["js", "python"], "")]);
        fx.run_test().unwrap();
        fx.assert_stamped();
    }
}

#[test]
fn commands_changed_in_the_cycle_are_refused_before_anything_runs() {
    let fx = Fixture::in_test(&[JS], &toml(CHECK, ""));
    fx.write(CHECK_FILE, &check_script("echo ran> ran.txt"));
    let entries = fx.store.read_journal().unwrap().len();

    let err = fx.run_test().unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert_contains(
        &err.to_string(),
        &["cannot run `phase run test`: neither test_cmd nor a test stage starts"],
    );
    assert_contains(err.hint().unwrap(), &["phase.toml is frozen in a cycle"]);
    assert!(!fx.repo.root().join("ran.txt").exists());
    assert_eq!(fx.store.read_journal().unwrap().len(), entries);
}

#[test]
fn a_cycle_of_an_older_phase_keeps_its_rules_with_one_warning() {
    let fx = Fixture::new(&[JS], &toml("exit 0", ""));
    fx.accept(&toml("exit 0", ""));
    fx.set_state(|state| {
        state.phase = PhaseKind::Test;
        state.cycle_id = Some("cycle-old".to_owned());
    });

    let report = fx.run_test().unwrap();

    let warnings = texts(&report.data["warnings"]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_contains(
        &warnings[0],
        &[
            "warning: this cycle started without the rule about `phase test-changed`",
            "the next `phase start` refuses: neither test_cmd nor",
        ],
    );
    fx.assert_stamped();
    let raw = fs::read_to_string(fx.store.state_path()).unwrap();
    assert!(!raw.contains("test_rule"), "{raw}");
}

#[test]
fn enforce_false_switches_the_rule_off() {
    let off = toml("exit 0", "[test_select]\nenforce = false\n");
    let fx = Fixture::in_test(&[JS], &off);
    assert_eq!(fx.state().test_rule, None);
    let report = fx.run_test().unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    fx.assert_stamped();

    // Also when the owner accepts it in a running cycle.
    let fx = Fixture::in_test(&[JS], &toml(CHECK, ""));
    fx.run_test().unwrap_err();
    fx.accept(&off);
    fx.run_test().unwrap();
    fx.assert_stamped();
}

// --------------------------------------------------------------- phase status

#[test]
fn status_names_what_the_next_start_refuses() {
    let node = "presets = [\"node\"]\n";
    let expired = exception("js", "2020-01-01");
    // No file has a test: status does not search them.
    let warnings = |test_cmd: &str, rest: &str| {
        Fixture::new(&[NO_TESTS], &toml(test_cmd, rest)).status_warnings()
    };

    let whole = warnings("npm run check", node);
    assert_eq!(whole.len(), 1, "{whole:?}");
    assert_contains(
        &whole[0],
        &[
            "the next `phase start` refuses when it finds these tests: neither test_cmd nor",
            "the tests of js",
            TEST_CMD_LINE,
        ],
    );
    let ended = warnings("phase test-changed", &expired);
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_contains(
        &ended[0],
        &["the [[test_select.exception]] for js has ended"],
    );
    assert_eq!(
        warnings("npm run check", &format!("{node}{expired}")).len(),
        2
    );

    for (test_cmd, rest) in [
        ("npm run check", String::new()),
        ("phase test-changed", node.to_owned()),
        (CHECK, node.to_owned()),
        (
            "npm run check",
            format!("{node}{}", exception("js", "9999-12-31")),
        ),
        (
            "npm run check",
            format!("{node}[test_select]\nenforce = false\n"),
        ),
    ] {
        let none = warnings(test_cmd, &rest);
        assert!(none.is_empty(), "{test_cmd} {rest}: {none:?}");
    }
}

#[test]
fn status_judges_the_working_file_and_only_without_a_cycle() {
    let node = "presets = [\"node\"]\n";
    let fx = Fixture::new(&[JS], &toml("phase test-changed", node));
    fx.accept(&toml("npm run check", node));
    fx.set_state(|state| state.phase = PhaseKind::Done);
    assert!(fx.status_warnings().is_empty(), "the next start is allowed");

    fx.write("phase.toml", &toml("npm run check", node));
    assert_eq!(fx.status_warnings().len(), 1);

    fx.set_state(|state| {
        state.phase = PhaseKind::Code;
        state.test_rule = Some(TestRule::default());
    });
    assert!(fx.status_warnings().is_empty(), "phase run test refuses");
}

fn selection_of(
    stacks: &[(&str, usize, usize)],
    all: bool,
    audit: bool,
    whole: &[&str],
) -> TestSelection {
    let map: BTreeMap<String, StackCounts> = stacks
        .iter()
        .map(|(name, units, picked)| {
            (
                (*name).to_owned(),
                StackCounts {
                    units: *units,
                    picked: *picked,
                    skipped: units - picked,
                },
            )
        })
        .collect();
    TestSelection {
        all,
        audit,
        traced: true,
        stacks: map,
        whole: whole
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    }
}

fn run_with_selection(sha: &str, selection: Option<TestSelection>) -> RunRecord {
    RunRecord {
        sha: sha.to_owned(),
        at: "2026-12-26T10:00:00Z".to_owned(),
        duration_ms: 1_500,
        exit_code: 0,
        outcome: StampOutcome::Pass,
        steps: Vec::new(),
        selection,
    }
}

fn status_report(fx: &Fixture, full: bool) -> Report {
    let args = StatusArgs {
        full,
        ..StatusArgs::default()
    };
    status::run_in_with_args(&fx.repo, &NoTasks, &args).unwrap()
}

/// Appends `count` finished cycles to the journal starting on `start_day` of January 2026.
fn append_finished_cycles(store: &StateStore, start_day: u32, count: u32) {
    for index in 0..count {
        let day = start_day + index;
        let id = format!("c-{day:02}");
        let start = JournalEntry {
            at: format!("2026-01-{day:02}T10:00:00Z"),
            agent: "orchestrator".to_owned(),
            action: "start".to_owned(),
            details: json!({"phase": "CODE", "cycle_id": id}),
            prev_hash: None,
            state_hash: None,
            hash: None,
        };
        let end = JournalEntry {
            at: format!("2026-01-{day:02}T11:00:00Z"),
            agent: "orchestrator".to_owned(),
            action: "advance".to_owned(),
            details: json!({"from": "LIVE_TEST", "to": "DONE", "outcome": "clean"}),
            prev_hash: None,
            state_hash: None,
            hash: None,
        };
        store.append_journal(&start).unwrap();
        store.append_journal(&end).unwrap();
    }
}

#[test]
fn status_shows_picked_and_skipped_tests_in_short_and_full() {
    let fx = Fixture::in_test(&[JS], &toml("phase test-changed", ""));
    let head = fx.repo.head_sha().unwrap();

    // Before a test run: no selection line and JSON key omitted.
    let before = status_report(&fx, false);
    assert!(!before.human.contains("tests:"), "{}", before.human);
    assert!(
        before.data.get("test_selection").is_none(),
        "{}",
        before.data
    );

    // Single stack in an active cycle and in DONE (short and full).
    let single = selection_of(&[("rust", 161, 21)], false, false, &[]);
    fx.set_state(|state| {
        state
            .runs
            .record_test(run_with_selection(&head, Some(single)));
    });
    let active = status_report(&fx, false);
    assert_contains(&active.human, &["tests: 21 of 161 picked, 140 skipped"]);
    assert!(!active.human.contains("  rust:"), "{}", active.human);
    assert_eq!(active.data["test_selection"]["units"], 161);
    assert_eq!(active.data["test_selection"]["picked"], 21);
    assert_eq!(active.data["test_selection"]["skipped"], 140);
    assert_eq!(
        active.data["test_selection"]["stacks"]["rust"]["picked"],
        21
    );

    fx.set_state(|state| state.phase = PhaseKind::Done);
    for full in [false, true] {
        let report = status_report(&fx, full);
        assert_contains(&report.human, &["tests: 21 of 161 picked, 140 skipped"]);
        assert!(!report.human.contains("  rust:"), "{}", report.human);
    }

    // Multiple stacks: total line plus one line per stack in short and full.
    let multi = selection_of(&[("js", 11, 1), ("rust", 150, 20)], false, false, &[]);
    fx.set_state(|state| {
        state
            .runs
            .record_test(run_with_selection(&head, Some(multi)));
    });
    for full in [false, true] {
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "tests: 21 of 161 picked, 140 skipped",
                "  js: 1 of 11 picked, 10 skipped",
                "  rust: 20 of 150 picked, 130 skipped",
            ],
        );
        assert_eq!(report.data["test_selection"]["stacks"]["js"]["units"], 11);
        assert_eq!(
            report.data["test_selection"]["stacks"]["rust"]["units"],
            150
        );
    }

    // All-tests run is marked on the line.
    let whole = selection_of(&[("rust", 161, 161)], true, false, &["rust"]);
    fx.set_state(|state| {
        state
            .after_cycle
            .record_test(run_with_selection(&head, Some(whole)));
    });
    let plain = status_report(&fx, false);
    assert_contains(
        &plain.human,
        &["tests: 161 of 161 picked, 0 skipped (all tests)"],
    );
    assert_eq!(plain.data["test_selection"]["all"], true);

    // Mixed multi-stack run marks only the whole stack.
    let mixed = selection_of(&[("js", 11, 1), ("python", 5, 5)], true, false, &["python"]);
    fx.set_state(|state| {
        state
            .after_cycle
            .record_test(run_with_selection(&head, Some(mixed)));
    });
    let mixed_report = status_report(&fx, false);
    assert_contains(
        &mixed_report.human,
        &[
            "tests: 6 of 16 picked, 10 skipped\n",
            "  js: 1 of 11 picked, 10 skipped\n",
            "  python: 5 of 5 picked, 0 skipped (all tests)",
        ],
    );
}

#[test]
fn status_lists_open_exceptions_with_expiry_in_short_and_full() {
    let plain = Fixture::new(&[JS], &toml("phase test-changed", ""));
    let without = status_report(&plain, false);
    assert!(
        !without.human.contains("Test exceptions"),
        "{}",
        without.human
    );
    assert!(
        without.data.get("test_exceptions").is_none(),
        "{}",
        without.data
    );

    let rest = format!(
        "{}\n{}\n{}",
        exception("dart", "9999-12-31"),
        "[[test_select.exception]]\nstack = \"js\"\nreason = \"legacy runner\"\nuntil = \"1.0.0\"\n",
        "[[test_select.exception]]\nstack = \"python\"\nreason = \"old suite\"\nuntil = \"2020-01-01\"\n",
    );
    let config_text = toml("phase test-changed", &rest);
    let fx = Fixture::new(&[NO_TESTS], &config_text);
    fx.accept(&config_text);

    for (phase, full) in [
        (PhaseKind::Off, false),
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Code, false),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "Test exceptions (3):",
                "  dart: needs a device (until 9999-12-31)\n",
                "  js: legacy runner (until 1.0.0, expired)",
                "  python: old suite (until 2020-01-01, expired)",
            ],
        );
        let list = report.data["test_exceptions"].as_array().unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            json!({
                "stack": "dart",
                "reason": "needs a device",
                "until": "9999-12-31",
                "expired": false,
            })
        );
        assert_eq!(list[1]["expired"], true);
        assert_eq!(list[2]["expired"], true);
    }
}

#[test]
fn status_shows_last_audit_and_hints_after_ten_cycles_in_done_and_off() {
    let fx = Fixture::new(&[JS], &toml("phase test-changed", ""));
    fx.accept(&toml("phase test-changed", ""));
    fx.set_state(|state| state.phase = PhaseKind::Done);

    // Neither audit nor hint at 0 cycles.
    let initial = status_report(&fx, false);
    assert!(!initial.human.contains("Last audit:"), "{}", initial.human);
    assert!(!initial.human.contains("hint:"), "{}", initial.human);
    assert!(initial.data.get("last_audit").is_none(), "{}", initial.data);
    assert!(initial.data.get("audit_hint").is_none(), "{}", initial.data);

    // 9 finished cycles without an audit: still no hint.
    append_finished_cycles(&fx.store, 1, 9);
    for (phase, full) in [
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Off, false),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert!(
            report.data.get("audit_hint").is_none(),
            "9 cycles must not hint ({phase}, full={full}): {}",
            report.human
        );
        assert!(!report.human.contains("--audit"), "{}", report.human);
    }

    // 10 finished cycles without an audit: hint in DONE and OFF (short and full), none in active cycle.
    append_finished_cycles(&fx.store, 10, 1);
    for (phase, full) in [
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Off, false),
        (PhaseKind::Off, true),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "hint: 10 cycles finished without an audit; run `phase test-changed --audit` in DONE",
            ],
        );
        assert!(
            report.data["audit_hint"]
                .as_str()
                .is_some_and(|text| text.contains("phase test-changed --audit")),
            "{}",
            report.data
        );
    }
    for active in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        fx.set_state(|state| state.phase = active);
        let report = status_report(&fx, false);
        assert!(
            report.data.get("audit_hint").is_none(),
            "active cycle {active} must not hint: {}",
            report.human
        );
        assert!(!report.human.contains("--audit"), "{}", report.human);
    }

    // Record an audit after cycle 10 -> 0 cycles since, last audit shown, hint gone.
    let audit = LastAudit {
        at: "2026-01-10T12:00:00Z".to_owned(),
        commit: "1234567890abcdef".to_owned(),
        units: 161,
        missed: vec!["python:api:tests/test_b.py".to_owned()],
    };
    audit.save(fx.store.phase_dir()).unwrap();

    fx.set_state(|state| state.phase = PhaseKind::Done);
    let right_after = status_report(&fx, false);
    assert_contains(
        &right_after.human,
        &[
            "Last audit: 2026-01-10 12:00 UTC at 12345678 (161 units, 1 missed: python:api:tests/test_b.py; 0 cycles since)",
        ],
    );
    assert_eq!(right_after.data["last_audit"]["units"], 161);
    assert_eq!(right_after.data["last_audit"]["cycles_since"], 0);
    assert_eq!(
        right_after.data["last_audit"]["missed"],
        json!(["python:api:tests/test_b.py"])
    );
    assert!(right_after.data.get("audit_hint").is_none());

    // 9 cycles after the audit: Last audit shows 9 cycles since, still no hint.
    append_finished_cycles(&fx.store, 11, 9);
    let nine_after = status_report(&fx, false);
    assert_contains(&nine_after.human, &["9 cycles since"]);
    assert_eq!(nine_after.data["last_audit"]["cycles_since"], 9);
    assert!(nine_after.data.get("audit_hint").is_none());

    // 10th cycle after the audit: hint returns in DONE and OFF, stays hidden in CODE.
    append_finished_cycles(&fx.store, 20, 1);
    let clean_audit = LastAudit {
        missed: Vec::new(),
        ..audit
    };
    clean_audit.save(fx.store.phase_dir()).unwrap();

    for (phase, full) in [
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Off, false),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "Last audit: 2026-01-10 12:00 UTC at 12345678 (161 units, 0 missed; 10 cycles since)",
                "hint: 10 cycles finished since the last audit; run `phase test-changed --audit` in DONE",
            ],
        );
        assert_eq!(report.data["last_audit"]["cycles_since"], 10);
        assert!(report.data["audit_hint"].is_string());
    }

    fx.set_state(|state| state.phase = PhaseKind::Code);
    let active_after = status_report(&fx, false);
    assert_contains(&active_after.human, &["Last audit: 2026-01-10 12:00 UTC"]);
    assert!(active_after.data.get("audit_hint").is_none());
    assert!(
        !active_after.human.contains("hint:"),
        "{}",
        active_after.human
    );
}

#[test]
fn status_shows_no_audit_hint_when_project_does_not_use_selection() {
    let off_toml = toml("cargo test", "[test_select]\nenforce = false\n");
    let fx = Fixture::new(&[NO_TESTS], &off_toml);
    fx.accept(&off_toml);
    append_finished_cycles(&fx.store, 1, 12);

    for phase in [PhaseKind::Done, PhaseKind::Off] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, false);
        assert!(
            report.data.get("audit_hint").is_none(),
            "{phase}: {}",
            report.human
        );
        assert!(!report.human.contains("--audit"), "{}", report.human);
    }
}
