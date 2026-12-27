//! The runner, the variables and the library folders that `cargo test` gives a
//! test program, when phase starts the program itself (T-388).

#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{Artifact, CargoSettings, RustBuild, library_dirs, linked_paths};
use phase::select::{FileUniverse, TestUnit};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use support::*;
use tempfile::TempDir;

const TRIPLE: &str = "x86_64-demo-none";

fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(ToString::to_string).collect()
}

fn runner(cwd: &Path, options: &[&str], variable: Option<&str>) -> Vec<String> {
    CargoSettings::read(cwd, &args(options))
        .runner(TRIPLE, variable)
        .expect("a known runner")
}

/// The `[env]` variables, when only `SET` is set already.
fn env(cwd: &Path, options: &[&str]) -> BTreeMap<String, String> {
    CargoSettings::read(cwd, &args(options))
        .env(|name| name == OsStr::new("SET"))
        .into_iter()
        .map(|(name, value)| (name.into_string().unwrap(), value.into_string().unwrap()))
        .collect()
}

fn write_runner(root: &Path, file: &str, value: &str) {
    write_file(
        root,
        file,
        &format!("[target.{TRIPLE}]\nrunner = {value}\n"),
    );
}

fn build(root: &Path, units: &[&TestUnit]) -> RustBuild {
    let project = demo_project(units.iter().map(|unit| (*unit).clone()).collect());
    RustBuild::build(
        root,
        &project,
        units,
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap()
}

/// Runs the traced command of `unit` without a tracer.
fn passes(build: &RustBuild, unit: &TestUnit) {
    let command = build.unit_command(unit).expect("command");
    let options = command.env.iter().fold(
        phase::runner::RunOptions::new()
            .cwd(&command.cwd)
            .echo(Echo::Silent),
        |options, (name, value)| options.env(name, value),
    );
    let outcome = phase::runner::run_shell(&command.command, &options).unwrap();
    assert!(outcome.success(), "{}: {outcome:?}", command.command);
}

#[test]
fn the_runner_of_the_nearest_place_wins() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cwd = root.join("a/b");
    std::fs::create_dir_all(&cwd).unwrap();

    write_runner(root, ".cargo/config.toml", "\"far --one  two\"");
    assert_eq!(runner(&cwd, &[], None), ["far", "--one", "two"]);

    // Lists of two files are not joined.
    write_runner(root, "a/.cargo/config.toml", "[\"near\", \"with space\"]");
    assert_eq!(runner(&cwd, &[], None), ["near", "with space"]);
    // Cargo prefers the file without an extension.
    write_runner(root, "a/.cargo/config", "\"old-name\"");
    assert_eq!(runner(&cwd, &[], None), ["old-name"]);

    assert_eq!(runner(&cwd, &[], Some("var -x")), ["var", "-x"]);

    let first = format!("target.{TRIPLE}.runner='first'");
    let second = format!("--config=target.{TRIPLE}.runner=['second', 's']");
    let options = ["--config", first.as_str(), second.as_str()];
    // `--config` wins over the variable too, and the last one over the others.
    assert_eq!(runner(&cwd, &options, Some("var")), ["second", "s"]);
    write_runner(&cwd, "extra.toml", "\"from-file\"");
    let options = [second.as_str(), "--config", "extra.toml"];
    assert_eq!(runner(&cwd, &options, Some("var")), ["from-file"]);
}

#[test]
fn a_file_wins_over_the_files_it_includes() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_runner(root, ".cargo/one.toml", "\"one\"");
    write_runner(root, ".cargo/two.toml", "\"two\"");
    let include = "include = [\"one.toml\", { path = \"two.toml\" }, { path = \"no.toml\", optional = true }]\n";
    write_file(root, ".cargo/config.toml", include);
    assert_eq!(runner(root, &[], None), ["two"]);
    let own = format!("{include}[target.{TRIPLE}]\nrunner = \"own\"\n");
    write_file(root, ".cargo/config.toml", &own);
    assert_eq!(runner(root, &[], None), ["own"]);
}

#[test]
fn a_relative_runner_starts_at_the_folder_that_holds_the_cargo_folder() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cwd = root.join("a");
    write_runner(root, ".cargo/config.toml", "[\"tools/run\", \"tools/arg\"]");
    let expected = |base: &Path| base.join("tools/run").to_string_lossy().into_owned();
    std::fs::create_dir_all(&cwd).unwrap();
    assert_eq!(
        runner(&cwd, &[], None),
        [expected(root), "tools/arg".to_string()]
    );
    // From a variable or an option, it is relative to the working folder.
    assert_eq!(runner(&cwd, &[], Some("tools/run")), [expected(&cwd)]);
    let option = format!("--config=target.{TRIPLE}.runner='tools/run'");
    assert_eq!(runner(&cwd, &[&option], None), [expected(&cwd)]);
}

