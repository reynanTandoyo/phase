//! Tests of what cargo made in a target folder (T-376, DEC-086): it counts by what
//! it was built from, everything else there by content.

#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{CargoOutputs, JudgedOutputs, RustBuild};
use phase::select::trace::{self, DigestContext, Normalizer, Observation, TraceRoots};
use phase::select::{FileUniverse, Project, Stack, TestUnit};
use std::collections::{BTreeMap, BTreeSet};
use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

/// The packages `app` and `tool`, each with a program and a test. The program
/// `tool` uses the library `helper` and a source that its build script writes from
/// `tool/gen.txt`.
fn write_workspace(root: &Path) {
    let manifest = |name: &str, rest: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}")
    };
    let uses_helper = "\n[dependencies]\nhelper = { path = \"../helper\" }\n";
    for (path, content) in [
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"helper\", \"tool\"]\n",
        ),
        ("app/Cargo.toml", &manifest("app", "")),
        ("app/src/main.rs", "fn main() {}\n"),
        ("app/tests/starts.rs", "#[test]\nfn starts() {}\n"),
        ("helper/Cargo.toml", &manifest("helper", "")),
        ("helper/src/lib.rs", "pub fn two() -> i32 { 2 }\n"),
        ("tool/Cargo.toml", &manifest("tool", uses_helper)),
        (
            "tool/build.rs",
            r#"fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let value = std::fs::read_to_string("gen.txt").unwrap();
    let source = format!("pub const VALUE: i32 = {};\n", value.trim());
    std::fs::write(std::path::Path::new(&out).join("gen.rs"), source).unwrap();
    println!("cargo:rerun-if-changed=gen.txt");
}
"#,
        ),
        ("tool/gen.txt", "1\n"),
        (
            "tool/src/main.rs",
            "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n\nfn main() {\n    println!(\"{}\", helper::two() + VALUE);\n}\n",
        ),
        ("tool/tests/runs.rs", "#[test]\nfn runs() {}\n"),
    ] {
        write_file(root, path, content);
    }
}

fn read(path: &str) -> Observation {
    Observation::Read(path.to_string())
}

fn listed(path: &str) -> Observation {
    Observation::Listed(path.to_string())
}

fn searched(folder: &str, pattern: &str) -> Observation {
    Observation::Searched {
        folder: folder.to_string(),
        pattern: pattern.to_string(),
    }
}

/// The files in the target folder of `root` whose name `is_wanted`, relative to
/// `root`.
fn built_files(root: &Path, is_wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.join("target")];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            } else if is_wanted(&entry.file_name().to_string_lossy()) {
                found.push(relative(root, &entry.path()));
            }
        }
    }
    found
}

/// The source that the build script of `tool` wrote.
fn generated_source(root: &Path) -> String {
    let found = built_files(root, |name| name == "gen.rs");
    let [only] = found.as_slice() else {
        panic!("{found:?}");
    };
    only.clone()
}

fn relative(root: &Path, path: &Path) -> String {
    let path = path.strip_prefix(root).unwrap();
    path.to_string_lossy().replace('\\', "/")
}

/// What a build of the tests of `app` and `tool` says about observations.
struct Judge<'a> {
    normalizer: Normalizer,
    outputs: CargoOutputs<'a>,
    app: TestUnit,
    tool: TestUnit,
    build: RustBuild,
}

impl<'a> Judge<'a> {
    fn new(root: &'a Path, universe: &'a FileUniverse) -> Self {
        let app = make_unit("rust:app:test:starts", "test", "app", "starts");
        let tool = make_unit("rust:tool:test:runs", "test", "tool", "runs");
        let project = demo_project(vec![app.clone(), tool.clone()]);
        let units = [&app, &tool];
        let build = RustBuild::build(root, &project, &units, universe, &[], Echo::Silent).unwrap();
        assert_eq!((build.failed(&app), build.failed(&tool)), (None, None));
        let normalizer = Normalizer::new(&TraceRoots::new(root), universe);
        let mut outputs = CargoOutputs::new(root, std::slice::from_ref(&project), universe, &[]);
        outputs.add(&normalizer, &project, &build);
        Self {
            normalizer,
            outputs,
            app,
            tool,
            build,
        }
    }

