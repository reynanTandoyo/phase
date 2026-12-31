//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::git::Repo;
use phase::select::store::PassStore;

use std::fs;
use std::path::Path;
use std::process::Command;
use support1::*;
use support3::*;
use tempfile::TempDir;

#[test]
fn subprocess_rust_builds_and_tests_do_not_see_session_vars_and_keep_phase_vars() {
    let tools = TempDir::new().expect("tools tempdir");
    install_fake_prereqs(tools.path());

    let dir = TempDir::new().expect("project tempdir");
    let root = dir.path();
    new_repo(
        root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );

    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"envcheck\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(root, ".gitignore", "target/\n");

    let forbidden_list: String = SESSION_GROUP_SAMPLES
        .iter()
        .map(|(name, _, _)| format!("{name:?}"))
        // On Windows a HOME equal to USERPROFILE is removed too (T-396).
        .chain(cfg!(windows).then(|| format!("{:?}", "HOME")))
        .collect::<Vec<_>>()
        .join(", ");
    let check_fn = r#"const FORBIDDEN: &[&str] = &[__FORBIDDEN__];
fn assert_clean_env(where_from: &str) {
    for name in FORBIDDEN {
        assert!(
            std::env::var_os(name).is_none(),
            "{where_from} unexpectedly saw session var {name}={:?}",
            std::env::var_os(name)
        );
    }
    assert_eq!(
        std::env::var("PHASE_TEST_KEEP").ok().as_deref(),
        Some("keep-phase-var"),
        "{where_from} lost PHASE_* variable"
    );
    assert_eq!(
        std::env::var("ENVCHECK_SECRET").ok().as_deref(),
        Some("super-secret-value-not-in-store"),
        "{where_from} lost normal variable"
    );
}
"#
    .replace("__FORBIDDEN__", &forbidden_list);
    write(
        root,
        "build.rs",
        &format!("{check_fn}\nfn main() {{ assert_clean_env(\"build.rs\"); }}\n"),
    );
    write(
        root,
        "src/lib.rs",
        &format!(
            "pub fn ok() -> bool {{ true }}\n\n#[cfg(test)]\nmod tests {{\n    {check_fn}\n    #[test]\n    fn lib_sees_no_session_vars() {{ assert_clean_env(\"lib test\"); }}\n}}\n"
        ),
    );
    write(
        root,
        "tests/env_test.rs",
        &format!(
            "{check_fn}\n#[test]\nfn integration_sees_no_session_vars() {{ assert_clean_env(\"integration test\"); }}\n"
        ),
    );
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\n",
    );

    let lock = Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(root)
        .output()
        .expect("generate lockfile");
    assert!(lock.status.success());
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);

    let run_phase = |extra_args: &[&str], use_second: bool, extra_path: Option<&Path>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(root)
            .arg("--json")
            .arg("test-changed")
            .args(extra_args)
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env(
                "PHASE_TEST_KEEP",
                if use_second {
                    "keep-phase-var-2"
                } else {
                    "keep-phase-var"
                },
            )
            .env("ENVCHECK_SECRET", "super-secret-value-not-in-store")
            .stdin(std::process::Stdio::null());
        let mut paths = vec![tools.path().to_path_buf()];
        if let Some(extra) = extra_path {
            paths.push(extra.to_path_buf());
        }
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let joined_path = std::env::join_paths(paths).expect("join PATH");
        if cfg!(windows) && use_second && extra_path.is_none() {
            // Exercise mixed-case `Path` vs `PATH` end-to-end on Windows.
            cmd.env_remove("PATH").env("Path", joined_path);
        } else {
            cmd.env("PATH", joined_path);
        }
        if cfg!(windows) {
            let profile = std::env::var("USERPROFILE").expect("USERPROFILE");
            let home = if use_second {
                profile.replace('\\', "/")
            } else {
                profile
            };
            cmd.env("HOME", home);
        }
        for (name, first, second) in SESSION_GROUP_SAMPLES {
            cmd.env(name, if use_second { second } else { first });
        }
        cmd.output().expect("run phase")
    };

    // 1. Untraced run (`RustRunner::run`: cargo build, lib listing, lib test,
    // integration test, doc test) strips every session var while keeping
    // PHASE_* and normal vars.
    let untraced = run_phase(&[], false, None);
    let stdout = String::from_utf8_lossy(&untraced.stdout);
    let stderr = String::from_utf8_lossy(&untraced.stderr);
    assert!(untraced.status.success(), "{stdout}\n{stderr}");

    // 2. When this platform has a working tracer (Windows), verify traced
    // runs (`RustBuild::build`, `list_lib_tests`, direct test binaries),
    // zero re-selection across different session vars, PATH change naming,
    // and no raw secret values in passes.json.
    if phase::select::trace::tracer().check().is_ok() {
        write(
            root,
            "build.rs",
            &format!(
                "{check_fn}\n// trigger rebuild under RustBuild::build\nfn main() {{ assert_clean_env(\"build.rs\"); }}\n"
            ),
        );
        write(root, "phase.toml", "live_check_cmd = \"true\"\n");
        git(root, &["add", "build.rs", "phase.toml"]);
        git(root, &["commit", "-m", "enable tracer"]);

        let first = run_phase(&[], false, None);
        let stdout = String::from_utf8_lossy(&first.stdout);
        let stderr = String::from_utf8_lossy(&first.stderr);
        assert!(first.status.success(), "{stdout}\n{stderr}");

        // Raw secret value is never stored in passes.json.
        let repo = Repo::discover(root).expect("discover repo");
        let store_text =
            fs::read_to_string(PassStore::path_in(&repo.phase_dir())).expect("read store");
        assert!(store_text.contains("ENVCHECK_SECRET"), "{store_text}");
        assert!(
            !store_text.contains("super-secret-value-not-in-store"),
            "secret value leaked into passes.json: {store_text}"
        );

        // Changing every session variable group (and PHASE_TEST_KEEP, plus
        // mixed-case Path on Windows) selects none of the traced units.
        let second = run_phase(&["--dry-run"], true, None);
        let second_stdout = String::from_utf8_lossy(&second.stdout);
        let second_stderr = String::from_utf8_lossy(&second.stderr);
        assert!(second.status.success(), "{second_stdout}\n{second_stderr}");
        let env_json: serde_json::Value =
            serde_json::from_str(&second_stdout).expect("parse dry-run json");
        let skipped: Vec<&str> = env_json["data"]["skipped"]
            .as_array()
            .expect("skipped")
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert!(
            skipped.contains(&"rust:envcheck:test:env_test"),
            "env_test should be skipped across session change: {env_json}"
        );
        assert!(
            skipped.contains(&"rust:envcheck:lib:tests"),
            "lib:tests should be skipped across session change: {env_json}"
        );

        // Another PATH that finds the same programs selects none either (DEC-102).
        let extra_bin = TempDir::new().expect("extra PATH dir");
        let same = run_phase(&["--dry-run"], true, Some(extra_bin.path()));
        let same_stdout = String::from_utf8_lossy(&same.stdout);
        let same_stderr = String::from_utf8_lossy(&same.stderr);
        assert!(same.status.success(), "{same_stdout}\n{same_stderr}");
        let same_json: serde_json::Value =
            serde_json::from_str(&same_stdout).expect("parse same-programs json");
        assert!(
            same_json["data"]["skipped"]
                .as_array()
                .expect("skipped")
                .iter()
                .any(|item| item["id"] == "rust:envcheck:test:env_test"),
            "env_test should be skipped with an empty folder in PATH: {same_json}"
        );

        // With another linker in front, the reason names PATH and the program.
        write(extra_bin.path(), "link.exe", "another linker");
        let third = run_phase(&["--dry-run"], true, Some(extra_bin.path()));
        let third_stdout = String::from_utf8_lossy(&third.stdout);
        let third_stderr = String::from_utf8_lossy(&third.stderr);
        assert!(third.status.success(), "{third_stdout}\n{third_stderr}");
        let path_json: serde_json::Value =
            serde_json::from_str(&third_stdout).expect("parse path-change json");
        let env_test_reason = path_json["data"]["selected"]
            .as_array()
            .expect("selected")
            .iter()
            .find(|item| item["id"] == "rust:envcheck:test:env_test")
            .and_then(|item| item["reason"].as_str())
            .expect("env_test selected on PATH change");
        assert_eq!(
            env_test_reason,
            "environment changed: PATH finds another link"
        );
    }
}