#[test]
fn a_runner_under_a_cfg_key_is_not_known() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = "[target.'cfg(all())']\nrunner = \"maybe\"\n";
    write_file(root, ".cargo/config.toml", cfg);
    let settings = CargoSettings::read(root, &[]);
    let why = settings.runner(TRIPLE, None).unwrap_err();
    assert!(why.contains("cfg(all())"), "{why}");
    // The one of the target itself wins in cargo.
    assert_eq!(settings.runner(TRIPLE, Some("var")).unwrap(), ["var"]);

    // Other settings under such a key do not matter.
    let cfg = "[target.'cfg(all())']\nrustflags = []\n";
    write_file(root, ".cargo/config.toml", cfg);
    assert!(runner(root, &[], None).is_empty());

    write_file(root, ".cargo/config.toml", "not TOML");
    let broken = CargoSettings::read(root, &[]).runner(TRIPLE, None);
    assert!(broken.unwrap_err().contains("could not be read"));
}

#[test]
fn the_target_comes_from_the_option_the_variable_or_the_files() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let targets = |options: &[&str], variable| {
        let options = args(options);
        CargoSettings::read(root, &options).targets(&options, variable)
    };
    assert!(targets(&[], None).is_empty());
    write_file(
        root,
        ".cargo/config.toml",
        "[build]\ntarget = [\"a\", \"b\"]\n",
    );
    assert_eq!(targets(&[], None), ["a", "b"]);
    assert_eq!(targets(&[], Some("c")), ["c"]);
    assert_eq!(targets(&["--config=build.target='d'"], Some("c")), ["d"]);
    assert_eq!(targets(&["--target", "e"], Some("c")), ["e"]);
}

#[test]
fn the_env_table_gives_plain_forced_and_relative_values() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cwd = root.join("a");
    write_file(
        root,
        ".cargo/config.toml",
        "[env]\nPLAIN = \"far\"\nSET = { value = \"forced\", force = true }\nFOLDER = { value = \"data/x\", relative = true }\nOTHER = { value = \"data/x\" }\n",
    );
    write_file(
        root,
        "a/.cargo/config.toml",
        "[env]\nPLAIN = \"near\"\nMORE = \"1\"\n",
    );
    let folder = root.join("data/x").to_string_lossy().into_owned();
    let expected = [
        ("FOLDER", folder.as_str()),
        ("MORE", "1"),
        ("OTHER", "data/x"),
        ("PLAIN", "near"),
        ("SET", "forced"),
    ];
    let expected = expected.map(|(name, value)| (name.to_string(), value.to_string()));
    assert_eq!(env(&cwd, &[]), BTreeMap::from(expected));

    // A variable that is set already wins without `force`.
    write_file(
        root,
        ".cargo/config.toml",
        "[env]\nSET = \"x\"\nNEW = { value = \"y\", force = false }\n",
    );
    let vars = env(root, &["--config=env.PLAIN='option'"]);
    let expected = [("NEW", "y"), ("PLAIN", "option")];
    let expected = expected.map(|(name, value)| (name.to_string(), value.to_string()));
    assert_eq!(vars, BTreeMap::from(expected));
}

#[test]
fn library_folders_come_in_the_order_of_cargo() {
    let test = |executable: PathBuf| Artifact {
        package_id: "path+file:///w#demo@0.1.0".to_string(),
        manifest_path: PathBuf::from("Cargo.toml"),
        kinds: vec!["test".to_string()],
        name: "uses".to_string(),
        test: true,
        filenames: vec![executable.clone()],
        executable: Some(executable),
    };
    let profile = std::env::temp_dir().join("w/target/debug");
    let native = profile.join("build/sys-1/out/lib");
    let message = serde_json::json!({
        "reason": "build-script-executed",
        "linked_paths": [
            format!("native={}", native.display()),
            std::env::temp_dir().join("elsewhere"),
        ],
    });
    let linked = linked_paths(&format!("Compiling\n{message}\n"));
    assert_eq!(linked.len(), 2);
    assert!(linked.contains(&native), "{linked:?}");

    let old = test(profile.join("deps/uses-1"));
    assert_eq!(
        library_dirs(&[old], &linked),
        [native.clone(), profile.clone(), profile.join("deps")]
    );
    // Since cargo 1.100, with a dynamic library.
    let new = test(profile.join("build/demo/12ab/out/uses-12ab"));
    let mut library = test(profile.join("build/plug/34cd/out/plug.dll"));
    library.kinds = vec!["dylib".to_string()];
    library.test = false;
    assert_eq!(
        library_dirs(&[new.clone(), library.clone()], &linked),
        [
            native.clone(),
            profile.clone(),
            profile.join("build/plug/34cd/out")
        ]
    );
    // Cargo does not add the folder of a library that no crate links to.
    library.kinds = vec!["cdylib".to_string()];
    assert_eq!(
        library_dirs(&[new, library], &linked),
        [native, profile.clone()]
    );
    assert!(library_dirs(&[], &BTreeSet::new()).is_empty());
}

