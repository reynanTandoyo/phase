#[path = "support/config.rs"]
mod support;

use phase::config::{
    DEFAULT_PYTHON_RUNNER, PhaseConfig, TestSelectConfig, TracerMode, UV_LOCK_FILE_NAME,
    UV_PYTHON_RUNNER, default_test_jobs, is_shared_file,
};
use phase::select::Stack;
use std::fs;
use support::*;

/// One `[[test_select.exception]]` table with the values as TOML text.
fn exception(stack: &str, reason: &str, until: &str) -> String {
    format!("[[test_select.exception]]\nstack = {stack}\nreason = {reason}\nuntil = {until}\n")
}

// --------------------------------------------------------------- test_select

#[test]
fn test_select_defaults_when_the_table_is_missing() {
    let config = ok(MINIMAL);
    assert_eq!(config.raw.test_select, TestSelectConfig::default());
    assert_eq!(
        PhaseConfig::default().test_select,
        TestSelectConfig::default()
    );
    assert!(config.test_select_enforced());
    assert!(config.raw.test_select.exception.is_empty());
    assert!(config.test_select_ignore().is_empty());
    assert!(config.test_select_global().is_empty());
    assert_eq!(config.js_runner(), None);
    assert!(!config.dart_integration_tests());
    assert!(config.dart_batch());
    assert!(config.vitest_batch());
    assert!(config.python_roots().is_empty());
    assert!(config.test_select_separate().is_empty());
    let expected_jobs = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    assert_eq!(default_test_jobs(), expected_jobs);
    assert_eq!(config.tracer_mode(), TracerMode::Auto);
    assert_eq!(config.test_jobs(), expected_jobs);
    assert_eq!(config.raw.test_select.tracer, TracerMode::Auto);
    assert_eq!(config.raw.test_select.jobs, expected_jobs);
}

#[test]
fn test_select_enforce_and_exceptions_are_read() {
    let config = ok(&format!("{MINIMAL}[test_select]\nenforce = false\n"));
    assert!(!config.test_select_enforced());

    let text = format!(
        "{MINIMAL}{}{}{}{}",
        exception("\"rust\"", "\"a\"", "\"1.9.0\""),
        exception("\"python\"", "\"b\"", "\"2027-01-31\""),
        exception("\"js\"", "\"c\"", "\"2.0.10\""),
        exception("\"dart\"", "\"d\"", "\"2028-02-29\""),
    );
    let config = ok(&text);
    assert!(config.test_select_enforced());
    for (stack, reason, until) in [
        (Stack::Rust, "a", "1.9.0"),
        (Stack::Python, "b", "2027-01-31"),
        (Stack::Js, "c", "2.0.10"),
        (Stack::Dart, "d", "2028-02-29"),
    ] {
        let found = config.test_select_exception(stack).expect("exception");
        assert_eq!(found.reason, reason);
        assert_eq!(found.until.to_string(), until);
    }
    assert!(ok(MINIMAL).test_select_exception(Stack::Rust).is_none());

    let written = serde_json::to_string(&config.raw).expect("serialize");
    let read: PhaseConfig = serde_json::from_str(&written).expect("read back");
    assert_eq!(read, config.raw);
}

