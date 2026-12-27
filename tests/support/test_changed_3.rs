//! Shared helpers of the `test_changed_*` tests.

#![allow(dead_code)]

use super::support1::*;
use super::support2::*;
use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::{run_with_runners, run_with_tracer};
use phase::cmd::{Ctx, Report};
use phase::git::Repo;
use phase::select::store::{ClashKind, PassRecord, PassStore, SerialCause, TracedPass};
use phase::select::trace::Observation;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

impl ListProject {
    pub fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let tools = TempDir::new().expect("tools dir");
        let root = dir.path();
        new_repo(
            root,
            &[
                ("user.email", "test@example.com"),
                ("user.name", "Test User"),
            ],
        );
        write(
            root,
            "package.json",
            r#"{"name":"demo","devDependencies":{"vitest":"^2.0.0"}}"#,
        );
        write(
            root,
            "vitest.config.js",
            "export default { test: { include: ['src/**/*.test.js', 'checks/**/*.js'] } };\n",
        );
        write(root, "src/a.js", "export const a = 1;\n");
        write(root, "src/a.test.js", "import { a } from './a.js';\n");
        write(root, "checks/a.js", "import { a } from '../src/a.js';\n");

        let file = |name: &str| tools.path().join(name).to_string_lossy().into_owned();
        let (calls, fail, list) = (file("calls.txt"), file("fail"), file("list.json"));
        let (script, text, start) = if cfg!(windows) {
            let text = format!(
                "@echo off\r\necho %*>> \"{calls}\"\r\nif exist \"{fail}\" goto fail\r\ntype \"{list}\"\r\nexit /b 0\r\n:fail\r\necho CACError: Unknown option --filesOnly 1>&2\r\nexit /b 1\r\n"
            );
            ("vitest.cmd", text, "")
        } else {
            let text = format!(
                "echo \"$*\" >> '{calls}'\nif [ -e '{fail}' ]; then\n  echo 'CACError: Unknown option --filesOnly' >&2\n  exit 1\nfi\ncat '{list}'\n"
            );
            ("vitest.sh", text, "sh ")
        };
        write(tools.path(), script, &text);
        let runner = format!("{start}\"{}\"", file(script));
        write(
            root,
            "phase.toml",
            &format!("live_check_cmd = \"true\"\n\n[test_select]\njs_runner = {runner:?}\n"),
        );
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(root).expect("discover repo");
        let project = Self { dir, tools, repo };
        project.lists(&["src/a.test.js", "checks/a.js"]);
        project
    }

    pub fn write(&self, rel: &str, content: &str) {
        write(self.dir.path(), rel, content);
    }

    /// The runner answers with these files from now on.
    pub fn lists(&self, files: &[&str]) {
        let entries: Vec<serde_json::Value> = files
            .iter()
            .map(|file| json!({ "file": under(self.repo.root(), file).to_string_lossy() }))
            .collect();
        write(self.tools.path(), "list.json", &json!(entries).to_string());
        let _ = fs::remove_file(self.tools.path().join("fail"));
    }

    /// The runner cannot list its test files from now on.
    pub fn cannot_list(&self) {
        write(self.tools.path(), "fail", "");
    }

    /// How many times the runner was asked.
    pub fn asked(&self) -> usize {
        let calls = fs::read_to_string(self.tools.path().join("calls.txt")).unwrap_or_default();
        for call in calls.lines() {
            assert_eq!(call.trim(), "list --filesOnly --json");
        }
        calls.lines().count()
    }

    pub fn run(&self, args: &TestChangedArgs) -> Report {
        let ctx = Ctx {
            json: true,
            dir: self.dir.path().to_path_buf(),
            quiet: true,
        };
        let tracer = FakeTracer::new(FakeState {
            root: self.repo.root().to_path_buf(),
            ..FakeState::default()
        });
        let report = run_with_tracer(args, &ctx, &tracer.factory()).expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        report
    }

    /// The ids of every unit that a dry run knows, sorted.
    pub fn units(&self) -> Vec<String> {
        let report = self.run(&dry_run());
        let mut units = ids(&report, "selected");
        units.extend(ids(&report, "skipped"));
        units.sort();
        units
    }
}

// ---------------------------------------------------------------- explain

/// The `(unit id, why)` pairs of the `index`-th explained path.
pub fn explained(report: &Report, index: usize) -> Vec<(String, String)> {
    report.data["explain"][index]["units"]
        .as_array()
        .unwrap_or_else(|| panic!("no units: {}", report.data))
        .iter()
        .map(|unit| {
            (
                unit["id"].as_str().expect("id").to_string(),
                unit["why"].as_str().expect("why").to_string(),
            )
        })
        .collect()
}

pub fn pair(id: &str, why: &str) -> (String, String) {
    (id.to_string(), why.to_string())
}

