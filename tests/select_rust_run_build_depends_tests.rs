#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::FileUniverse;
use phase::select::rust_run::{
    Artifact, RustBuild, ScriptRun, read_script_runs, rerun_paths, script_inputs,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use support::*;
use tempfile::TempDir;

/// Writes the package `name` with an empty library and `rest` in its manifest.
fn write_package(root: &Path, name: &str, rest: &str) {
    write_file(
        root,
        &format!("{name}/Cargo.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}"),
    );
    write_file(root, &format!("{name}/src/lib.rs"), "");
}

/// The messages of cargo about the build script of the package in `dir`, whose
/// output is in `<root>/repo/target/debug/build/demo-1/output`.
fn script_messages(root: &Path, dir: &str, source: &str, output: &str) -> (Artifact, ScriptRun) {
    let build = "repo/target/debug/build/demo-1";
    write_file(root, &format!("{build}/output"), output);
    let artifact = Artifact {
        package_id: format!("{source}#demo@0.1.0"),
        manifest_path: root.join(dir).join("Cargo.toml"),
        kinds: vec!["custom-build".to_string()],
        name: "build-script-build".to_string(),
        test: false,
        filenames: Vec::new(),
        executable: None,
    };
    let run = ScriptRun {
        package_id: artifact.package_id.clone(),
        out_dir: root.join(build).join("out"),
        env: Vec::new(),
    };
    (artifact, run)
}

const LOCAL: &str = "path+file:///repo";

#[test]
fn units_depend_on_what_the_build_script_of_a_local_dependency_names() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"dep\", \"other\"]\n",
    );
    write_package(
        root,
        "app",
        "\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write_file(root, "app/tests/uses.rs", "#[test]\nfn uses() {}\n");
    write_package(root, "dep", "");
    write_file(
        root,
        "dep/build.rs",
        r#"fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    println!("cargo:rerun-if-changed=gen.txt");
    println!("cargo::rerun-if-changed=data");
    println!("cargo::rerun-if-changed=../shared/table.txt");
    println!("cargo::rerun-if-changed=later.txt");
    println!("cargo::rerun-if-changed={out}");
    println!("cargo::rerun-if-changed={out}/missing.txt");
    println!("cargo::rerun-if-changed=../target/debug/missing.txt");
    println!("cargo::rerun-if-changed=../.git/HEAD");
    println!("cargo::rerun-if-env-changed=DEMO");
    std::fs::write(format!("{out}/made.txt"), "").unwrap();
}
"#,
    );
    write_package(root, "other", "");
    write_file(
        root,
        "other/build.rs",
        "fn main() {\n    println!(\"cargo::rerun-if-changed=other.txt\");\n}\n",
    );
    for path in [
        "dep/gen.txt",
        "dep/data/a.txt",
        "dep/data/sub/b.txt",
        "shared/table.txt",
        "other/other.txt",
    ] {
        write_file(root, path, "1\n");
    }
    let lib = make_unit("rust:app:lib", "lib", "app", "");
    let uses = make_unit("rust:app:test:uses", "test", "app", "uses");
    let project = demo_project(vec![lib.clone(), uses.clone()]);
    let inputs = || {
        let universe = FileUniverse::default();
        let build =
            RustBuild::build(root, &project, &[&lib, &uses], &universe, &[], Echo::Silent).unwrap();
        let [first, second] = [&lib, &uses].map(|unit| {
            let inputs = build.unit_inputs(unit);
            assert_eq!(inputs.untraceable, None);
            // Without the sources, which differ.
            let mut files = below(root, &inputs.files);
            files.retain(|path| path.ends_with(".txt"));
            let absent = below(root, &inputs.absent);
            (files, below(root, &inputs.folders), absent)
        });
        assert_eq!(first, second);
        first
    };
    let settings = [".cargo/config", ".cargo/config.toml"];

    let (files, folders, absent) = inputs();
    let expected = [
        "dep/data/a.txt",
        "dep/data/sub/b.txt",
        "dep/gen.txt",
        "shared/table.txt",
    ];
    assert_eq!(files, names(&expected));
    assert_eq!(folders, names(&["dep/data", "dep/data/sub"]));
    assert_eq!(absent, names(&[settings[0], settings[1], "dep/later.txt"]));

    fs::remove_file(root.join("dep/data/a.txt")).unwrap();
    write_file(root, "dep/data/new/c.txt", "1\n");
    write_file(root, "dep/later.txt", "1\n");
    let (files, folders, absent) = inputs();
    let expected = [
        "dep/data/new/c.txt",
        "dep/data/sub/b.txt",
        "dep/gen.txt",
        "dep/later.txt",
        "shared/table.txt",
    ];
    assert_eq!(files, names(&expected));
    let expected = ["dep/data", "dep/data/new", "dep/data/sub"];
    assert_eq!(folders, names(&expected));
    assert_eq!(absent, names(&settings));
}