#[test]
fn test_select_exception_needs_all_three_valid_keys() {
    for missing in ["stack", "reason", "until"] {
        let table: String = exception("\"rust\"", "\"why\"", "\"1.9.0\"")
            .lines()
            .filter(|line| !line.starts_with(missing))
            .map(|line| format!("{line}\n"))
            .collect();
        let message = failure(&format!("{MINIMAL}{table}"));
        assert!(message.contains(missing), "{missing}: {message}");
    }

    let message = failure(&format!(
        "{MINIMAL}{}",
        exception("\"go\"", "\"why\"", "\"1.9.0\"")
    ));
    assert!(message.contains("go"), "{message}");

    let message = failure(&format!(
        "{MINIMAL}{}",
        exception("\"rust\"", "\"  \"", "\"1.9.0\"")
    ));
    assert!(message.contains("empty reason"), "{message}");
    assert!(message.contains("line 2"), "{message}");

    for until in [
        "",
        "soon",
        "1.9",
        "1.9.0.1",
        "v1.9.0",
        "1.9.0-dev",
        "1..0",
        "+1.9.0",
        "2027-13-01",
        "2027-02-29",
        "27-01-31",
        "2027-1-31",
        "2027-001-1",
        "2027/01/31",
    ] {
        let message = failure(&format!(
            "{MINIMAL}{}",
            exception("\"rust\"", "\"why\"", &format!("\"{until}\""))
        ));
        assert!(
            message.contains("must be a phase version"),
            "{until}: {message}"
        );
    }
}

#[test]
fn test_select_refuses_a_second_exception_for_one_stack() {
    let message = failure(&format!(
        "{MINIMAL}{}{}",
        exception("\"js\"", "\"one\"", "\"1.9.0\""),
        exception("\"js\"", "\"two\"", "\"2027-01-31\""),
    ));
    assert!(message.contains("`js` is set more than once"), "{message}");
    assert!(message.contains("line 6"), "{message}");
}

#[test]
fn test_select_exception_expires_from_its_version_or_day_on() {
    let day = |text: &str| text.parse::<chrono::NaiveDate>().expect("date");
    let config = ok(&format!(
        "{MINIMAL}{}{}",
        exception("\"rust\"", "\"a\"", "\"1.10.0\""),
        exception("\"js\"", "\"b\"", "\"2027-01-31\""),
    ));

    let by_version = config.test_select_exception(Stack::Rust).expect("rust");
    for (version, expired) in [
        ("1.9.0", false),
        ("1.9.99", false),
        ("1.10.0-dev", true),
        ("1.10.0", true),
        ("1.10.1", true),
        ("2.0.0", true),
        ("unknown", true),
    ] {
        let found = by_version.is_expired(version, day("2099-01-01"));
        assert_eq!(found, expired, "{version}");
    }

    let by_date = config.test_select_exception(Stack::Js).expect("js");
    for (today, expired) in [
        ("2026-12-31", false),
        ("2027-01-30", false),
        ("2027-01-31", true),
        ("2027-02-01", true),
    ] {
        assert_eq!(by_date.is_expired("99.0.0", day(today)), expired, "{today}");
    }
}

#[test]
fn test_select_tracer_and_jobs_are_read() {
    let config = ok(&format!(
        "{MINIMAL}[test_select]\ntracer = \"off\"\njobs = 4\n"
    ));
    assert_eq!(config.tracer_mode(), TracerMode::Off);
    assert_eq!(config.test_jobs(), 4);

    let serial = ok(&format!("{MINIMAL}[test_select]\njobs = 1\n"));
    assert_eq!(serial.test_jobs(), 1);

    let config = ok(&format!("{MINIMAL}[test_select]\ntracer = \"auto\"\n"));
    assert_eq!(config.tracer_mode(), TracerMode::Auto);
    assert_eq!(config.test_jobs(), default_test_jobs());
}

#[test]
fn test_select_tracer_rejects_an_unknown_mode() {
    for value in ["\"on\"", "\"Auto\"", "true", "1"] {
        let message = failure(&format!("{MINIMAL}[test_select]\ntracer = {value}\n"));
        assert!(message.contains("tracer"), "{value}: {message}");
    }
}

#[test]
fn test_select_jobs_must_be_at_least_one() {
    let message = failure(&format!("{MINIMAL}[test_select]\njobs = 0\n"));
    assert!(message.contains("test_select.jobs"), "{message}");
    assert!(message.contains("at least 1"), "{message}");
    let line = format!("{MINIMAL}[test_select]\n").lines().count() + 1;
    assert!(message.contains(&format!("line {line}")), "{message}");

    for value in ["-1", "\"2\"", "1.5"] {
        let message = failure(&format!("{MINIMAL}[test_select]\njobs = {value}\n"));
        assert!(message.contains("jobs"), "{value}: {message}");
    }
}