/// A package whose tests in the lib and in `tests/` hold `body`.
fn write_demo(root: &Path, body: &str) -> [TestUnit; 2] {
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let test = format!("#[test]\nfn started_as_by_cargo() {{\n{body}\n}}\n");
    write_file(
        root,
        "src/lib.rs",
        &format!("#[cfg(test)]\nmod tests {{\n{test}}}\n"),
    );
    write_file(root, "tests/uses.rs", &test);
    [
        make_unit("rust:demo:lib:tests", "lib", "demo", "tests"),
        make_unit("rust:demo:test:uses", "test", "demo", "uses"),
    ]
}

/// Checks that `units` pass under cargo and as phase starts them.
fn pass_both_ways(root: &Path, units: &[TestUnit; 2]) {
    let cargo = std::process::Command::new("cargo")
        .args(["test", "--lib", "--tests"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(cargo.status.success(), "{cargo:?}");
    let build = build(root, &[&units[0], &units[1]]);
    assert_eq!(build.unknown_runner(), None);
    // The tests of the lib were listed.
    assert_eq!(build.lib_findings(&[&units[0]]).unmatched, [""; 0]);
    for unit in units {
        passes(&build, unit);
    }
}

#[test]
fn a_test_program_gets_the_variables_of_the_env_table() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let units = write_demo(
        root,
        r#"    let var = |name: &str| std::env::var(name).unwrap();
    assert_eq!(var("DEMO_PLAIN"), "a b");
    assert!(std::path::Path::new(&var("DEMO_FOLDER")).join("here.txt").is_file());
    // Cargo's own variables stay.
    assert_eq!(var("CARGO_PKG_NAME"), "demo");"#,
    );
    write_file(root, "data/here.txt", "");
    write_file(
        root,
        ".cargo/config.toml",
        "[env]\nDEMO_PLAIN = \"a b\"\nDEMO_FOLDER = { value = \"data\", relative = true }\nCARGO_PKG_NAME = { value = \"wrong\", force = true }\n",
    );
    pass_both_ways(root, &units);
}

#[cfg(windows)]
#[test]
fn a_test_program_starts_through_the_runner() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let units = write_demo(
        root,
        "    assert_eq!(std::env::var(\"DEMO_RUNNER\").unwrap(), \"marked\");",
    );
    // The program of the test comes after the argument of the runner.
    write_file(
        root,
        "tools/run.cmd",
        "@set DEMO_RUNNER=%~1\r\n@%2 %3 %4 %5 %6 %7\r\n",
    );
    let host = std::process::Command::new("rustc")
        .arg("-vV")
        .output()
        .unwrap();
    let host = String::from_utf8(host.stdout).unwrap();
    let host = host
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .unwrap();
    write_file(
        root,
        ".cargo/config.toml",
        &format!("[target.{host}]\nrunner = [\"tools/run.cmd\", \"marked\"]\n"),
    );
    pass_both_ways(root, &units);
}

#[test]
fn units_run_through_cargo_when_the_runner_is_not_known() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let units = write_demo(root, "");
    write_file(
        root,
        ".cargo/config.toml",
        "[target.'cfg(all())']\nrunner = \"maybe\"\n",
    );
    let build = build(root, &[&units[0], &units[1]]);
    assert!(build.unknown_runner().unwrap().contains("cfg(all())"));
    for unit in &units {
        assert_eq!(build.failed(unit), None);
        assert_eq!(build.unit_command(unit), None);
    }
}

#[cfg(windows)]
#[test]
fn a_test_program_finds_the_dll_of_a_workspace_library() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let units = write_demo(
        root,
        r#"    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(name: *const u8) -> *mut std::ffi::c_void;
    }
    let library = unsafe { LoadLibraryA(b"plug.dll\0".as_ptr()) };
    assert!(!library.is_null(), "{:?}", std::env::var("PATH"));"#,
    );
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nplug = { path = \"plug\" }\n\n[workspace]\nmembers = [\"plug\"]\n",
    );
    write_file(
        root,
        "plug/Cargo.toml",
        "[package]\nname = \"plug\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"dylib\"]\n",
    );
    write_file(
        root,
        "plug/src/lib.rs",
        "#[no_mangle]\npub extern \"C\" fn plug_two() -> i32 { 2 }\n",
    );
    pass_both_ways(root, &units);
}
