//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::{NO_BUILD_INPUTS_REASON, run_with_tracer};
use phase::cmd::{Ctx, Report};
use phase::git::Repo;
use phase::select::store::PassStore;

use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use support1::*;
use support3::*;
use tempfile::TempDir;

// ------------------------------ what a Rust build depends on (T-399)

/// A repository with the package `app`, whose build script reads files, and the
/// package `other` without a build script. Neither has a doc unit: the one of
/// `app` would always run, and the one of `other` depends on the whole workspace.
struct BuildProject {
    dir: TempDir,
    repo: Repo,
}

impl BuildProject {
    /// In the folder `repo` of `dir`.
    fn new(dir: TempDir) -> Self {
        let root = dir.path().join("repo");
        let manifest = |name: &str| {
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\ndoctest = false\n"
            )
        };
        for (path, content) in [
            (
                "Cargo.toml",
                "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"other\"]\n",
            ),
            (".gitignore", "target/\nmade.txt\n"),
            (
                "phase.toml",
                "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n",
            ),
            ("app/Cargo.toml", &manifest("app")),
            (
                "app/build.rs",
                r#"fn main() {
    let value = std::fs::read_to_string("gen.txt").unwrap();
    let out = std::env::var("OUT_DIR").unwrap();
    let source = format!("pub const VALUE: i32 = {};\n", value.trim());
    std::fs::write(std::path::Path::new(&out).join("gen.rs"), source).unwrap();
    for path in ["gen.txt", "data", "later.txt", "made.txt"] {
        println!("cargo:rerun-if-changed={path}");
    }
}
"#,
            ),
            ("app/gen.txt", "1\n"),
            ("app/data/a.txt", "1\n"),
            (
                "app/src/lib.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn is_one() {\n        assert_eq!(super::VALUE, 1);\n    }\n}\n",
            ),
            (
                "app/tests/pure.rs",
                "#[test]\nfn is_one() {\n    assert_eq!(app::VALUE, 1);\n}\n",
            ),
            ("other/Cargo.toml", &manifest("other")),
            ("other/src/lib.rs", ""),
            ("other/tests/plain.rs", "#[test]\nfn runs() {}\n"),
        ] {
            write(&root, path, content);
        }
        new_repo(
            &root,
            &[
                ("user.email", "test@example.com"),
                ("user.name", "Test User"),
            ],
        );
        let lock = Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&root)
            .output()
            .expect("run cargo");
        assert!(lock.status.success(), "{lock:?}");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(&root).expect("discover repo");
        Self { dir, repo }
    }

    fn root(&self) -> &Path {
        self.repo.root()
    }

    fn tracer(&self) -> FakeTracer {
        FakeTracer::new(FakeState {
            root: self.root().to_path_buf(),
            ..FakeState::default()
        })
    }

    fn run(&self, args: &TestChangedArgs, tracer: &FakeTracer) -> Report {
        let ctx = Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        };
        run_with_tracer(args, &ctx, &tracer.factory()).expect("run")
    }

    /// Runs `args` and checks that every selected unit passed.
    fn pass(&self, args: &TestChangedArgs, tracer: &FakeTracer) -> Report {
        let report = self.run(args, tracer);
        assert!(report.failed.is_none(), "{}", report.human);
        report
    }

    /// The units a run would select now, each with the reason.
    fn selected(&self) -> BTreeMap<String, String> {
        let report = self.run(&dry_run(), &self.tracer());
        ids(&report, "selected")
            .into_iter()
            .map(|id| (id.clone(), reason_of(&report, "selected", &id)))
            .collect()
    }
}

#[test]
fn a_file_that_a_build_script_reads_selects_the_units_built_with_it() {
    let project = BuildProject::new(TempDir::new().expect("tempdir"));
    let root = project.root();
    let first = project.pass(&all_args(), &project.tracer());
    let (app, other): (Vec<String>, Vec<String>) = ids(&first, "selected")
        .into_iter()
        .partition(|id| id.starts_with("rust:app:"));
    for id in ["rust:app:lib", "rust:app:test:pure"] {
        assert!(app.iter().any(|unit| unit == id), "{app:?}");
    }
    assert!(!other.is_empty());
    assert_eq!(project.selected(), BTreeMap::new());

    // A named file, a new and a removed file in a named folder, and a named path
    // that did not exist.
    for (path, content, reason) in [
        ("app/gen.txt", Some("2\n"), "changed: app/gen.txt"),
        ("app/data/b.txt", Some("1\n"), "changed: app/data"),
        ("app/data/a.txt", None, "changed: app/data, app/data/a.txt"),
        ("app/later.txt", Some("1\n"), "changed: app/later.txt"),
    ] {
        let before = fs::read_to_string(root.join(path)).ok();
        let set = |content: Option<&str>| match content {
            Some(content) => write(root, path, content),
            None => fs::remove_file(root.join(path)).expect("remove file"),
        };
        set(content);
        assert_eq!(project.selected(), each(&app, reason), "{path}");
        set(before.as_deref());
        assert_eq!(project.selected(), BTreeMap::new(), "{path}");
    }

    write(root, "app/gen.txt", "2\n");
    let explained_units = explained(
        &project.run(&explain(&["app/gen.txt"]), &project.tracer()),
        0,
    );
    let read: Vec<_> = app.iter().map(|id| pair(id, "read it")).collect();
    assert_eq!(explained_units, read);

    // The test fails now, and the audit agrees with the selection.
    let failing = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        failing_command: Some("pure".to_string()),
        ..FakeState::default()
    });
    let report = project.run(&audit(), &failing);
    assert_eq!(report.data["missed"], json!([]), "{}", report.human);
    assert_eq!(
        report.data["failed_selected"],
        json!(["rust:app:test:pure"])
    );

    // `ignore` applies to what a build script reads.
    write(root, "app/gen.txt", "1\n");
    project.pass(&args(), &project.tracer());
    write(root, "app/gen.txt", "3\n");
    assert_eq!(project.selected(), each(&app, "changed: app/gen.txt"));
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\nignore = [\"app/gen.txt\"]\n",
    );
    assert_eq!(project.selected(), BTreeMap::new());
}