#[test]
fn test_select_table_is_read_field_by_field() {
    let text = format!(
        "{MINIMAL}[test_select]\n\
         ignore = [\"docs/**\", \"*.md\"]\n\
         global = [\"Cargo.lock\"]\n\
         python_runner = \"pytest -q\"\n\
         js_runner = \"npm test --\"\n\
         dart_integration_tests = true\n\
         dart_batch = false\n\
         vitest_batch = true\n\
         python_roots = [\"backend/src\"]\n\
         separate = [\"mobile/\", \"native/ffi\"]\n"
    );
    let config = ok(&text);
    let select = &config.raw.test_select;
    assert_eq!(select.ignore, strings(&["docs/**", "*.md"]));
    assert_eq!(select.global, strings(&["Cargo.lock"]));
    assert_eq!(select.python_runner.as_deref(), Some("pytest -q"));
    assert_eq!(select.js_runner.as_deref(), Some("npm test --"));
    assert!(select.dart_integration_tests);
    assert_eq!(select.python_roots, strings(&["backend/src"]));
    assert_eq!(select.separate, strings(&["mobile/", "native/ffi"]));

    assert_eq!(config.test_select_ignore(), strings(&["docs/**", "*.md"]));
    assert_eq!(config.test_select_global(), strings(&["Cargo.lock"]));
    assert_eq!(config.js_runner(), Some("npm test --"));
    assert!(config.dart_integration_tests());
    assert!(!config.dart_batch());
    assert!(config.vitest_batch());
    assert_eq!(config.python_roots(), strings(&["backend/src"]));
    assert_eq!(
        config.test_select_separate(),
        strings(&["mobile/", "native/ffi"])
    );
}

#[test]
fn vitest_batch_is_off_with_js_runner_unless_set() {
    let read = |keys: &str| ok(&format!("{MINIMAL}[test_select]\n{keys}")).vitest_batch();
    assert!(read(""));
    assert!(!read("vitest_batch = false\n"));
    assert!(!read("js_runner = \"npm test\"\n"));
    assert!(read("js_runner = \"npm test\"\nvitest_batch = true\n"));
    assert!(!read("js_runner = \"npm test\"\nvitest_batch = false\n"));
    // A blank js_runner counts as not set.
    assert!(read("js_runner = \"  \"\n"));
}

#[test]
fn test_select_shared_files_defaults_to_empty_and_is_read() {
    assert!(ok(MINIMAL).test_select_shared_files().is_empty());
    let config = ok(&format!(
        "{MINIMAL}[test_select]\nshared_files = [\"debug.log\", \"%TEMP%/x/**\"]\n"
    ));
    assert_eq!(
        config.test_select_shared_files(),
        strings(&["debug.log", "%TEMP%/x/**"])
    );
}

#[test]
fn shared_files_patterns_match_repository_and_absolute_paths() {
    let relative = strings(&["debug.log", "out/*.bin"]);
    assert!(is_shared_file("a/debug.log", &relative));
    assert!(is_shared_file("out\\x.bin", &relative));
    assert!(!is_shared_file("a/out/x.bin", &relative));
    assert!(!is_shared_file("C:/a/debug.log", &relative));

    let drive = strings(&["C:\\ProgramData\\Vendor\\**"]);
    assert!(is_shared_file("c:/programdata/VENDOR/Drs/a.bin", &drive));
    assert!(!is_shared_file("D:/ProgramData/Vendor/a.bin", &drive));
    assert!(!is_shared_file("ProgramData/Vendor/a.bin", &drive));

    // Cargo sets CARGO_MANIFEST_DIR for the test process.
    let variable = strings(&["%CARGO_MANIFEST_DIR%/logs/*"]);
    let inside = format!("{}/LOGS/a.log", env!("CARGO_MANIFEST_DIR"));
    assert!(is_shared_file(&inside, &variable));
    let unset = strings(&["%PHASE_NO_SUCH_VARIABLE%/logs/*"]);
    assert!(!is_shared_file(&inside, &unset));
}

