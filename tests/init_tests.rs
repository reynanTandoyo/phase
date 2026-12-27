//! Integration tests for `phase init` (T-009): stack detection, the written
//! phase.toml, the [agents] defaults (DEC-016), `--force` and the refusal to
//! overwrite an existing file.

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::cli::InitArgs;
use phase::cmd::init::{detect_presets, render_config, run};
use phase::cmd::{Ctx, Report};
use phase::config::{CompiledConfig, PhaseConfig, TestScope, TracerMode};
use phase::error::{EXIT_USAGE, PhaseError};
use phase::presets::StackPreset;
use serde_json::json;
use tempfile::TempDir;

/// The live check that turns the rendered file into a complete, valid config.
const LIVE_CHECK: &str = "live_check_cmd = \"cargo run -- --help\"";

/// A fresh git checkout on `main` in a temporary directory.
fn git_checkout() -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    let status = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(dir.path())
        .status()
        .expect("git must be installed to run these tests");
    assert!(status.success(), "git init failed");
    dir
}

/// Runs `phase init` with `dir` as the working directory.
fn init(dir: &Path, force: bool) -> Result<Report, PhaseError> {
    run(
        &InitArgs { force },
        &Ctx {
            json: false,
            dir: dir.to_path_buf(),
            quiet: true,
        },
    )
}

/// The phase.toml at the root of `root`, as written.
fn written(root: &Path) -> String {
    fs::read_to_string(root.join("phase.toml")).expect("phase.toml should exist")
}

/// The rendered file with a live check set, so it is a complete config.
fn with_live_check(text: &str) -> String {
    text.replace("live_check_cmd = \"\"", LIVE_CHECK)
}

/// Creates an empty marker file, and its parent directories.
fn touch(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create marker directory");
    }
    fs::write(path, "").expect("write marker file");
}

/// The preset names of a config, in order.
fn names(config: &PhaseConfig) -> Vec<&str> {
    config.presets.iter().map(String::as_str).collect()
}

#[test]
fn each_stack_is_detected_from_its_marker_file() {
    let cases: [(&str, StackPreset); 5] = [
        ("pyproject.toml", StackPreset::Python),
        ("Cargo.toml", StackPreset::Rust),
        ("flutter_app/pubspec.yaml", StackPreset::Flutter),
        ("pubspec.yaml", StackPreset::Flutter),
        ("package.json", StackPreset::Node),
    ];
    for (marker, expected) in cases {
        let dir = TempDir::new().expect("temp dir");
        touch(&dir.path().join(marker));
        assert_eq!(
            detect_presets(dir.path()),
            vec![expected],
            "marker {marker}"
        );
    }
}

#[test]
fn a_repository_without_markers_detects_no_stack() {
    let dir = TempDir::new().expect("temp dir");
    touch(&dir.path().join("README.md"));
    assert!(detect_presets(dir.path()).is_empty());
}

#[test]
fn multi_stack_repository_gets_every_detected_preset_in_order() {
    let checkout = git_checkout();
    let root = checkout.path();
    touch(&root.join("pyproject.toml"));
    touch(&root.join("Cargo.toml"));
    touch(&root.join("flutter_app").join("pubspec.yaml"));

    let report = init(root, false).expect("init should succeed");
    assert_eq!(report.command, "init");
    assert_eq!(report.data["presets"], json!(["python", "rust", "flutter"]));
    assert_eq!(report.data["overwritten"], json!(false));

    let config = PhaseConfig::from_toml(&with_live_check(&written(root)), "phase.toml")
        .expect("written config should be valid");
    assert_eq!(names(&config), ["python", "rust", "flutter"]);
}

#[test]
fn a_repository_without_markers_writes_empty_presets_and_says_so() {
    let checkout = git_checkout();
    let root = checkout.path();

    let report = init(root, false).expect("init should succeed");
    assert_eq!(report.data["presets"], json!([]));

    let text = written(root);
    assert!(text.contains("presets = []"), "{text}");
    assert!(text.contains("No stack was detected"), "{text}");
    let config = PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("written config should be valid");
    assert!(config.presets.is_empty());
}

