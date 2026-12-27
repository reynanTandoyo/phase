#[path = "support/config.rs"]
mod support;

use phase::cmd::init::render_config;
use phase::config::{DEFAULT_PROBE_MINUTES, DEFAULT_PROBES_PER_CYCLE};
use phase::presets::StackPreset;
use std::fs;
use std::path::Path;
use std::time::Duration;
use support::*;

// ------------------------------------------------- build_cache_dirs_in (T-323)

fn cargo_folder(root: &Path, folder: &str) {
    let dir = root.join(folder);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
}

fn cache_dirs(presets: &str, root: &Path) -> Vec<std::path::PathBuf> {
    ok(&format!("presets = [{presets}]\n{MINIMAL}")).build_cache_dirs_in(root)
}

// ------------------------------------------------------------ probe settings (DEC-076)

#[test]
fn probe_settings_default_to_ten_minutes_and_five_per_cycle() {
    let config = ok(MINIMAL);
    assert_eq!(config.raw.probe_minutes, DEFAULT_PROBE_MINUTES);
    assert_eq!(config.probe_minutes(), 10.0);
    assert_eq!(config.probe_time_limit(), Some(Duration::from_secs(600)));
    assert_eq!(config.raw.probes_per_cycle, DEFAULT_PROBES_PER_CYCLE);
    assert_eq!(config.probes_per_cycle(), 5);
}

#[test]
fn probe_settings_parse_zero_and_custom_values() {
    let off = ok(&format!(
        "{MINIMAL}probe_minutes = 0\nprobes_per_cycle = 0\n"
    ));
    assert_eq!(off.probe_minutes(), 0.0);
    assert_eq!(off.probe_time_limit(), None);
    assert_eq!(off.probes_per_cycle(), 0);

    let custom = ok(&format!(
        "{MINIMAL}probe_minutes = 2.5\nprobes_per_cycle = 12\n"
    ));
    assert_eq!(custom.probe_minutes(), 2.5);
    assert_eq!(custom.probe_time_limit(), Some(Duration::from_secs(150)));
    assert_eq!(custom.probes_per_cycle(), 12);
}

#[test]
fn probe_settings_reject_invalid_values() {
    for value in ["-1", "-0.5", "nan", "inf", "1e300"] {
        let message = failure(&format!("{MINIMAL}probe_minutes = {value}\n"));
        assert!(message.contains("probe_minutes"), "{value}: {message}");
        assert!(message.contains("line 2"), "{value}: {message}");
    }
    assert!(!failure(&format!("{MINIMAL}probe_minutes = \"10\"\n")).is_empty());
    assert!(!failure(&format!("{MINIMAL}probes_per_cycle = -1\n")).is_empty());
    assert!(!failure(&format!("{MINIMAL}probes_per_cycle = \"5\"\n")).is_empty());
}

#[test]
fn init_template_documents_probe_keys_above_agents_and_parses_when_uncommented() {
    let text = render_config(&[StackPreset::Rust]);
    assert!(text.contains("# probe_minutes = 10"), "{text}");
    assert!(text.contains("# probes_per_cycle = 5"), "{text}");
    let agents = text.find("\n[agents]\n").expect("agents header");
    assert!(
        text.find("# probe_minutes = 10").expect("probe_minutes") < agents,
        "probe_minutes must sit above [agents]"
    );
    let uncommented = text
        .replace("live_check_cmd = \"\"", "live_check_cmd = \"echo ok\"")
        .replace("# probe_minutes = 10", "probe_minutes = 7")
        .replace("# probes_per_cycle = 5", "probes_per_cycle = 3");
    let config = ok(&uncommented);
    assert_eq!(config.probe_minutes(), 7.0);
    assert_eq!(config.probes_per_cycle(), 3);
}

#[test]
fn preset_test_runners_match_test_commands_and_allow_builds() {
    let config = ok(&format!(
        "{MINIMAL}presets = [\"python\", \"rust\", \"flutter\", \"node\"]\n"
    ));
    for refused in [
        "pytest",
        "pytest -q tests/",
        "uv run pytest -x",
        "unittest discover",
        "cargo test",
        "cargo test --test probe_tests",
        "cargo +nightly test",
        "cargo nextest run",
        "flutter test",
        "dart test",
        "npm test",
        "npm run test",
        "npm run test:unit",
        "pnpm test",
        "yarn test",
        "bun test",
        "pnpm vitest run",
        "vitest run",
        "jest --watch",
        "mocha",
        "playwright test",
    ] {
        assert!(
            config.test_runner_match(refused).is_some(),
            "expected test_runner_match to refuse `{refused}`"
        );
    }

    for allowed in [
        "cargo build",
        "cargo build --release --bin bench",
        "cargo check --all-targets",
        "flutter build apk",
        "npm run build",
        "python -m build",
        "echo \"cargo test\"",
        "mycargo test",
    ] {
        assert!(
            config.test_runner_match(allowed).is_none(),
            "expected test_runner_match to allow `{allowed}`"
        );
    }
}

#[test]
fn build_cache_dirs_in_adds_the_target_of_every_cargo_folder() {
    let root = tempfile::tempdir().unwrap();
    cargo_folder(root.path(), "crates");
    cargo_folder(root.path(), "app/src-tauri");
    let expected = [
        Path::new("target").to_path_buf(),
        Path::new("app/src-tauri/target").to_path_buf(),
        Path::new("crates/target").to_path_buf(),
    ];
    assert_eq!(cache_dirs("\"rust\"", root.path()), expected);

    // A Cargo.toml at the root changes nothing.
    cargo_folder(root.path(), "");
    assert_eq!(cache_dirs("\"rust\"", root.path()), expected);
}

#[test]
fn build_cache_dirs_in_lists_no_folder_inside_another() {
    let root = tempfile::tempdir().unwrap();
    cargo_folder(root.path(), "build");
    assert_eq!(
        cache_dirs("\"flutter\", \"rust\"", root.path()),
        ["build", ".dart_tool", "target"].map(std::path::PathBuf::from)
    );
}

#[test]
fn build_cache_dirs_in_is_empty_for_python_and_node() {
    let root = tempfile::tempdir().unwrap();
    cargo_folder(root.path(), "crates");
    assert!(cache_dirs("\"python\", \"node\"", root.path()).is_empty());
}