#[test]
fn python_runner_defaults_to_uv_only_when_the_project_has_a_uv_lock() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let config = ok(MINIMAL);
    assert_eq!(config.python_runner_in(dir.path()), DEFAULT_PYTHON_RUNNER);
    assert_eq!(DEFAULT_PYTHON_RUNNER, "python -m pytest");

    fs::write(dir.path().join(UV_LOCK_FILE_NAME), "").expect("write uv.lock");
    assert_eq!(config.python_runner_in(dir.path()), UV_PYTHON_RUNNER);
    assert_eq!(UV_PYTHON_RUNNER, "uv run pytest");
}

#[test]
fn configured_runners_win_over_the_defaults_and_are_trimmed() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    fs::write(dir.path().join(UV_LOCK_FILE_NAME), "").expect("write uv.lock");
    let config = ok(&format!(
        "{MINIMAL}[test_select]\npython_runner = \"  pytest -q  \"\njs_runner = \" npm test \"\n"
    ));
    assert_eq!(config.python_runner_in(dir.path()), "pytest -q");
    assert_eq!(config.js_runner(), Some("npm test"));
}

#[test]
fn test_select_rejects_an_empty_entry_with_its_line() {
    for (key, value) in [
        ("ignore", "[\"docs/\", \" \"]"),
        ("shared_files", "[\"debug.log\", \" \"]"),
        ("global", "[\"\"]"),
        ("python_roots", "[\" \"]"),
        ("separate", "[\"mobile/\", \"\"]"),
    ] {
        let message = failure(&format!("{MINIMAL}[test_select]\n{key} = {value}\n"));
        assert!(message.contains(&format!("test_select.{key}")), "{message}");
        assert!(message.contains("line 3"), "{message}");
    }
}

#[test]
fn test_select_separate_rejects_absolute_and_root_entries_with_the_line() {
    for value in [
        r#""/mobile/""#,
        r#""\\mobile""#,
        r#""C:/work/mobile""#,
        r#"".""#,
        r#""./""#,
    ] {
        let message = failure(&format!("{MINIMAL}[test_select]\nseparate = [{value}]\n"));
        assert!(
            message.contains("test_select.separate entry"),
            "{value}: {message}"
        );
        assert!(message.contains("line 3"), "{value}: {message}");
    }
}

#[test]
fn test_select_runner_set_but_empty_is_a_config_error_with_its_line() {
    for key in ["python_runner", "js_runner"] {
        let message = failure(&format!("{MINIMAL}[test_select]\n{key} = \"  \"\n"));
        assert!(
            message.contains(&format!("test_select.{key} is set but empty")),
            "{message}"
        );
        assert!(message.contains("line 3"), "{message}");
    }
}

#[test]
fn test_select_rust_args_are_empty_by_default_and_kept_as_written() {
    assert!(ok(MINIMAL).rust_args().is_empty());
    for args in [
        &["--all-features"][..],
        &["--features", "a,b", "--locked"],
        &["--features=a,b", "--no-default-features"],
        &["-F", "a b", "-j", "2", "-vv"],
        &["-Fa", "-j2", "--release", "--profile", "ci"],
        &["--target", "x86_64-pc-windows-msvc", "--offline"],
    ] {
        let config = ok(&format!(
            "{MINIMAL}[test_select]\nrust_args = {}\n",
            serde_json::to_string(args).unwrap()
        ));
        assert_eq!(config.rust_args(), strings(args));
    }
}
