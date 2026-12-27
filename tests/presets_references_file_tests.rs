#[path = "support/presets.rs"]
mod support;

use phase::presets::{LandCheckDependency, ReferencedPath, SkipReason, StackPreset};
use support::*;
use tempfile::TempDir;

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
