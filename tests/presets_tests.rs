use std::fs;
use std::path::Path;

use phase::config::{CompiledConfig, EffectiveLandCheck, LandCheckSource, PhaseConfig};
use phase::presets::{
    ANTIGRAVITY_EDIT_TOOLS, CLAUDE_CODE_EDIT_TOOLS, LIVE_TEST_EDIT_ALLOWLIST, LandCheckDependency,
    SkipReason, StackPreset,
};
use regex::Regex;
use tempfile::TempDir;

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

fn default_clean_ignore() -> Vec<String> {
    vec![
        "TODO.md".to_owned(),
        "TODO-archive.md".to_owned(),
        "DOSSIER/".to_owned(),
    ]
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn land_check_dependency_skips_empty_and_clean_ignore_paths() {
    let tmp = TempDir::new().unwrap();
    let ignore = default_clean_ignore();

    for preset in [StackPreset::Rust, StackPreset::Flutter] {
        assert_eq!(
            preset.land_check_dependency(tmp.path(), &[], &ignore),
            LandCheckDependency::Independent(SkipReason::NoFiles)
        );
        assert_eq!(
            preset.land_check_dependency(
                tmp.path(),
                &strings(&["TODO.md", "DOSSIER/decisions/DEC-070.md"]),
                &ignore
            ),
            LandCheckDependency::Independent(SkipReason::CleanIgnoreOnly(strings(&[
                "TODO.md",
                "DOSSIER/decisions/DEC-070.md"
            ])))
        );
    }
    assert_eq!(
        StackPreset::Flutter.land_check_dependency(
            tmp.path(),
            &strings(&["lib/main.dart"]),
            &ignore
        ),
        LandCheckDependency::Affected(strings(&["lib/main.dart"]))
    );
}

#[test]
fn rust_land_check_dependency_for_virtual_workspace() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"crates/*\"]\nexclude = [\"crates/docs\"]\n\n[workspace.dependencies]\nshared = { path = \"libs/shared\" }\n\n[patch.crates-io]\npatched = { path = \"vendor/patched\" }\n",
    );
    write_file(
        root,
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\nbuild = \"../../scripts/custom_build.rs\"\n\n[lib]\npath = \"../../extra_lib/lib.rs\"\n\n[dependencies]\nlocal_dep = { path = \"../../deps/local_dep\" }\n",
    );
    write_file(
        root,
        "libs/shared/Cargo.toml",
        "[package]\nname = \"shared\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write_file(
        root,
        "vendor/patched/Cargo.toml",
        "[package]\nname = \"patched\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write_file(
        root,
        "deps/local_dep/Cargo.toml",
        "[package]\nname = \"local_dep\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write_file(root, "crates/docs/guide.md", "docs\n");
    write_file(root, "docs/guide.md", "docs\n");

    let ignore = default_clean_ignore();

    // Docs and files outside every Cargo package and workspace file set do not matter.
    assert_eq!(
        StackPreset::Rust.land_check_dependency(
            root,
            &strings(&["docs/guide.md", "README.md", "crates/docs/guide.md"]),
            &ignore
        ),
        LandCheckDependency::Independent(SkipReason::OutsideRustPackages(strings(&[
            "docs/guide.md",
            "README.md",
            "crates/docs/guide.md"
        ])))
    );
    assert_eq!(
        StackPreset::Rust.land_check_dependency(
            root,
            &strings(&["TODO.md", "docs/guide.md"]),
            &ignore
        ),
        LandCheckDependency::Independent(SkipReason::OutsideRustPackages(strings(&[
            "docs/guide.md"
        ])))
    );

    // Files inside a package, workspace file set, path dep, patch, external target/build, or deleted member matter.
    for path in [
        "crates/app/src/lib.rs",
        "crates/app/assets/prompt.md",
        "Cargo.toml",
        "Cargo.lock",
        ".cargo/config.toml",
        "rust-toolchain.toml",
        "libs/shared/src/lib.rs",
        "vendor/patched/src/lib.rs",
        "deps/local_dep/src/lib.rs",
        "scripts/custom_build.rs",
        "extra_lib/helper.rs",
        "crates/deleted/src/lib.rs",
    ] {
        assert_eq!(
            StackPreset::Rust.land_check_dependency(root, &strings(&[path]), &ignore),
            LandCheckDependency::Affected(strings(&[path])),
            "{path} must affect the built-in Rust land check"
        );
    }
}

