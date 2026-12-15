use phase::presets::{
    ANTIGRAVITY_EDIT_TOOLS, CLAUDE_CODE_EDIT_TOOLS, LIVE_TEST_EDIT_ALLOWLIST, StackPreset,
};
use regex::Regex;

/// True when any compiled pattern matches the command text.
fn any_match(patterns: &[Regex], command: &str) -> bool {
    patterns.iter().any(|pattern| pattern.is_match(command))
}

fn code_patterns(preset: StackPreset) -> Vec<Regex> {
    preset
        .compile_blocked_in_code()
        .expect("built-in CODE patterns must compile")
}

fn test_patterns(preset: StackPreset) -> Vec<Regex> {
    preset
        .compile_blocked_in_test()
        .expect("built-in TEST patterns must compile")
}

/// Static checks and read-only commands that must pass in every phase.
const STATIC_AND_READ_COMMANDS: &[&str] = &[
    "cargo check --all-targets",
    "cargo clippy --all-targets -- -D warnings",
    "cargo fmt",
    "cargo fmt --check",
    "flutter analyze",
    "dart analyze",
    "npx tsc --noEmit",
    "npx eslint .",
    "ruff check .",
    "mypy src",
    "git status",
    "git diff --stat",
    "ls -la",
    "cat README.md",
    "cat jest.config.js",
    "cat pytest.ini",
];

#[test]
fn every_built_in_pattern_compiles() {
    for preset in StackPreset::ALL {
        preset
            .compile_blocked_in_code()
            .expect("CODE patterns must compile");
        preset
            .compile_blocked_in_test()
            .expect("TEST patterns must compile");
    }
}

#[test]
fn preset_names_match_phase_toml_and_round_trip() {
    assert_eq!(
        StackPreset::ALL.map(StackPreset::name),
        ["python", "rust", "flutter", "node"]
    );
    for preset in StackPreset::ALL {
        assert_eq!(StackPreset::from_name(preset.name()), Some(preset));
    }
    assert_eq!(StackPreset::from_name("go"), None);
    assert_eq!(StackPreset::from_name("Rust"), None);
}

#[test]
fn code_patterns_block_each_stacks_test_and_build_commands() {
    let cases: &[(StackPreset, &str)] = &[
        (StackPreset::Python, "pytest"),
        (StackPreset::Python, "pytest tests/ -q"),
        (StackPreset::Python, "uv run pytest -x"),
        (StackPreset::Python, "python -m pytest tests"),
        (StackPreset::Rust, "cargo test"),
        (StackPreset::Rust, "cargo test --all-targets -- --nocapture"),
        (StackPreset::Rust, "cargo nextest run"),
        (StackPreset::Rust, "cargo build"),
        (StackPreset::Rust, "cargo build --release"),
        (StackPreset::Flutter, "flutter test"),
        (StackPreset::Flutter, "flutter test --coverage"),
        (StackPreset::Flutter, "flutter build apk"),
        (StackPreset::Flutter, "flutter build ios --release"),
        (StackPreset::Node, "npm test"),
        (StackPreset::Node, "npm run test"),
        (StackPreset::Node, "npm run test:unit"),
        (StackPreset::Node, "npx vitest run"),
        (StackPreset::Node, "npx jest --watch"),
        (StackPreset::Node, "npm run build"),
        (StackPreset::Node, "npm run build:prod"),
    ];
    for (preset, command) in cases {
        assert!(
            any_match(&code_patterns(*preset), command),
            "{} must block `{command}` in CODE",
            preset.name()
        );
    }
}

#[test]
fn every_preset_blocks_dev_check_and_dev_build_in_code() {
    for preset in StackPreset::ALL {
        let patterns = code_patterns(preset);
        assert!(any_match(&patterns, "dev check"), "{}", preset.name());
        assert!(any_match(&patterns, "dev build"), "{}", preset.name());
    }
}

#[test]
fn static_checks_and_read_only_commands_are_never_blocked() {
    for preset in StackPreset::ALL {
        let code = code_patterns(preset);
        let test = test_patterns(preset);
        for command in STATIC_AND_READ_COMMANDS {
            assert!(
                !any_match(&code, command),
                "{} must not block `{command}` in CODE",
                preset.name()
            );
            assert!(
                !any_match(&test, command),
                "{} must not block `{command}` in TEST",
                preset.name()
            );
        }
    }
}

#[test]
fn test_patterns_block_only_release_and_app_builds() {
    let blocked: &[(StackPreset, &str)] = &[
        (StackPreset::Python, "python -m build"),
        (StackPreset::Python, "uv build"),
        (StackPreset::Python, "pyinstaller app.spec"),
        (StackPreset::Rust, "cargo build --release"),
        (StackPreset::Rust, "cargo build -r"),
        (StackPreset::Flutter, "flutter build apk"),
        (StackPreset::Flutter, "flutter build appbundle --release"),
        (StackPreset::Node, "npm run build"),
    ];
    for (preset, command) in blocked {
        assert!(
            any_match(&test_patterns(*preset), command),
            "{} must block `{command}` in TEST",
            preset.name()
        );
    }

    let allowed: &[(StackPreset, &str)] = &[
        (StackPreset::Python, "pytest -q"),
        (StackPreset::Rust, "cargo test"),
        (StackPreset::Rust, "cargo nextest run"),
        (StackPreset::Rust, "cargo build"),
        (StackPreset::Flutter, "flutter test"),
        (StackPreset::Node, "npm test"),
        (StackPreset::Node, "npx vitest run"),
    ];
    for (preset, command) in allowed {
        assert!(
            !any_match(&test_patterns(*preset), command),
            "{} must allow `{command}` in TEST",
            preset.name()
        );
    }
}

#[test]
fn patterns_match_whole_commands_not_substrings() {
    let rust = code_patterns(StackPreset::Rust);
    assert!(!any_match(&rust, "mycargo test"));
    assert!(any_match(&rust, "cd app && cargo test"));
    assert!(any_match(&rust, "cargo test;echo done"));
}

#[test]
fn edit_tool_lists_match_claude_code_and_antigravity() {
    assert_eq!(
        CLAUDE_CODE_EDIT_TOOLS,
        ["Edit", "Write", "MultiEdit", "NotebookEdit"]
    );
    assert_eq!(ANTIGRAVITY_EDIT_TOOLS, ["edit_file", "write_file"]);
}

#[test]
fn live_test_allowlist_names_todo_files_and_dossier() {
    assert_eq!(
        LIVE_TEST_EDIT_ALLOWLIST,
        ["TODO.md", "TODO-archive.md", "DOSSIER/"]
    );
}