    fn judge(&self, unit: &TestUnit, observed: &[Observation]) -> JudgedOutputs {
        let observed = observed.iter().cloned().collect();
        self.outputs.judge(&self.normalizer, unit, &observed)
    }

    /// The paths that count for `unit` after it observed `observed`, and those that
    /// cargo made.
    fn split(
        &self,
        unit: &TestUnit,
        observed: &[Observation],
    ) -> (BTreeSet<String>, BTreeSet<String>) {
        let judged = self.judge(unit, observed);
        let paths = |found: Vec<&Observation>| {
            let found = found.into_iter();
            found.map(|it| it.path().to_string()).collect()
        };
        let observed = observed.iter().cloned().collect();
        (
            paths(judged.inputs(&observed).collect()),
            paths(judged.made.iter().collect()),
        )
    }
}

#[test]
fn what_cargo_reported_counts_by_what_it_was_built_from() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    let universe = FileUniverse::default();
    let judge = Judge::new(root, &universe);
    let tool = format!("target/debug/tool{EXE_SUFFIX}");
    let generated = generated_source(root);
    // Cargo links the program from the folder of the compiler.
    let linked = built_files(root, |name| {
        name.starts_with("tool") && name.ends_with(EXE_SUFFIX) && !name.ends_with(".d")
    });
    assert!(linked.contains(&tool) && linked.len() > 1, "{linked:?}");

    // The program of another package, one of its files and what its build script
    // wrote all stand for the same inputs.
    let sources = [
        "Cargo.toml",
        "Cargo.lock",
        "helper/Cargo.toml",
        "helper/src/lib.rs",
        "tool/Cargo.toml",
        "tool/build.rs",
        "tool/gen.txt",
        "tool/src/main.rs",
    ];
    let others = ["target/debug/tool.d", generated.as_str()];
    for path in linked.iter().map(String::as_str).chain(others) {
        let (inputs, made) = judge.split(&judge.app, &[read(path)]);
        for source in sources {
            assert!(inputs.contains(source), "{path}: {source}: {inputs:?}");
        }
        assert!(!inputs.iter().any(|it| it.starts_with("app/")), "{path}");
        assert!(!inputs.iter().any(|it| it.contains("target/")), "{path}");
        assert!(made.contains(path), "{made:?}");
        // The program was compiled with the generated source.
        assert!(made.contains(&generated), "{made:?}");
    }
    let binary = |unit: &TestUnit| {
        let executable = &judge.build.binary(unit).unwrap().executable;
        relative(root, executable)
    };
    let own_test = binary(&judge.app);
    for path in [format!("target/debug/app{EXE_SUFFIX}"), own_test] {
        // The unit has the inputs of its own package already.
        let (inputs, made) = judge.split(&judge.app, &[read(&path)]);
        assert!(inputs.iter().all(|it| it.starts_with("app/")), "{inputs:?}");
        assert_eq!(made, BTreeSet::from([path]));
    }
    // The test program of another unit has sources that no other build holds.
    let (inputs, _) = judge.split(&judge.app, &[read(&binary(&judge.tool))]);
    assert!(inputs.contains("tool/tests/runs.rs"), "{inputs:?}");
    if cfg!(windows) {
        let shouted = tool.to_uppercase();
        let (_, made) = judge.split(&judge.app, &[read(&shouted)]);
        assert!(made.contains(&shouted), "{made:?}");
    }
}