#[test]
fn init_from_a_subdirectory_writes_the_repository_root() {
    let checkout = git_checkout();
    let root = checkout.path();
    touch(&root.join("package.json"));
    let subdir = root.join("packages").join("app");
    fs::create_dir_all(&subdir).expect("create subdirectory");

    init(&subdir, false).expect("init should succeed");

    assert!(root.join("phase.toml").is_file());
    assert!(!subdir.join("phase.toml").exists());
    let config = PhaseConfig::from_toml(&with_live_check(&written(root)), "phase.toml")
        .expect("written config should be valid");
    assert_eq!(names(&config), ["node"]);
}

#[test]
fn outside_a_git_checkout_init_refuses_with_a_git_error() {
    let dir = TempDir::new().expect("temp dir");

    let error = init(dir.path(), false).expect_err("init needs a git checkout");
    assert_eq!(error.code(), "git_error");
    assert!(!dir.path().join("phase.toml").exists());
}

#[test]
fn rendered_file_fails_only_on_the_empty_live_check_cmd() {
    let text = render_config(&[StackPreset::Rust, StackPreset::Node]);

    let error = PhaseConfig::from_toml(&text, "phase.toml")
        .expect_err("live_check_cmd is intentionally empty");
    assert_eq!(error.code(), "config_error");
    assert_eq!(error.exit_code(), EXIT_USAGE);
    assert!(
        error.to_string().contains("live_check_cmd is required"),
        "{error}"
    );
    assert!(
        text.contains("phase start refuses until live_check_cmd is set"),
        "{text}"
    );
}

#[test]
fn rendered_file_documents_land_check_cmd_and_still_parses() {
    let text = render_config(&[StackPreset::Rust, StackPreset::Flutter]);

    assert!(text.contains("# land_check_cmd = "), "{text}");
    PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("the rendered file should still parse with a live check set");
}

#[test]
fn rendered_file_documents_deferred_checks_and_still_parses() {
    let text = render_config(&[]);

    assert!(text.contains("# deferred_checks = \"cycle\""), "{text}");
    PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("the rendered file should still parse with a live check set");
}

#[test]
fn rendered_file_documents_test_scope_and_max_test_minutes_and_still_parses() {
    let text = render_config(&[StackPreset::Rust]);

    assert!(text.contains("# test_scope = \"changed\""), "{text}");
    assert!(text.contains("# max_test_minutes = 30"), "{text}");
    PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("the rendered file should still parse with a live check set");

    // Uncommenting the two lines gives valid values with the documented meaning.
    let uncommented = with_live_check(&text)
        .replace("# test_scope = \"changed\"", "test_scope = \"changed\"")
        .replace("# max_test_minutes = 30", "max_test_minutes = 30");
    let config = PhaseConfig::from_toml(&uncommented, "phase.toml")
        .expect("the uncommented template lines should parse");
    assert_eq!(config.test_scope, TestScope::Changed);
    assert_eq!(config.max_test_minutes, Some(30.0));
}

#[test]
fn rendered_file_shows_the_preset_clean_command_and_the_gate_contract() {
    let text = render_config(&[StackPreset::Rust, StackPreset::Node]);

    assert!(
        text.contains("# clean_cmd = \"cargo clean --profile dev\"  # preset default"),
        "{text}"
    );
    assert!(text.contains("# preset default (DEC-077)"), "{text}");
    assert!(text.contains("# max_build_cache_gb = 20"), "{text}");
    assert!(text.contains("prints nothing on stdout"), "{text}");
    PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("the rendered file should still parse with a live check set");
}

#[test]
fn rendered_file_without_a_clean_preset_shows_the_placeholder() {
    let text = render_config(&[StackPreset::Python]);

    assert!(text.contains("# clean_cmd = \"<command>\""), "{text}");
    assert!(text.contains("prints nothing on stdout"), "{text}");
    PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("the rendered file should still parse with a live check set");
}

#[test]
fn commands_are_placeholders_until_the_owner_sets_them() {
    let checkout = git_checkout();
    init(checkout.path(), false).expect("init should succeed");

    let config = PhaseConfig::from_toml(&with_live_check(&written(checkout.path())), "phase.toml")
        .expect("written config should be valid");
    assert_eq!(config.test_cmd, None);
    assert_eq!(config.build_cmd, None);
    assert_eq!(config.target_branch, "main");
    assert_eq!(config.live_check_cmd, "cargo run -- --help");
}