/// Records a pass of unit `id` that carries `trace` (`None`: an untraced pass).
pub fn record_pass(project: &Project, id: &str, trace: Option<TracedPass>) {
    let mut store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    store.record_pass(
        id,
        PassRecord {
            digest: "digest".to_string(),
            toolchain: String::new(),
            inputs: BTreeMap::new(),
            trace,
            at: "2026-01-01T00:00:00Z".to_string(),
            sha: "0123456789abcdef".to_string(),
        },
    );
    store.save().expect("save store");
}

// ---------------------------------------------------------------- audit

pub fn audit() -> TestChangedArgs {
    TestChangedArgs {
        audit: true,
        ..TestChangedArgs::default()
    }
}

// ------------------------------------ clash detection & retry ladder (T-216)

pub fn all_args() -> TestChangedArgs {
    TestChangedArgs {
        all: true,
        ..TestChangedArgs::default()
    }
}

pub fn wrote(path: &str) -> SerialCause {
    SerialCause::Clash {
        path: path.to_string(),
        kind: ClashKind::Wrote,
    }
}

// ----------------------------- shared Flutter calls (T-329, DEC-078)

pub const FLUTTER_PUBSPEC: &str = "dependencies:\n  flutter:\n    sdk: flutter\n";

/// A temporary git repository with a Flutter package in its root. Each test
/// file `test/<name>_test.dart` imports `lib/<name>.dart` and reads
/// `test/fixtures/<name>.json`. No file imports `lib/registrant.dart`, which
/// the compiler reads in every call.
pub struct FlutterProject {
    pub dir: TempDir,
    pub repo: Repo,
}

impl FlutterProject {
    /// `select` is the content of `[test_select]`.
    pub fn new(names: &[&str], select: &str) -> Self {
        Self::with_pubspec(names, select, FLUTTER_PUBSPEC)
    }

    pub fn with_pubspec(names: &[&str], select: &str, dependencies: &str) -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        new_repo(
            root,
            &[
                ("user.email", "test@example.com"),
                ("user.name", "Test User"),
            ],
        );
        write(
            root,
            "phase.toml",
            &format!("live_check_cmd = \"true\"\n\n[test_select]\n{select}\n"),
        );
        write(root, "lib/registrant.dart", "void register() {}\n");
        let project = Self {
            repo: Repo::discover(root).expect("discover repo"),
            dir,
        };
        project.add_package("", names, dependencies);
        project
    }

    /// Commits a package in folder `folder` (empty or ending with `/`).
    pub fn add_package(&self, folder: &str, names: &[&str], dependencies: &str) {
        let root = self.root();
        write(
            root,
            &format!("{folder}pubspec.yaml"),
            &format!("name: demo\n{dependencies}"),
        );
        for name in names {
            write(
                root,
                &format!("{folder}lib/{name}.dart"),
                "int value() => 1;\n",
            );
            write(
                root,
                &format!("{folder}test/{name}_test.dart"),
                &format!("import 'package:demo/{name}.dart';\n\nvoid main() {{}}\n"),
            );
            write(root, &format!("{folder}test/fixtures/{name}.json"), "{}\n");
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "add a package"]);
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    /// What the runs of the test files `names` in the root package observe.
    pub fn state(&self, names: &[&str]) -> FakeState {
        FakeState {
            root: self.repo.root().to_path_buf(),
            reads: names
                .iter()
                .map(|name| {
                    let reads = [
                        format!("lib/{name}.dart"),
                        format!("test/fixtures/{name}.json"),
                    ];
                    (test_file(name), reads.to_vec())
                })
                .collect(),
            shared_reads: strings(&["pubspec.yaml", "lib/registrant.dart"]),
            shared_written: strings(&["build/unit_test_assets/manifest.json"]),
            ..FakeState::default()
        }
    }

    pub fn run(
        &self,
        args: &TestChangedArgs,
        tracer: &FakeTracer,
        untraced: &FakeUntraced,
    ) -> Report {
        let ctx = Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        };
        run_with_runners(args, &ctx, &tracer.factory(), &untraced.runner()).expect("run")
    }

    pub fn store(&self) -> PassStore {
        PassStore::load(&self.repo.phase_dir()).expect("load store")
    }

    /// The repository files the last pass of `name` read.
    pub fn reads(&self, name: &str) -> BTreeSet<String> {
        let store = self.store();
        let record = store
            .get(&dart_id(name))
            .unwrap_or_else(|| panic!("{name} has no pass record"));
        let traced = record.trace.as_ref().expect("a traced pass");
        assert_eq!(traced.untraceable, None, "{name}");
        traced
            .observations
            .keys()
            .filter_map(|observation| match observation {
                Observation::Read(path) => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    /// The names of the test files marked serial.
    pub fn serial(&self) -> Vec<String> {
        let store = self.store();
        let serial = store.serial().iter();
        serial
            .map(|id| {
                let file = id.rsplit('/').next().unwrap_or(id);
                file.trim_end_matches("_test.dart").to_string()
            })
            .collect()
    }
}

pub fn test_file(name: &str) -> String {
    format!("test/{name}_test.dart")
}

pub fn dart_id(name: &str) -> String {
    format!("dart:{}", test_file(name))
}

pub fn dart_ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| dart_id(name)).collect()
}