#[test]
fn other_files_in_the_target_folder_count_by_content() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    let universe = FileUniverse::default();
    let judge = Judge::new(root, &universe);
    let generated = generated_source(root);
    let (out, _) = generated.rsplit_once('/').unwrap();

    let other = format!("target/debug/other{EXE_SUFFIX}");
    for path in [
        other.as_str(),
        "target/data/own.txt",
        "target/debug/tool.txt",
        "target/tmp/own.txt",
        "target",
        "targets/debug",
    ] {
        let is_folder_of_cargo = path == "target";
        let (inputs, made) = judge.split(&judge.app, &[read(path)]);
        assert_eq!(made.contains(path), is_folder_of_cargo, "{path}");
        assert_eq!(inputs.contains(path), !is_folder_of_cargo, "{path}");
        assert_eq!(inputs.len() + made.len(), 1, "{path}");
    }
    // Paths that were written or missing keep their meaning.
    let tool = format!("target/debug/tool{EXE_SUFFIX}");
    let kept = [
        Observation::Written(tool.clone()),
        Observation::Absent("target/debug/git.exe".to_string()),
    ];
    assert_eq!(judge.judge(&judge.app, &kept), JudgedOutputs::default());

    // Listings: those of a folder that cargo made are left out when they show only
    // outputs of cargo.
    let digest = |observation: &Observation| {
        let folder = root.join(observation.path());
        let outside = format!("{}{}", trace::ABS_PREFIX, folder.display());
        let on_disk = match observation {
            Observation::Searched { pattern, .. } => searched(&outside, pattern),
            _ => listed(&outside),
        };
        trace::digest(&on_disk, &DigestContext::new(root, &universe)).unwrap()
    };
    let kept = |observations: &[Observation]| -> BTreeSet<Observation> {
        let judged = judge.judge(&judge.app, observations);
        let all: BTreeSet<Observation> = observations.iter().cloned().collect();
        let inputs = judged.inputs(&all);
        let mut digests: BTreeMap<Observation, String> = inputs
            .filter(|it| all.contains(it))
            .map(|it| (it.clone(), digest(it)))
            .collect();
        judge.outputs.settle(&judged, &mut digests);
        // What the build script wrote is named too, as an output of cargo.
        let is_output = |digest: &String| digest == trace::OUTPUT;
        digests.retain(|it, digest| all.contains(it) || !is_output(digest));
        digests.into_keys().collect()
    };
    fs::create_dir_all(root.join("target/data")).unwrap();
    let of_cargo = [
        listed("target/debug"),
        listed("target/debug/build"),
        listed(out),
        searched("target", "git\"*"),
        searched("target/debug", "tool\"*"),
    ];
    let own = [listed("target"), listed("target/data")];
    assert_eq!(kept(&of_cargo), BTreeSet::new());
    assert_eq!(kept(&own), BTreeSet::from(own.clone()));
    write_file(root, "target/debug/tool.txt", "own data\n");
    let shown = BTreeSet::from([of_cargo[0].clone(), of_cargo[4].clone()]);
    assert_eq!(kept(&of_cargo), shown);

    // An opened output stays in the record, with a digest that always matches.
    let opened = [read(&tool)];
    let judged = judge.judge(&judge.app, &opened);
    let mut digests = BTreeMap::new();
    judge.outputs.settle(&judged, &mut digests);
    assert_eq!(
        digests.get(&opened[0]).map(String::as_str),
        Some(trace::OUTPUT)
    );
}

#[test]
fn a_project_without_a_rust_build_judges_nothing() {
    let tmp = TempDir::new().unwrap();
    let universe = FileUniverse::default();
    let normalizer = Normalizer::new(&TraceRoots::new(tmp.path()), &universe);
    let unit = make_unit("rust:app:test:starts", "test", "app", "starts");
    let seen = BTreeSet::from([read("target/debug/tool.exe"), listed("target")]);
    let python = Project {
        stack: Stack::Python,
        ..demo_project(Vec::new())
    };
    for project in [python, demo_project(vec![unit.clone()])] {
        let projects = [project];
        let outputs = CargoOutputs::new(tmp.path(), &projects, &universe, &[]);
        let judged = outputs.judge(&normalizer, &unit, &seen);
        assert_eq!(judged, JudgedOutputs::default());
    }
}
