//! `phase test-changed` names the features that the workspace turns on
//! (T-417, GitHub #67).

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::run_with_tracer;
use phase::cmd::{Ctx, Report};
use serde_json::json;
use std::process::Command;
use support1::*;
use tempfile::TempDir;

const LINE: &str = "Built with features that the workspace turns on: core (parallel)";
const WARNING: &str = "warning: cargo does not tell which features the workspace turns on (";

/// A dry run of every unit in a workspace whose `app` depends on `core` with
/// the features `features`.
fn dry_run_all(features: &str, lock: bool) -> Report {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    let package = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    let core = format!("{}\n[features]\nparallel = []\n", package("core"));
    let app = format!(
        "{}\n[dependencies]\ncore = {{ path = \"../core\", features = [{features}] }}\n",
        package("app")
    );
    for (path, content) in [
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"core\"]\n",
        ),
        (".gitignore", "target/\n"),
        ("phase.toml", "live_check_cmd = \"true\"\n"),
        ("app/Cargo.toml", app.as_str()),
        ("app/src/lib.rs", ""),
        ("core/Cargo.toml", core.as_str()),
        ("core/src/lib.rs", ""),
    ] {
        write(root, path, content);
    }
    new_repo(
        root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );
    if lock {
        let output = Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .output()
            .expect("run cargo");
        assert!(output.status.success(), "{output:?}");
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);
    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let args = TestChangedArgs {
        all: true,
        dry_run: true,
        ..TestChangedArgs::default()
    };
    run_with_tracer(&args, &ctx, &no_tracer).expect("run")
}

#[test]
fn a_workspace_feature_is_named() {
    let report = dry_run_all("\"parallel\"", true);
    assert!(report.human.contains(LINE), "{}", report.human);
    assert!(!report.human.contains(WARNING), "{}", report.human);
    assert_eq!(
        report.data["workspace_features"],
        json!([{ "package": "core", "features": ["parallel"] }])
    );
}

#[test]
fn a_workspace_without_such_a_feature_says_nothing() {
    let report = dry_run_all("", true);
    assert!(!report.human.contains("Built with"), "{}", report.human);
    assert!(!report.human.contains(WARNING), "{}", report.human);
    assert_eq!(report.data["workspace_features"], json!([]));
}

#[test]
fn a_workspace_without_a_lock_file_is_warned_about() {
    let report = dry_run_all("\"parallel\"", false);
    assert!(report.human.contains(WARNING), "{}", report.human);
    assert!(
        report
            .human
            .contains("name them in [test_select] rust_args"),
        "{}",
        report.human
    );
    assert_eq!(report.data["workspace_features"], json!([]));
}