#[test]
fn a_build_script_without_rerun_lines_depends_on_its_whole_package() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let script = "fn main() {\n    println!(\"cargo::rustc-check-cfg=cfg(demo)\");\n}\n";
    write_package(root, "tool", "");
    write_file(root, "tool/build.rs", script);
    write_file(root, "tool/notes/deep/a.txt", "1\n");
    // The package in the root of the workspace.
    write_package(root, ".", "\n[workspace]\nmembers = [\"tool\"]\n");
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    write_file(root, "Cargo.toml", &manifest.replace("\".\"", "\"demo\""));
    write_file(root, "build.rs", script);
    write_file(root, "docs/a.txt", "1\n");
    write_file(root, "ignored.log", "1\n");
    write_file(root, "fixtures/inner/Cargo.toml", "[package]\n");
    write_file(root, "fixtures/inner/a.txt", "1\n");
    let demo = make_unit("rust:demo:lib", "lib", "demo", "");
    let tool = make_unit("rust:tool:lib", "lib", "tool", "");
    let project = demo_project(vec![demo.clone(), tool.clone()]);
    let inputs = |universe: &FileUniverse| {
        let units = [&demo, &tool];
        let build = RustBuild::build(root, &project, &units, universe, &[], Echo::Silent).unwrap();
        units.map(|unit| {
            let inputs = build.unit_inputs(unit);
            assert_eq!(inputs.untraceable, None);
            (below(root, &inputs.files), below(root, &inputs.folders))
        })
    };

    // Git lists all but the ignored file. The packages below a package do not
    // count, nor does the target folder, even when git does not ignore it.
    let listed = [
        "Cargo.lock",
        "Cargo.toml",
        "build.rs",
        "docs/a.txt",
        "fixtures/inner/Cargo.toml",
        "fixtures/inner/a.txt",
        "src/lib.rs",
        "target/CACHEDIR.TAG",
        "tool/Cargo.toml",
        "tool/build.rs",
        "tool/notes/deep/a.txt",
        "tool/src/lib.rs",
    ];
    let universe = FileUniverse::from_entries(listed.map(|path| (path, "blob")));
    let [in_demo, in_tool] = inputs(&universe);
    let files = [
        "Cargo.lock",
        "Cargo.toml",
        "build.rs",
        "docs/a.txt",
        "src/lib.rs",
    ];
    let folders = ["", "docs", "fixtures", "src"];
    assert_eq!(in_demo, (names(&files), names(&folders)));
    let files = [
        "Cargo.lock",
        "Cargo.toml",
        "tool/Cargo.toml",
        "tool/build.rs",
        "tool/notes/deep/a.txt",
        "tool/src/lib.rs",
    ];
    let folders = ["tool", "tool/notes", "tool/notes/deep", "tool/src"];
    assert_eq!(in_tool, (names(&files), names(&folders)));

    // Git does not list the package: everything in its folder counts.
    let [(files, folders), _] = inputs(&FileUniverse::default());
    assert!(files.contains("ignored.log"), "{files:?}");
    assert!(folders.contains("fixtures/inner"), "{folders:?}");
    let in_target = |paths: &BTreeSet<String>| paths.iter().any(|path| path.starts_with("target"));
    assert!(!in_target(&files) && !in_target(&folders), "{files:?}");
}

