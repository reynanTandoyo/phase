//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use std::fs;
use std::process::Command;
use support1::*;
use support3::*;
use tempfile::TempDir;

/// `tracer = "off"` with the real shell and a `flutter.bat` that reports every
/// file it is given as passed.
#[cfg(windows)]
#[test]
fn an_untraced_flutter_run_splits_a_long_list_too() {
    let names: Vec<String> = (0..120)
        .map(|n| format!("some_feature_page_with_a_rather_long_name_and_number_{n:03}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let project = FlutterProject::new(&names, "tracer = \"off\"");
    let tools = TempDir::new().expect("tempdir");
    write(
        tools.path(),
        "flutter.bat",
        "@echo off\r\n\
         setlocal enabledelayedexpansion\r\n\
         echo call>>\"%~dp0calls.txt\"\r\n\
         set /a id=0\r\n\
         for %%f in (%*) do if \"%%~xf\"==\".dart\" (\r\n\
         \x20 echo {\"type\":\"suite\",\"suite\":{\"id\":!id!,\"path\":\"%%~f\"},\"time\":0}\r\n\
         \x20 set /a id+=1\r\n\
         )\r\n\
         echo {\"type\":\"done\",\"success\":true,\"time\":1}\r\n",
    );
    // phase needs todo and dossier; bare names only find programs on Windows.
    let source = tools.path().join("fake_tool.rs");
    fs::write(
        &source,
        r#"fn main() { println!("{{\"ok\": true, \"data\": {{\"running_version\": \"99.0.0\"}}}}"); }"#,
    )
    .expect("write the fake tool");
    let todo = tools.path().join("todo.exe");
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&todo)
        .arg(&source)
        .output()
        .expect("run rustc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::copy(&todo, tools.path().join("dossier.exe")).expect("copy the fake tool");
    let mut paths = vec![tools.path().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));

    let output = Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("--dir")
        .arg(project.root())
        .arg("test-changed")
        .env("PATH", std::env::join_paths(paths).expect("PATH"))
        .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
        .env_remove("PHASE_QUEUE_TOKEN")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run phase");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let steps: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("PHASE-STEP "))
        .collect();
    let expected: Vec<String> = names
        .iter()
        .map(|name| format!("{} ok 0.000", dart_id(name)))
        .collect();
    assert_eq!(steps, expected);
    let calls = fs::read_to_string(tools.path().join("calls.txt")).expect("the calls");
    assert_eq!(calls.lines().count(), 2, "{calls}");
}

#[test]
fn a_rust_test_that_starts_the_program_is_skipped_on_the_second_run() {
    let project = Project::new();
    let root = project.root();
    write(root, "src/bin/my-tool.rs", "fn main() {}\n");
    write(
        root,
        "tests/a_test.rs",
        "#[test]\nfn uses_a() {\n    let exe = std::env::var(\"CARGO_BIN_EXE_my-tool\").unwrap();\n    assert!(std::process::Command::new(exe).status().unwrap().success());\n    assert!(demo::a::run() > 0);\n}\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add program"]);
    let tracer = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        ..FakeState::default()
    });

    let first = project.run_traced(&args(), &tracer).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    let second = project.run_traced(&args(), &tracer).expect("second run");
    assert!(second.failed.is_none(), "{}", second.human);
    assert!(
        ids(&second, "skipped").iter().any(|id| id == A_TEST),
        "{}",
        second.data
    );
}