#[test]
fn subprocess_python_js_and_flutter_runs_strip_session_variables() {
    let tools = TempDir::new().expect("tools tempdir");
    install_fake_prereqs(tools.path());

    // One tiny Rust probe binary masquerades as fake pytest, fake vitest and
    // fake flutter: it checks that none of the parent's session variables
    // reached the child (and that PHASE_TEST_KEEP stayed), then emits the
    // report format the caller asked for.
    let forbidden_pairs: String = SESSION_GROUP_SAMPLES
        .iter()
        .map(|(name, first, _)| format!("({name:?}, {first:?})"))
        .collect::<Vec<_>>()
        .join(", ");
    let probe_code = r#"use std::env;
use std::fs;
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("env_probe 1.0.0");
        return;
    }
    let samples: &[(&str, &str)] = &[__SAMPLES__];
    let shell_managed = ["SHLVL", "PWD", "OLDPWD", "_"];
    for (name, sentinel) in samples {
        if let Ok(val) = env::var(name) {
            if cfg!(windows) || !shell_managed.contains(name) || val == *sentinel {
                eprintln!("leaked session var {name}={val}");
                std::process::exit(9);
            }
        }
    }
    if env::var("PHASE_TEST_KEEP").ok().as_deref() != Some("keep-phase-var") {
        eprintln!("missing PHASE_TEST_KEEP");
        std::process::exit(10);
    }
    if let Some(report) = args.iter().find_map(|a| a.strip_prefix("--junitxml=")) {
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites><testsuite name=\"pytest\"><testcase classname=\"tests.test_a\" name=\"test_ok\" file=\"tests/test_a.py\" line=\"1\" time=\"0.01\"/></testsuite></testsuites>";
        fs::write(report, xml).expect("write junit");
    } else if let Some(report) = args.iter().find_map(|a| a.strip_prefix("--outputFile=")) {
        let json = "{\"testResults\":[{\"name\":\"src/a.test.js\",\"status\":\"passed\",\"startTime\":1,\"endTime\":2}]}";
        fs::write(report, json).expect("write js report");
    } else if args.iter().any(|a| a == "--collect-only") {
        println!("tests/test_a.py::test_ok");
    } else if args.first().map(String::as_str) == Some("list") {
        println!("[]");
    } else if args.first().map(String::as_str) == Some("test") {
        let files: Vec<&str> = args.iter().map(String::as_str).filter(|a| a.ends_with(".dart")).collect();
        for (i, file) in files.iter().enumerate() {
            let id = i as i64;
            println!("{{\"type\":\"suite\",\"suite\":{{\"id\":{id},\"path\":\"{file}\"}},\"time\":0}}");
            println!("{{\"type\":\"testStart\",\"test\":{{\"id\":{},\"suiteID\":{id},\"name\":\"ok\"}},\"time\":0}}", id + 100);
            println!("{{\"type\":\"testDone\",\"testID\":{},\"result\":\"success\",\"time\":1}}", id + 100);
        }
        println!("{{\"type\":\"done\",\"success\":true,\"time\":2}}");
    }
}
"#
    .replace("__SAMPLES__", &forbidden_pairs);
    fake_program::install(tools.path(), &["env_probe", "flutter"], &probe_code);

    let run_repo = |root: &Path| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(root)
            .arg("--json")
            .arg("test-changed")
            .env("PATH", path_with_prefix(tools.path()))
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env("PHASE_TEST_KEEP", "keep-phase-var")
            .stdin(std::process::Stdio::null());
        for (name, first, _) in SESSION_GROUP_SAMPLES {
            cmd.env(name, first);
        }
        let output = cmd.output().expect("run phase");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        // The question for the test files starts without them as well.
        assert!(!stdout.contains("cannot list"), "{stdout}\n{stderr}");
    };

    // Untraced Python, JS/TS and Flutter runs + traced runs (alone and shared)
    // when this host has a working tracer.
    let py_dir = TempDir::new().expect("py tempdir");
    let py_root = py_dir.path();
    new_repo(
        py_root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );
    write(
        py_root,
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(py_root, "tests/test_a.py", "def test_ok(): pass\n");
    write(
        py_root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\npython_runner = \"env_probe\"\n",
    );
    git(py_root, &["add", "."]);
    git(py_root, &["commit", "-m", "init"]);
    run_repo(py_root);

    let js_dir = TempDir::new().expect("js tempdir");
    let js_root = js_dir.path();
    new_repo(
        js_root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );
    write(
        js_root,
        "package.json",
        r#"{"name":"demo","devDependencies":{"vitest":"^2.0.0"}}"#,
    );
    write(js_root, "src/a.test.js", "export {};\n");
    write(
        js_root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\njs_runner = \"env_probe\"\n",
    );
    git(js_root, &["add", "."]);
    git(js_root, &["commit", "-m", "init"]);
    run_repo(js_root);

    let fl_dir = FlutterProject::new(&["a", "b"], "tracer = \"off\"");
    run_repo(fl_dir.root());

    if phase::select::trace::tracer().check().is_ok() {
        write(
            py_root,
            "phase.toml",
            "live_check_cmd = \"true\"\n\n[test_select]\npython_runner = \"env_probe\"\n",
        );
        run_repo(py_root);

        write(
            js_root,
            "phase.toml",
            "live_check_cmd = \"true\"\n\n[test_select]\njs_runner = \"env_probe\"\n",
        );
        run_repo(js_root);

        let fl_traced = FlutterProject::new(&["a", "b"], "jobs = 2");
        run_repo(fl_traced.root());
    }
}