#[test]
fn the_output_of_a_build_script_is_found_in_both_places() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "repo/old.txt", "1\n");
    write_file(root, "repo/new.txt", "1\n");
    let universe = FileUniverse::default();
    let repo = root.join("repo");
    let (artifact, run) = script_messages(root, "repo", LOCAL, "cargo:rerun-if-changed=old.txt\n");
    let files = || {
        let artifacts = [artifact.clone()];
        let inputs = script_inputs(&repo, &universe, &artifacts, std::slice::from_ref(&run));
        assert_eq!(inputs.untraceable, None);
        assert!(inputs.absent.is_empty(), "{inputs:?}");
        below(&repo, &inputs.files)
    };
    assert_eq!(files(), names(&["old.txt"]));

    // Cargo 1.100. The target folder was moved after the script had run.
    let moved = root.join("before/out");
    let lines = format!(
        "cargo:rerun-if-changed=new.txt\ncargo:rerun-if-changed={}\n",
        moved.join("a.txt").display()
    );
    let folder = "repo/target/debug/build/demo-1/run";
    write_file(root, &format!("{folder}/stdout"), &lines);
    write_file(
        root,
        &format!("{folder}/root-output"),
        &moved.to_string_lossy(),
    );
    assert_eq!(files(), names(&["new.txt"]));
}

#[test]
fn a_script_that_names_its_whole_package_leaves_out_the_target_and_the_git_folder() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "repo/Cargo.toml", "");
    write_file(root, "repo/src/lib.rs", "");
    write_file(root, "repo/.git/HEAD", "ref\n");
    write_file(root, "repo/sub/.git", "gitdir: x\n");
    write_file(root, "repo/target/debug/demo.exe", "1\n");
    let repo = root.join("repo");
    let universe = FileUniverse::default();
    let (artifact, run) = script_messages(root, "repo", LOCAL, "cargo:rerun-if-changed=.\n");
    // Cargo tags its target folder, but not one that was there before. The
    // folder around the repository can be the target folder of another project.
    for tag in [
        "repo/Cargo.toml",
        "CACHEDIR.TAG",
        "repo/target/CACHEDIR.TAG",
    ] {
        write_file(root, tag, "");
        let artifacts = [artifact.clone()];
        let inputs = script_inputs(&repo, &universe, &artifacts, std::slice::from_ref(&run));
        let expected = names(&["Cargo.toml", "src/lib.rs"]);
        assert_eq!(below(&repo, &inputs.files), expected, "{tag}");
        assert_eq!(below(&repo, &inputs.folders), names(&["", "src", "sub"]));
    }
}

#[cfg(windows)]
#[test]
fn a_folder_link_that_leads_back_ends_the_search() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "repo/data/sub/a.txt", "1\n");
    let repo = root.join("repo");
    let link = std::process::Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J", "back", ".."])
        .current_dir(repo.join("data/sub"))
        .output()
        .unwrap();
    assert!(link.status.success(), "{link:?}");
    let (artifact, run) = script_messages(root, "repo", LOCAL, "cargo:rerun-if-changed=data\n");
    let inputs = script_inputs(&repo, &FileUniverse::default(), &[artifact], &[run]);
    assert_eq!(below(&repo, &inputs.files), names(&["data/sub/a.txt"]));
    let expected = ["data", "data/sub", "data/sub/back"];
    assert_eq!(below(&repo, &inputs.folders), names(&expected));
}

