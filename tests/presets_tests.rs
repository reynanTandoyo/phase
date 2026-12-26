use std::fs;
use std::path::Path;

use phase::config::{CompiledConfig, EffectiveLandCheck, LandCheckSource, PhaseConfig};
use phase::presets::{
    ANTIGRAVITY_EDIT_TOOLS, CLAUDE_CODE_EDIT_TOOLS, LIVE_TEST_EDIT_ALLOWLIST, LandCheckDependency,
    ReferencedPath, SkipReason, StackPreset,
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

/// Judges one changed file in a workspace whose package `crates/app` has the
/// Rust file `file` (relative to the package) with the text `source`.
fn judge_source(file: &str, source: &str, changed: &str) -> LandCheckDependency {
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
    write_file(dir.path(), &format!("crates/app/{file}"), source);
    // The changed file is not on disk, as after a delete or a rename.
    StackPreset::Rust.land_check_dependency(
        dir.path(),
        &strings(&[changed]),
        &default_clean_ignore(),
    )
}

fn referenced(path: &str, named_by: &str) -> LandCheckDependency {
    LandCheckDependency::Referenced(vec![ReferencedPath {
        path: path.to_owned(),
        named_by: named_by.to_owned(),
    }])
}

fn independent(path: &str) -> LandCheckDependency {
    LandCheckDependency::Independent(SkipReason::OutsideRustPackages(strings(&[path])))
}

#[test]
fn rust_land_check_depends_on_files_that_packages_read_from_outside() {
    let judge = |source: &str, changed: &str| judge_source("src/lib.rs", source, changed);
    let named = |path: &str| referenced(path, "crates/app/src/lib.rs");

    let include = "#![doc = include_str!(\"../../../README.md\")]\n";
    assert_eq!(judge(include, "README.md"), named("README.md"));
    assert_eq!(
        judge(include, "docs/guide.md"),
        independent("docs/guide.md")
    );

    // Resolved against the folder of the file and against the package folder.
    for source in [
        "const A: &str = include_str!(\"../../../ui/src/a.json\");\n",
        "const A: &str = include_str!(\"../../ui/src/a.json\");\n",
        "const A: &str = include_str!(r\"..\\..\\..\\ui\\src\\a.json\");\n",
        "const A: &str = include_str!(\"..\\\\..\\\\..\\\\ui\\\\src\\\\a.json\");\n",
        "const A: &str = include_str!(r#\"../../../ui/src/a.json\"#);\n",
        "const A: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../ui/src/a.json\"));\n",
    ] {
        assert_eq!(
            judge(source, "ui/src/a.json"),
            named("ui/src/a.json"),
            "{source}"
        );
        // The shared folder names `ui` and `src` are no reference.
        for other in ["ui/src/b.svelte", "ui/a.json", "web/src/a.json"] {
            assert_eq!(judge(source, other), independent(other), "{source}");
        }
    }

    let module = "#[path = \"../../../shared/mod.rs\"]\nmod shared;\n";
    assert_eq!(judge(module, "shared/mod.rs"), named("shared/mod.rs"));
    assert_eq!(judge(module, "shared/sub.rs"), named("shared/sub.rs"));

    let folder = "static D: Dir = include_dir!(\"../../../proto/\");\n";
    assert_eq!(judge(folder, "proto/v1/a.proto"), named("proto/v1/a.proto"));
    assert_eq!(judge(folder, "protocol/a.md"), independent("protocol/a.md"));

    // Naming a file without a way out of the package is no dependency.
    let mention = "//! See README.md.\n";
    assert_eq!(judge(mention, "README.md"), independent("README.md"));

    // Outside a build script the parts of a path are not put together.
    let climbs = "fn f(d: &std::path::Path) { d.parent().unwrap().join(\"proto\"); }\n";
    assert_eq!(judge(climbs, "proto/a.proto"), independent("proto/a.proto"));
}

#[test]
fn a_literal_that_resolves_to_the_repository_root_references_nothing() {
    for source in [
        "const ROOT: &str = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../..\");\n",
        "const ROOT: &str = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../\");\n",
    ] {
        for path in ["README.md", "ui/src/a.json"] {
            assert_eq!(
                judge_source("src/lib.rs", source, path),
                independent(path),
                "{source}"
            );
        }
    }
}

#[test]
fn comments_and_character_literals_do_not_hide_or_fake_a_reference() {
    let judge = |source: &str| judge_source("src/lib.rs", source, "ui/a.json");

    for comment in [
        "// include_str!(\"../../../ui/a.json\")\n",
        "/* outer /* inner */ \"../../../ui/a.json\" */\n",
    ] {
        assert_eq!(judge(comment), independent("ui/a.json"), "{comment}");
    }
    for before in [
        "// one \" quote\n",
        "/* one \" quote */\n",
        "const Q: char = '\"';\n",
        "const Q: char = '\\'';\nconst P: u8 = b'\"';\n",
        "fn f<'a>(x: &'a str) -> &'a str { x }\n",
        "const S: &str = \"an escaped \\\" quote\";\n",
        "const S: &str = r#\"a raw \" quote\"#;\n",
        "const S: &str = \"\u{e4}\u{20ac}\";\nconst C: char = '\u{20ac}';\n",
    ] {
        let source = format!("{before}const A: &str = include_str!(\"../../../ui/a.json\");\n");
        assert_eq!(
            judge(&source),
            referenced("ui/a.json", "crates/app/src/lib.rs"),
            "{source}"
        );
    }
}

#[test]
fn a_build_script_that_joins_path_parts_references_the_file_name_and_the_first_folder() {
    let script = "fn main() {\n    let dir = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\"));\n    let root = dir.parent().unwrap().parent().unwrap();\n    root.join(\"proto\").join(\"src\");\n    root.join(\"ui\\\\schema.json\");\n}\n";
    let judge = |changed: &str| judge_source("build.rs", script, changed);
    for path in ["proto/v1/api.proto", "web/deep/schema.json"] {
        assert_eq!(judge(path), referenced(path, "crates/app/build.rs"));
    }
    // `src` is only a folder in the middle, and `proto` must be a whole part.
    for path in ["web/src/b.svelte", "protocol/a.md"] {
        assert_eq!(judge(path), independent(path));
    }

    // The file named by package.build follows the same rule.
    let dir = TempDir::new().unwrap();
    write_file(
        dir.path(),
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\nbuild = \"../../scripts/gen.rs\"\n",
    );
    write_file(dir.path(), "scripts/gen.rs", script);
    assert_eq!(
        StackPreset::Rust.land_check_dependency(
            dir.path(),
            &strings(&["proto/v1/api.proto"]),
            &default_clean_ignore()
        ),
        referenced("proto/v1/api.proto", "scripts/gen.rs")
    );
}

/// Judges one changed file in a repository without a root manifest that holds
/// `files`.
fn judge_files(files: &[(&str, &str)], changed: &str) -> LandCheckDependency {
    let dir = TempDir::new().unwrap();
    for (rel, content) in files {
        write_file(dir.path(), rel, content);
    }
    StackPreset::Rust.land_check_dependency(
        dir.path(),
        &strings(&[changed]),
        &default_clean_ignore(),
    )
}

const APP_MANIFEST: (&str, &str) = (
    "crates/app/Cargo.toml",
    "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
);

#[test]
fn a_shared_rust_file_references_its_folder_and_is_read_as_a_source() {
    let files = [
        APP_MANIFEST,
        (
            "crates/app/src/lib.rs",
            "#[path = \"../../../shared/mod.rs\"]\nmod shared;\n",
        ),
        (
            "shared/mod.rs",
            "mod sub;\nconst A: &str = include_str!(\"../ui/a.json\");\n",
        ),
        (
            "shared/sub.rs",
            "const B: &str = include_str!(\"../web/b.json\");\n",
        ),
    ];
    for (changed, named_by) in [
        ("shared/mod.rs", "crates/app/src/lib.rs"),
        ("shared/sub.rs", "crates/app/src/lib.rs"),
        ("shared/deep/x.rs", "crates/app/src/lib.rs"),
        ("ui/a.json", "shared/mod.rs"),
        ("web/b.json", "shared/sub.rs"),
    ] {
        assert_eq!(judge_files(&files, changed), referenced(changed, named_by));
    }
    for changed in ["ui/b.json", "other/sub.rs"] {
        assert_eq!(judge_files(&files, changed), independent(changed));
    }
}

#[test]
fn shared_rust_files_that_name_each_other_end_the_search() {
    let files = [
        APP_MANIFEST,
        (
            "crates/app/src/lib.rs",
            "#[path = \"../../../one/a.rs\"]\nmod a;\n",
        ),
        ("one/a.rs", "#[path = \"../two/b.rs\"]\nmod b;\n"),
        (
            "two/b.rs",
            "#[path = \"../one/a.rs\"]\nmod a;\nconst C: &str = include_str!(\"../ui/c.json\");\n",
        ),
    ];
    assert_eq!(
        judge_files(&files, "two/sub.rs"),
        referenced("two/sub.rs", "one/a.rs")
    );
    assert_eq!(
        judge_files(&files, "ui/c.json"),
        referenced("ui/c.json", "two/b.rs")
    );
    assert_eq!(judge_files(&files, "ui/d.json"), independent("ui/d.json"));
}

#[test]
fn a_shared_rust_file_in_the_repository_root_references_only_its_modules() {
    let files = [
        APP_MANIFEST,
        (
            "crates/app/src/lib.rs",
            "#[path = \"../../../common.rs\"]\nmod common;\n",
        ),
        (
            "common.rs",
            "const A: &str = include_str!(\"ui/a.json\");\n",
        ),
    ];
    for changed in ["common.rs", "sub.rs", "common/sub.rs"] {
        assert_eq!(
            judge_files(&files, changed),
            referenced(changed, "crates/app/src/lib.rs")
        );
    }
    assert_eq!(
        judge_files(&files, "ui/a.json"),
        referenced("ui/a.json", "common.rs")
    );
    for changed in ["README.md", "other/sub.rs", "ui/b.json"] {
        assert_eq!(judge_files(&files, changed), independent(changed));
    }
}

#[test]
fn a_macro_crate_follows_the_rule_of_build_scripts() {
    let climbs = "fn f(d: &std::path::Path) { d.parent().unwrap().join(crate::parts::DIR); }\n";
    let parts = "pub const DIR: &str = \"proto\";\n";
    let judge = |lib: &str| {
        let manifest = format!("{}{lib}", APP_MANIFEST.1);
        judge_files(
            &[
                (APP_MANIFEST.0, manifest.as_str()),
                ("crates/app/src/lib.rs", climbs),
                ("crates/app/src/parts.rs", parts),
            ],
            "proto/v1/a.proto",
        )
    };
    for lib in [
        "[lib]\nproc-macro = true\n",
        "[lib]\nproc_macro = true\n",
        "[lib]\ncrate-type = [\"proc-macro\"]\n",
    ] {
        assert_eq!(
            judge(lib),
            referenced("proto/v1/a.proto", "crates/app/src/parts.rs"),
            "{lib}"
        );
    }
    assert_eq!(
        judge("[lib]\nproc-macro = false\n"),
        independent("proto/v1/a.proto")
    );
}

#[test]
fn all_files_in_the_folder_of_a_build_script_count_as_build_script() {
    let main = "mod paths;\nfn main() { paths::root().parent().unwrap().join(paths::DIR); }\n";
    let paths = "pub const DIR: &str = \"proto\";\n";
    let judge = |build: &str, folder: &str, changed: &str| {
        let manifest = format!("{}build = \"{build}\"\n", APP_MANIFEST.1);
        judge_files(
            &[
                (APP_MANIFEST.0, manifest.as_str()),
                (&format!("{folder}/main.rs"), main),
                (&format!("{folder}/paths.rs"), paths),
            ],
            changed,
        )
    };
    assert_eq!(
        judge("build/main.rs", "crates/app/build", "proto/a.proto"),
        referenced("proto/a.proto", "crates/app/build/paths.rs")
    );
    assert_eq!(
        judge("build/main.rs", "crates/app/build", "web/a.proto"),
        independent("web/a.proto")
    );

    // Outside the package the modules of the script count as well.
    let outside = |changed: &str| judge("../../scripts/main.rs", "scripts", changed);
    assert_eq!(
        outside("proto/a.proto"),
        referenced("proto/a.proto", "scripts/paths.rs")
    );
    assert_eq!(
        outside("scripts/paths.rs"),
        referenced("scripts/paths.rs", "scripts/main.rs")
    );
    assert_eq!(outside("scripts/run.sh"), independent("scripts/run.sh"));
}

#[test]
fn a_test_file_that_joins_path_parts_references_nothing() {
    let source = "#[test]\nfn reads() { std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).parent().unwrap().join(\"proto\").join(\"a.proto\"); }\n";
    assert_eq!(
        judge_source("tests/reads.rs", source, "proto/a.proto"),
        independent("proto/a.proto")
    );
}

#[cfg(windows)]
#[test]
fn references_ignore_case_on_windows() {
    let source = "const A: &str = include_str!(\"../../../UI/A.json\");\n";
    assert_eq!(
        judge_source("src/lib.rs", source, "ui/a.json"),
        referenced("ui/a.json", "crates/app/src/lib.rs")
    );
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