#[test]
fn every_preset_gets_phase_test_changed_as_test_cmd_and_a_lint_stage_example() {
    for preset in StackPreset::ALL {
        let text = with_live_check(&render_config(&[preset]));
        let config = PhaseConfig::from_toml(&text, "phase.toml").expect("valid config");
        assert_eq!(config.test_cmd.as_deref(), Some("phase test-changed"));
        assert!(
            config.test_stages.is_empty(),
            "the stage is only an example"
        );

        let uncommented = text
            .replace("# [[test_stages]]", "[[test_stages]]")
            .replace("# name = ", "name = ")
            .replace("# cmd = ", "cmd = ");
        let config = PhaseConfig::from_toml(&uncommented, "phase.toml")
            .expect("the uncommented stage example should parse");
        assert_eq!(config.test_stages.len(), 1);
        assert_eq!(
            config.test_stages[0].name,
            format!("lint-{}", preset.name())
        );
    }

    let text = render_config(&StackPreset::ALL);
    assert_eq!(text.matches("\ntest_cmd = ").count(), 1, "{text}");
    assert_eq!(text.matches("\n# [[test_stages]]\n").count(), 4, "{text}");
    assert!(
        text.contains("# cmd = \"cargo fmt --check && cargo clippy --all-targets -- -D warnings\""),
        "{text}"
    );
}

#[test]
fn init_documents_enforce_and_exception_as_comments_that_uncomment() {
    let text = with_live_check(&render_config(&[StackPreset::Node]));
    let config = PhaseConfig::from_toml(&text, "phase.toml").expect("valid config");
    assert!(config.test_select.enforce);
    assert!(config.test_select.exception.is_empty());

    let uncommented = text
        .replace("# [test_select]", "[test_select]")
        .replace("# enforce = true", "enforce = false")
        .replace("# [[test_select.exception]]", "[[test_select.exception]]")
        .replace("# stack = ", "stack = ")
        .replace("# reason = ", "reason = ")
        .replace("# until = ", "until = ");
    let config = PhaseConfig::from_toml(&uncommented, "phase.toml")
        .expect("the uncommented example should parse");
    assert!(!config.test_select.enforce);
    assert_eq!(config.test_select.exception.len(), 1);
    assert_eq!(config.test_select.exception[0].stack.name(), "js");
    assert_eq!(
        config.test_select.exception[0].until.to_string(),
        "2027-01-31"
    );
    assert!(config.agents.enforce, "[agents] keeps its own enforce");
}

#[test]
fn init_leaves_the_worker_models_to_the_built_in_list() {
    let checkout = git_checkout();
    init(checkout.path(), false).expect("init should succeed");

    let config =
        CompiledConfig::from_toml(&with_live_check(&written(checkout.path())), "phase.toml")
            .expect("written config should compile");

    assert!(config.agents_enforced());
    assert!(config.raw.agents.levels.is_empty());
    for level in phase::levels::DISPATCH_LEVELS {
        assert_eq!(
            config.agents_for_level(level),
            phase::levels::builtin(level)
        );
    }
    assert!(
        config.agents_for_level(5).is_empty(),
        "level 5 is never dispatched"
    );
}

#[test]
fn fresh_init_writes_the_file_and_reports_it_as_new() {
    let checkout = git_checkout();
    let root = checkout.path();

    let report = init(root, false).expect("init should succeed");
    assert_eq!(report.data["overwritten"], json!(false));
    assert_eq!(report.next, vec!["phase status".to_string()]);
    assert!(root.join("phase.toml").is_file());
}

#[test]
fn existing_phase_toml_is_refused_without_force_and_left_unchanged() {
    let checkout = git_checkout();
    let root = checkout.path();
    let original = "live_check_cmd = \"keep me\"\n";
    fs::write(root.join("phase.toml"), original).expect("write existing config");

    let error = init(root, false).expect_err("init must not overwrite without --force");
    assert_eq!(error.code(), "invalid_args");
    assert_eq!(error.exit_code(), EXIT_USAGE);
    assert_eq!(error.fixes().len(), 1);
    assert_eq!(error.fixes()[0], "phase init --force");
    assert_eq!(written(root), original);
}

#[test]
fn force_overwrites_an_existing_phase_toml() {
    let checkout = git_checkout();
    let root = checkout.path();
    fs::write(root.join("phase.toml"), "live_check_cmd = \"keep me\"\n")
        .expect("write existing config");
    touch(&root.join("Cargo.toml"));

    let report = init(root, true).expect("--force should overwrite the file");
    assert_eq!(report.data["overwritten"], json!(true));

    let text = written(root);
    assert!(!text.contains("keep me"), "{text}");
    let config = PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("written config should be valid");
    assert_eq!(names(&config), ["rust"]);
}

