//! Integration tests for `phase run probe` (T-319, DEC-076, GitHub #34).

#[path = "support/probe.rs"]
mod support;

use phase::cmd::probe::{build_command, check_command};
use phase::config::{CompiledConfig, PhaseConfig};
use phase::error::{EXIT_REFUSED, EXIT_USAGE};
use phase::integrity;
use phase::state::PhaseKind;
use std::time::{Duration, Instant};
use support::*;

// ------------------------------------------------------------------ refusals

#[test]
fn cargo_test_test_cmd_build_cmd_live_check_and_unsplit_commands_are_refused() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let journal_before = env.store.read_journal().unwrap().len();

    let refused_cases: &[(&str, Vec<&str>)] = &[
        ("cargo test", vec!["cargo", "test"]),
        ("cargo test --lib", vec!["cargo", "test", "--lib"]),
        ("cargo nextest", vec!["cargo", "nextest", "run"]),
        ("wrapped cargo test", vec!["bash -c 'cargo test'"]),
        ("cmd cargo test", vec!["cmd /c \"cargo test\""]),
        ("pwsh cargo test", vec!["pwsh -Command 'cargo test'"]),
        ("test_cmd exact", vec!["my-custom-test-script", "--all"]),
        (
            "contains test_cmd",
            vec!["echo hi && my-custom-test-script --all"],
        ),
        ("build_cmd exact", vec!["cargo", "build", "--release"]),
        (
            "contains build_cmd",
            vec!["cd sub && cargo build --release"],
        ),
        ("live_check_cmd exact", vec!["my-live-check", "--smoke"]),
        ("phase test-changed", vec!["phase", "test-changed"]),
        ("todo verify", vec!["todo", "verify", "T-1"]),
        ("nested phase run", vec!["phase", "run", "build"]),
        ("unbalanced quote", vec!["echo 'unterminated"]),
        ("unbalanced paren", vec!["echo $(date"]),
        ("opaque pwsh", vec!["pwsh -EncodedCommand aGVsbG8="]),
    ];

    for (label, parts) in refused_cases {
        let command: Vec<String> = parts.iter().map(|s| (*s).to_owned()).collect();
        let err = env
            .run("should be refused", command)
            .expect_err(&format!("{label} must be refused"));
        assert_eq!(err.code(), "gate_refused", "{label}: {err}");
        assert_eq!(err.exit_code(), EXIT_REFUSED, "{label}: {err}");
    }

    assert_eq!(env.state().probes_used, 0);
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
}

#[test]
fn check_command_enforces_every_presets_test_runners() {
    let config = CompiledConfig::compile(PhaseConfig {
        presets: vec![
            "python".to_owned(),
            "rust".to_owned(),
            "flutter".to_owned(),
            "node".to_owned(),
        ],
        test_cmd: Some("custom-test-suite".to_owned()),
        build_cmd: Some("cargo build --release".to_owned()),
        live_check_cmd: "my-app --version".to_owned(),
        ..PhaseConfig::default()
    })
    .unwrap();

    for refused in [
        "pytest -q",
        "uv run pytest",
        "python -m pytest tests/",
        "python3 -m unittest discover",
        "cargo test",
        "cargo +nightly test --test foo",
        "cargo nextest run",
        "cargo t",
        "cargo --locked test",
        "tox -e py312",
        "npm t",
        "node --test",
        "phase baseline",
        "phase --dir sub run test",
        "flutter test",
        "dart test",
        "npm test",
        "npm run test",
        "npm run test:unit",
        "pnpm test",
        "yarn test",
        "bun test",
        "npx vitest run",
        "npx jest",
        "custom-test-suite --fast",
        "cargo build --release",
        "cargo build --release --bins --example probe",
        "cargo build --release --all-targets",
        "cargo build --release --example probe && cargo build --release",
        "my-app --version",
        "echo 'unclosed",
    ] {
        assert!(
            check_command(refused, &config).is_err(),
            "expected `{refused}` to be refused"
        );
    }

    for allowed in [
        "cargo build",
        "cargo build --bin bench --release",
        "cargo build --example perf --release",
        "cargo build --release --example probe",
        "cargo build --release --example=probe",
        "cargo build --release --bench speed",
        "cargo build --release --example probe && target\\release\\examples\\probe.exe",
        "cargo --locked build",
        "cargo run --example test",
        "node bench.js",
        "phase status",
        "flutter build apk --debug",
        "python -m build",
        "echo \"cargo test\"",
        "phase test-changed --dry-run",
    ] {
        assert!(
            check_command(allowed, &config).is_ok(),
            "expected `{allowed}` to be allowed"
        );
    }
}

#[test]
fn empty_reason_or_empty_command_is_invalid_args() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let err = env.run("   ", helper_cmd(&["ok"])).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert_eq!(err.code(), "invalid_args");

    let err = env.run("measure", vec!["   ".to_owned()]).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert_eq!(err.code(), "invalid_args");

    assert!(build_command(&[]).is_err());
    assert_eq!(env.state().probes_used, 0);
}

#[test]
fn command_words_are_quoted_so_that_arguments_survive_the_shell() {
    let build = |parts: &[&str]| {
        let parts: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
        build_command(&parts).unwrap()
    };
    assert_eq!(build(&["a b && c"]), "a b && c");
    assert_eq!(build(&["cargo", "build"]), "cargo build");
    #[cfg(windows)]
    {
        assert_eq!(build(&["tool", r"C:\my dir\"]), r#"tool "C:\my dir\\""#);
        assert_eq!(build(&["tool", r#"say "hi""#]), r#"tool "say \"hi\"""#);
    }
    #[cfg(not(windows))]
    assert_eq!(build(&["tool", "it's"]), r"tool 'it'\''s'");
}

// ------------------------------------------------------------------ time limit & failure

#[test]
fn probe_time_limit_stops_a_slow_command_and_records_timed_out() {
    // 0.01 minutes = 600 ms.
    let toml = format!("probe_minutes = 0.01\n{DEFAULT_TOML}");
    let env = Env::new(PhaseKind::Code, &toml);

    let started = Instant::now();
    let err = env
        .run("measure slow command", helper_cmd(&["sleep", "30000"]))
        .expect_err("slow probe must time out");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(15),
        "probe should stop at 0.01 min, took {elapsed:?}"
    );
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("timed out"), "{err}");

    let state = env.state();
    assert_eq!(state.probes_used, 1);
    assert!(state.test_stamp.is_none());
    assert!(state.runs.is_empty());
    integrity::verify(&env.store).unwrap();

    let entries = env.probe_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].details["outcome"], "timed_out");
    assert_eq!(entries[0].details["timed_out"], true);
    assert_eq!(entries[0].details["exit_code"], 124);
}

#[test]
fn failing_probe_records_fail_without_changing_phase_or_stamps() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let err = env
        .run("measure failure", helper_cmd(&["fail", "7", "bad number"]))
        .expect_err("non-zero probe should fail");
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("exit code 7"), "{err}");

    let state = env.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert_eq!(state.probes_used, 1);
    assert!(state.test_stamp.is_none());
    assert!(state.runs.is_empty());
    integrity::verify(&env.store).unwrap();

    let entry = env.probe_entries().pop().unwrap();
    assert_eq!(entry.details["outcome"], "fail");
    assert_eq!(entry.details["exit_code"], 7);
    assert!(
        entry.details["output_tail"]
            .as_str()
            .unwrap_or_default()
            .contains("bad number")
    );
}