#[test]
fn a_rust_record_of_an_older_phase_runs_once() {
    let project = BuildProject::new(TempDir::new().expect("tempdir"));
    let first = project.pass(&all_args(), &project.tracer());
    let units = ids(&first, "selected");
    assert_eq!(project.selected(), BTreeMap::new());

    let path = PassStore::path_in(&project.repo.phase_dir());
    let text = fs::read_to_string(&path).expect("read store");
    let mut store: serde_json::Value = serde_json::from_str(&text).expect("parse store");
    let records = store["units"].as_object_mut().expect("units");
    for record in records.values_mut() {
        let trace = record["trace"].as_object_mut().expect("trace");
        assert_eq!(trace.remove("build_inputs"), Some(json!(true)));
    }
    fs::write(&path, store.to_string()).expect("write store");

    let reason = format!("always runs: {NO_BUILD_INPUTS_REASON}");
    assert_eq!(project.selected(), each(&units, &reason));
    let again = project.pass(&args(), &project.tracer());
    assert_eq!(ids(&again, "selected"), units);
    assert_eq!(project.selected(), BTreeMap::new());
}

#[test]
fn a_file_that_a_test_creates_was_missing_for_the_build_and_is_no_clash() {
    let project = BuildProject::new(TempDir::new().expect("tempdir"));
    // Git ignores the file, so its digest is the one of its content.
    let tracer = FakeTracer::new(FakeState {
        root: project.root().to_path_buf(),
        creates: Some(("pure".to_string(), "app/made.txt".to_string())),
        ..FakeState::default()
    });
    let first = project.pass(&all_args(), &tracer);
    let app: Vec<String> = ids(&first, "selected")
        .into_iter()
        .filter(|id| id.starts_with("rust:app:"))
        .collect();
    let serial = || {
        let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
        store.serial().clone()
    };

    // The build script would find it now. The other units of the package were
    // only built with it, so they do not disturb the test that writes it.
    assert_eq!(project.selected(), each(&app, "changed: app/made.txt"));
    assert_eq!(serial(), BTreeSet::new());

    project.pass(&args(), &tracer);
    assert_eq!(project.selected(), BTreeMap::new());
    assert_eq!(serial(), BTreeSet::new());
}

#[test]
fn cargo_settings_are_inputs_of_every_rust_unit() {
    // Not in the temp folder, whose files are no inputs of a test.
    let dir = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).expect("tempdir");
    let project = BuildProject::new(dir);
    let root = project.root();
    // With a doc unit.
    let manifest = fs::read_to_string(root.join("other/Cargo.toml")).expect("read manifest");
    let manifest = manifest.replace("doctest = false", "doctest = true");
    write(root, "other/Cargo.toml", &manifest);
    let first = project.pass(&all_args(), &project.tracer());
    let units = ids(&first, "selected");
    assert!(units.contains(&"rust:other:doc".to_string()), "{units:?}");
    assert_eq!(project.selected(), BTreeMap::new());
    let all_name = |part: &str| {
        let selected = project.selected();
        assert!(selected.keys().eq(&units), "{selected:?}");
        for (id, reason) in &selected {
            assert!(
                reason.starts_with("changed: ") && reason.contains(part),
                "{id}: {reason}"
            );
        }
    };

    // A new file above the repository.
    let above = project.dir.path().join(".cargo");
    write(&above, "config.toml", "[env]\nFOO = \"1\"\n");
    all_name("config.toml");
    fs::remove_dir_all(&above).expect("remove settings");
    assert_eq!(project.selected(), BTreeMap::new());

    // A new one in the workspace, then a change of it.
    write(root, ".cargo/config.toml", "[env]\nFOO = \"1\"\n");
    all_name(".cargo/config.toml");
    project.pass(&args(), &project.tracer());
    assert_eq!(project.selected(), BTreeMap::new());
    write(root, ".cargo/config.toml", "[env]\nFOO = \"2\"\n");
    all_name(".cargo/config.toml");
}