#[test]
fn every_optional_key_can_be_uncommented_and_stays_top_level() {
    // A key written below a table header belongs to that table, so the
    // optional keys must sit above [agents] (found in M22 TEST).
    let text = with_live_check(&render_config(&[StackPreset::Rust]))
        .replace(
            "# block_edits_in_live_test = true",
            "block_edits_in_live_test = false",
        )
        .replace("# deferred_checks = \"cycle\"", "deferred_checks = \"all\"")
        .replace("# test_scope = \"changed\"", "test_scope = \"all\"")
        .replace("# max_test_minutes = 30", "max_test_minutes = 30")
        .replace("# retry_failed_alone = false", "retry_failed_alone = true");
    let config = PhaseConfig::from_toml(&text, "phase.toml")
        .expect("the uncommented optional keys should parse as top-level keys");
    assert!(config.retry_failed_alone);
    assert!(!config.block_edits_in_live_test);
    assert_eq!(config.test_scope, TestScope::All);
    assert_eq!(config.max_test_minutes, Some(30.0));
}

#[test]
fn rendered_file_documents_test_select_and_still_parses() {
    let text = render_config(&[StackPreset::Python]);

    assert!(text.contains("# [test_select]"), "{text}");
    assert!(text.contains("# python_runner = "), "{text}");
    PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("the rendered file should still parse with a live check set");
}

#[test]
fn test_select_example_sits_above_agents_and_uncomments_to_valid_values() {
    let text = with_live_check(&render_config(&[StackPreset::Python]));
    let header = text.find("# [test_select]").expect("header is documented");
    let agents = text.find("\n[agents]\n").expect("agents table exists");
    assert!(header < agents, "[test_select] must sit above [agents]");

    let uncommented = text
        .replace("# [test_select]", "[test_select]")
        .replace("# ignore = ", "ignore = ")
        .replace("# shared_files = ", "shared_files = ")
        .replace("# global = ", "global = ")
        .replace("# python_runner = ", "python_runner = ")
        .replace("# rust_args = ", "rust_args = ")
        .replace("# js_runner = ", "js_runner = ")
        .replace("# dart_integration_tests = ", "dart_integration_tests = ")
        .replace("# dart_batch = ", "dart_batch = ")
        .replace("# vitest_batch = ", "vitest_batch = ")
        .replace("# python_roots = ", "python_roots = ")
        .replace("# separate = ", "separate = ")
        .replace("# tracer = ", "tracer = ")
        .replace("# jobs = ", "jobs = ");
    let config = PhaseConfig::from_toml(&uncommented, "phase.toml")
        .expect("the uncommented [test_select] example should parse");
    assert_eq!(config.test_select.ignore, vec!["docs/**".to_string()]);
    assert_eq!(
        config.test_select.shared_files,
        vec!["debug.log".to_string()]
    );
    assert_eq!(config.test_select.global, vec!["schema/**".to_string()]);
    assert_eq!(
        config.test_select.python_runner.as_deref(),
        Some("pytest -q")
    );
    assert_eq!(
        config.test_select.rust_args,
        vec!["--all-features".to_string()]
    );
    assert_eq!(config.test_select.js_runner.as_deref(), Some("npm test"));
    assert!(!config.test_select.dart_integration_tests);
    assert!(uncommented.contains("\ndart_batch = true  #"));
    assert!(config.test_select.dart_batch);
    assert!(uncommented.contains("\nvitest_batch = true  #"));
    assert_eq!(config.test_select.vitest_batch, Some(true));
    assert_eq!(config.test_select.python_roots, vec!["src".to_string()]);
    assert_eq!(config.test_select.separate, vec!["mobile/".to_string()]);
    assert_eq!(config.test_select.tracer, TracerMode::Auto);
    assert_eq!(config.test_select.jobs, 1);
}

#[test]
fn rendered_file_documents_tracer_and_jobs_commented() {
    let text = render_config(&[StackPreset::Python]);
    assert!(text.contains("# tracer = \"auto\""), "{text}");
    assert!(text.contains("# jobs = 1"), "{text}");
    let config = PhaseConfig::from_toml(&with_live_check(&text), "phase.toml")
        .expect("the rendered file should parse");
    assert_eq!(config.test_select.tracer, TracerMode::Auto);
    assert_eq!(config.test_select.jobs, phase::config::default_test_jobs());
}