#[test]
fn rust_land_check_dependency_for_root_and_nested_packages() {
    let ignore = default_clean_ignore();

    // Root package: clean_ignore does not matter; files inside root package do.
    let root_pkg = TempDir::new().unwrap();
    write_file(
        root_pkg.path(),
        "Cargo.toml",
        "[package]\nname = \"root\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    assert_eq!(
        StackPreset::Rust.land_check_dependency(root_pkg.path(), &strings(&["TODO.md"]), &ignore),
        LandCheckDependency::Independent(SkipReason::CleanIgnoreOnly(strings(&["TODO.md"])))
    );
    assert_eq!(
        StackPreset::Rust.land_check_dependency(
            root_pkg.path(),
            &strings(&["src/lib.rs"]),
            &ignore
        ),
        LandCheckDependency::Affected(strings(&["src/lib.rs"]))
    );
    assert_eq!(
        StackPreset::Rust.land_check_dependency(root_pkg.path(), &strings(&["README.md"]), &ignore),
        LandCheckDependency::Affected(strings(&["README.md"]))
    );

    // Nested package (no root Cargo.toml): docs outside backend/ do not matter; backend/ and root cargo config do.
    let nested = TempDir::new().unwrap();
    write_file(
        nested.path(),
        "backend/Cargo.toml",
        "[package]\nname = \"backend\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    assert_eq!(
        StackPreset::Rust.land_check_dependency(
            nested.path(),
            &strings(&["docs/guide.md", "web/app.ts"]),
            &ignore
        ),
        LandCheckDependency::Independent(SkipReason::OutsideRustPackages(strings(&[
            "docs/guide.md",
            "web/app.ts"
        ])))
    );
    for path in [
        "backend/src/main.rs",
        "backend/Cargo.toml",
        ".cargo/config.toml",
        "rust-toolchain.toml",
    ] {
        assert_eq!(
            StackPreset::Rust.land_check_dependency(nested.path(), &strings(&[path]), &ignore),
            LandCheckDependency::Affected(strings(&[path])),
            "{path} must affect nested Rust package"
        );
    }
}

#[test]
fn rust_land_check_depends_on_files_that_packages_read_from_outside() {
    let ignore = default_clean_ignore();
    let judge = |source: &str, changed: &str| {
        let dir = TempDir::new().unwrap();
        write_file(
            dir.path(),
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\"]\n",
        );
        write_file(
            dir.path(),
            "crates/app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        write_file(dir.path(), "crates/app/src/lib.rs", source);
        // The changed file is not on disk, as after a delete or a rename.
        StackPreset::Rust.land_check_dependency(dir.path(), &strings(&[changed]), &ignore)
    };
    let affected = |path: &str| LandCheckDependency::Affected(strings(&[path]));
    let independent = |path: &str| {
        LandCheckDependency::Independent(SkipReason::OutsideRustPackages(strings(&[path])))
    };

    let include = "#![doc = include_str!(\"../../../README.md\")]\n";
    assert_eq!(judge(include, "README.md"), affected("README.md"));
    assert_eq!(
        judge(include, "docs/guide.md"),
        independent("docs/guide.md")
    );

    let module = "#[path = \"../../../shared/mod.rs\"]\nmod shared;\n";
    assert_eq!(judge(module, "shared/sub.rs"), affected("shared/sub.rs"));

    let climbs = "fn f(d: &std::path::Path) { d.parent().unwrap().join(\"proto\"); }\n";
    assert_eq!(
        judge(climbs, "proto/api.proto"),
        affected("proto/api.proto")
    );

    // Naming a file without a way out of the package is no dependency.
    let mention = "//! See README.md.\n";
    assert_eq!(judge(mention, "README.md"), independent("README.md"));
}

#[test]
fn rust_land_check_dependency_returns_unsure_when_manifests_missing_or_invalid() {
    let ignore = default_clean_ignore();

    let empty = TempDir::new().unwrap();
    assert!(matches!(
        StackPreset::Rust.land_check_dependency(empty.path(), &strings(&["docs/a.md"]), &ignore),
        LandCheckDependency::Unsure(_)
    ));

    let broken = TempDir::new().unwrap();
    write_file(broken.path(), "Cargo.toml", "[workspace\nbroken = true");
    assert!(matches!(
        StackPreset::Rust.land_check_dependency(broken.path(), &strings(&["docs/a.md"]), &ignore),
        LandCheckDependency::Unsure(_)
    ));

    let no_members = TempDir::new().unwrap();
    write_file(
        no_members.path(),
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\n",
    );
    assert!(matches!(
        StackPreset::Rust.land_check_dependency(
            no_members.path(),
            &strings(&["docs/a.md"]),
            &ignore
        ),
        LandCheckDependency::Unsure(_)
    ));
}

#[test]
fn effective_land_check_distinguishes_configured_and_preset_sources() {
    let compile = |presets: &[&str], land_check_cmd: Option<&str>| {
        CompiledConfig::compile(PhaseConfig {
            presets: strings(presets),
            land_check_cmd: land_check_cmd.map(str::to_owned),
            live_check_cmd: "echo live".to_owned(),
            ..PhaseConfig::default()
        })
        .unwrap()
    };

    assert_eq!(
        compile(&["rust"], None).effective_land_check(),
        Some(EffectiveLandCheck {
            command: "cargo check --all-targets",
            source: LandCheckSource::Preset(StackPreset::Rust),
        })
    );
    assert_eq!(
        compile(&["rust"], Some("cargo check --all-targets")).effective_land_check(),
        Some(EffectiveLandCheck {
            command: "cargo check --all-targets",
            source: LandCheckSource::Configured,
        })
    );
    assert_eq!(
        compile(&["flutter"], None).effective_land_check(),
        Some(EffectiveLandCheck {
            command: "flutter analyze",
            source: LandCheckSource::Preset(StackPreset::Flutter),
        })
    );
    assert_eq!(compile(&["python"], None).effective_land_check(), None);
}