pub fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}

pub fn files_of(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| test_file(name)).collect()
}

/// The names of the test files of each traced call, in the order of the calls.
pub fn calls_of(tracer: &FakeTracer) -> Vec<String> {
    tracer
        .calls()
        .iter()
        .map(|call| {
            FakeTracer::test_files(&call.command)
                .iter()
                .map(|file| {
                    file.trim_start_matches("test/")
                        .trim_end_matches("_test.dart")
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// Compiles minimal `todo` and `dossier` binaries into `tools_dir` so
/// `CARGO_BIN_EXE_phase` passes prerequisite checks without relying on global
/// installations.
pub fn install_fake_prereqs(tools_dir: &Path) {
    let source = tools_dir.join("fake_tool.rs");
    fs::write(
        &source,
        r#"fn main() { println!("{{\"ok\": true, \"data\": {{\"running_version\": \"99.0.0\"}}}}"); }"#,
    )
    .expect("write fake tool");
    let suffix = std::env::consts::EXE_SUFFIX;
    let todo = tools_dir.join(format!("todo{suffix}"));
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&todo)
        .arg(&source)
        .output()
        .expect("run rustc for fake prereq");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::copy(&todo, tools_dir.join(format!("dossier{suffix}"))).expect("copy fake dossier");
}

/// Representative session variables covering every group in
/// `SESSION_ENV_RULES`.
pub const SESSION_GROUP_SAMPLES: [(&str, &str, &str); 34] = [
    ("CLAUDE_CODE_SESSION_ID", "claude-a", "claude-b"),
    ("CLAUDECODE", "1", "2"),
    ("AI_AGENT", "claude", "antigravity"),
    ("ORCA_AGENT_SESSION_ID", "orca-a", "orca-b"),
    ("ANTIGRAVITY_SESSION_ID", "ag-a", "ag-b"),
    ("GEMINI_CLI_SESSION_ID", "gem-a", "gem-b"),
    ("CODEX_SESSION_ID", "codex-a", "codex-b"),
    ("TODO_AGENT", "agent-a", "agent-b"),
    ("TODO_SESSION", "ts-a", "ts-b"),
    ("DOSSIER_AGENT", "dos-a", "dos-b"),
    ("SHLVL", "7", "9"),
    ("PWD", "/fake/pwd/a", "/fake/pwd/b"),
    ("OLDPWD", "/fake/oldpwd/a", "/fake/oldpwd/b"),
    ("_", "/fake/cmd/a", "/fake/cmd/b"),
    ("EFC_99999", "efc-a", "efc-b"),
    ("CHROME_CRASHPAD_PIPE_NAME", "pipe-a", "pipe-b"),
    ("WT_SESSION", "wt-a", "wt-b"),
    ("WT_PROFILE_ID", "prof-a", "prof-b"),
    ("TERM_SESSION_ID", "term-a", "term-b"),
    ("VSCODE_IPC_HOOK_CLI", "vs-a", "vs-b"),
    ("SESSIONNAME", "sess-a", "sess-b"),
    ("FPS_BROWSER_APP_PROFILE_STRING", "fps-a", "fps-b"),
    ("SHELL", "shell-a", "shell-b"),
    ("EXEPATH", "exe-a", "exe-b"),
    ("MSYSTEM", "MINGW64", "MSYS"),
    ("PLINK_PROTOCOL", "ssh", "telnet"),
    ("TERM", "xterm", "dumb"),
    ("COLORTERM", "truecolor", "24bit"),
    ("GIT_ASKPASS", "ask-a", "ask-b"),
    ("SSH_ASKPASS", "ssh-a", "ssh-b"),
    ("GCM_INTERACTIVE", "never", "auto"),
    ("GIT_TERMINAL_PROMPT", "0", "1"),
    ("POWERSHELL_DISTRIBUTION_CHANNEL", "ps-a", "ps-b"),
    ("!EXITCODE", "00000000", "00000001"),
];

pub fn path_with_prefix(dir: &Path) -> std::ffi::OsString {
    let mut paths = vec![dir.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(paths).expect("join PATH")
}

// ------------------ a command that cannot be started (GitHub #66, T-395)

pub const PY_C: &str = "python:tests/test_c.py";

/// `units` with one reason for all of them.
pub fn each(units: &[String], reason: &str) -> BTreeMap<String, String> {
    let units = units.iter().cloned();
    units.map(|id| (id, reason.to_string())).collect()
}