#[test]
fn a_build_script_whose_output_is_unknown_makes_its_units_untraceable() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let universe = FileUniverse::default();
    let (artifact, run) = script_messages(root, "repo", LOCAL, "");
    let why = |artifacts: &[Artifact], runs: &[ScriptRun]| {
        let inputs = script_inputs(&root.join("repo"), &universe, artifacts, runs);
        inputs.untraceable.expect("untraceable")
    };
    let artifacts = [artifact];
    fs::remove_file(root.join("repo/target/debug/build/demo-1/output")).unwrap();
    let missing = why(&artifacts, std::slice::from_ref(&run));
    assert!(
        missing.starts_with("what the build script of `demo` reads is unknown: its output"),
        "{missing}"
    );
    assert!(why(&artifacts, &[]).contains("where its output is"));
    assert!(why(&[], &[run]).contains("where the package is"));
}

#[test]
fn of_a_package_from_a_registry_only_named_paths_in_the_repository_count() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let repo = root.join("repo");
    write_file(root, "repo/proto/a.proto", "1\n");
    write_file(root, "registry/demo/Cargo.toml", "");
    write_file(root, "registry/demo/build.rs", "");
    let proto = repo.join("proto");
    let lines = format!(
        "cargo:rerun-if-changed=build.rs\ncargo:rerun-if-changed=gone.txt\ncargo:rerun-if-changed={}\ncargo:rerun-if-changed={}\n",
        proto.display(),
        repo.join("gone.proto").display()
    );
    let source = "registry+https://github.com/rust-lang/crates.io-index";
    for (output, files, absent) in [(lines.as_str(), 1, 1), ("nothing for cargo\n", 0, 0)] {
        let (artifact, run) = script_messages(root, "registry/demo", source, output);
        let inputs = script_inputs(&repo, &FileUniverse::default(), &[artifact], &[run]);
        assert_eq!(inputs.untraceable, None);
        assert_eq!(inputs.files.len(), files, "{inputs:?}");
        assert_eq!(inputs.folders.len(), files, "{inputs:?}");
        assert_eq!(inputs.absent.len(), absent, "{inputs:?}");
        assert_eq!(has_file(&inputs.files, "proto/a.proto"), files == 1);
        assert_eq!(has_file(&inputs.absent, "repo/gone.proto"), absent == 1);
    }
}

#[test]
fn rerun_lines_follow_the_rules_of_cargo() {
    let output = b"cargo:rerun-if-changed=a.txt\r\n  cargo::rerun-if-changed=b c.txt  \nsee cargo:rerun-if-changed=no.txt\ncargo: rerun-if-changed=no.txt\ncargo:rerun-if-changed\ncargo:rerun-if-changed=\xff.txt\ncargo::rerun-if-env-changed=X\ncargo:rerun-if-changed=last";
    assert_eq!(rerun_paths(output).unwrap(), ["a.txt", "b c.txt", "last"]);
    // A script that names only a variable reads no file for cargo.
    assert_eq!(
        rerun_paths(b"cargo:rerun-if-env-changed=X\n"),
        Some(Vec::new())
    );
    assert_eq!(rerun_paths(b"cargo:rustc-cfg=x\nhello\n"), None);
    assert_eq!(rerun_paths(b""), None);
}

#[test]
fn read_script_runs_reads_build_script_messages_only() {
    let stdout = concat!(
        "   Compiling demo v0.1.0\n",
        r#"{"reason":"compiler-artifact","package_id":"path+file:///d#demo@0.1.0"}"#,
        "\n",
        r#"{"reason":"build-script-executed","package_id":"path+file:///d#demo@0.1.0","linked_libs":[],"env":[],"out_dir":"C:\\d\\out"}"#,
        "\n",
    );
    let run = ScriptRun {
        package_id: "path+file:///d#demo@0.1.0".to_string(),
        out_dir: PathBuf::from("C:\\d\\out"),
        env: Vec::new(),
    };
    assert_eq!(read_script_runs(stdout), [run]);
}
