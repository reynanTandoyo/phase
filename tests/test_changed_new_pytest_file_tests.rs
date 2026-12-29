//! Tests of `phase test-changed` for a new pytest file with the pytest
//! plugin's folder listings (T-454, DEC-085 refined by GitHub #78 / DEC-098):
//! only tests that really list the folder (or fall back to the word rule) are
//! selected.

use phase::select::python::is_repo_compiled_code;

#[test]
fn compiled_code_rule_matches_only_repo_pyd_and_dll_outside_site_packages() {
    for path in [
        "ext.pyd",
        "src/native/_ext.pyd",
        "src/native/helper.dll",
        "native/HELPER.DLL",
        "native/MOD.PYD",
        "src/ü.pyd",
        "site-packages.pyd",
        "my-site-packages/ext.pyd",
    ] {
        assert!(is_repo_compiled_code(path), "{path}");
    }
    for path in [
        ".venv/Lib/site-packages/pkg/_fast.pyd",
        ".venv/Lib/Site-Packages/pkg/lib.dll",
        "site-packages/ext.pyd",
        "abs:C:\\Python312\\DLLs\\_ssl.pyd",
        "abs:C:\\Windows\\System32\\kernel32.dll",
        "abs:/usr/lib/ext.dll",
        "src/mod.py",
        "src/ext.pyd.bak",
        "",
    ] {
        assert!(!is_repo_compiled_code(path), "{path}");
    }
}

#[cfg(windows)]
#[path = "support/test_changed_1.rs"]
mod support1;
#[cfg(windows)]
#[path = "support/test_changed_2.rs"]
mod support2;
#[cfg(windows)]
#[path = "support/test_changed_3.rs"]
mod support3;

#[cfg(windows)]
mod traced {
    use super::support1::*;
    use super::support2::*;
    use super::support3::*;
    use phase::cmd::Report;
    use phase::error::PhaseError;
    use phase::runner::{RunOptions, RunOutcome};
    use phase::select::FileUniverse;
    use phase::select::python::WITHOUT_TESTS;
    use phase::select::trace::{self, DigestContext, Observation, SplitTrace, TraceLog, Tracer};
    use phase::select::trace_windows::parse_log_dir;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    const NEW: &str = "python:tests/test_new.py";
    const PLAIN: &str = "def test_it():\n    assert True\n";
    const UNUSED_GLOB_MODULE: &str =
        "import glob\n\n\ndef unused():\n    return glob.glob('*.py')\n";
    const USES_HELPER: &str =
        "from src import helper\n\n\ndef test_it():\n    assert callable(helper.unused)\n";

    /// What the pytest plugin wrote into `listings.txt` for one test file.
    #[derive(Clone)]
    enum PluginNote {
        /// No listings file is written (`read_listings` gives `None`).
        Missing,
        /// Exact bytes written to `listings.txt`.
        Raw(String),
        /// `ok` followed by these folders as JSON strings (joined under the
        /// repository root unless already absolute).
        Folders(Vec<String>),
    }

    type Lines<'l> = &'l [(&'l str, &'l [&'l str])];

    /// A tracer that writes Windows process logs (cmd -> pytest -> optional
    /// child) and, unless overridden, the plugin's `listings.txt`.
    #[derive(Clone)]
    struct PluginTracer(Arc<PluginState>);

    #[derive(Clone)]
    struct PluginState {
        root: PathBuf,
        default_note: PluginNote,
        notes: BTreeMap<String, PluginNote>,
        pytest: BTreeMap<String, Vec<String>>,
        program: BTreeMap<String, Vec<String>>,
    }

    impl PluginTracer {
        fn new(project: &PyProject) -> Self {
            Self(Arc::new(PluginState {
                root: project.repo.root().to_path_buf(),
                default_note: PluginNote::Folders(Vec::new()),
                notes: BTreeMap::new(),
                pytest: BTreeMap::new(),
                program: BTreeMap::new(),
            }))
        }

        fn with_default_note(mut self, note: PluginNote) -> Self {
            Arc::make_mut(&mut self.0).default_note = note;
            self
        }

        fn with_notes(mut self, notes: &[(&str, PluginNote)]) -> Self {
            let map = &mut Arc::make_mut(&mut self.0).notes;
            map.extend(notes.iter().map(|(f, n)| ((*f).to_string(), n.clone())));
            self
        }

        fn with_pytest(mut self, lines: Lines<'_>) -> Self {
            let map = &mut Arc::make_mut(&mut self.0).pytest;
            map.extend(lines.iter().map(|(f, e)| ((*f).to_string(), strings(e))));
            self
        }

        fn with_program(mut self, lines: Lines<'_>) -> Self {
            let map = &mut Arc::make_mut(&mut self.0).program;
            map.extend(lines.iter().map(|(f, e)| ((*f).to_string(), strings(e))));
            self
        }

        fn factory(&self) -> impl Fn() -> Box<dyn Tracer> + Sync + use<> {
            let tracer = self.clone();
            move || Box::new(tracer.clone()) as Box<dyn Tracer>
        }

        fn resolve(&self, path: &str) -> PathBuf {
            if path.is_empty() {
                self.0.root.clone()
            } else if Path::new(path).is_absolute() {
                PathBuf::from(path)
            } else {
                under(&self.0.root, path)
            }
        }

        fn absolute(&self, line: &str) -> String {
            let (kind, rest) = line.split_once(' ').expect("a kind and a path");
            let (path, pattern) = rest
                .split_once('|')
                .map_or((rest, String::new()), |(p, pat)| (p, format!("|{pat}")));
            format!("{kind} {}{pattern}\n", self.resolve(path).display())
        }

        fn write_logs(&self, file: &str, report: &str, log_dir: &Path) {
            let lines = |of: &BTreeMap<String, Vec<String>>| -> Option<String> {
                Some(of.get(file)?.iter().map(|l| self.absolute(l)).collect())
            };
            let mut cmd = "P 100@1 1 C:\\Windows\\System32\\cmd.exe\n".to_string();
            cmd.push_str(&self.absolute("S |python\"*"));
            cmd.push_str("C 110@2 ready C:\\Python\\python.exe\nE 100\n");

            let mut pytest = "P 110@2 100@1 C:\\Python\\python.exe\n".to_string();
            pytest.push_str(&self.absolute(&format!("O {file}")));
            let folders = file.match_indices('/').map(|(end, _)| &file[..end]);
            for folder in std::iter::once("").chain(folders) {
                pytest.push_str(&self.absolute(&format!("L {folder}")));
            }
            pytest.push_str(&lines(&self.0.pytest).unwrap_or_default());
            if let Some(lines) = lines(&self.0.program) {
                pytest.push_str("C 120@3 ready C:\\tools\\child.exe\n");
                let program = format!("P 120@3 110@2 C:\\tools\\child.exe\n{lines}E 120\n");
                fs::write(log_dir.join("120.log"), program).unwrap();
            }
            pytest.push_str(&format!("W {report}\nE 110\n"));
            fs::write(log_dir.join("100.log"), cmd).unwrap();
            fs::write(log_dir.join("110.log"), pytest).unwrap();
        }

        fn write_listings(&self, file: &str, options: &RunOptions, log_dir: &Path) {
            let note = self.0.notes.get(file).unwrap_or(&self.0.default_note);
            let text = match note {
                PluginNote::Missing => return,
                PluginNote::Raw(text) => text.clone(),
                PluginNote::Folders(folders) => {
                    let mut out = String::from("ok\n");
                    for folder in folders {
                        let abs = self.resolve(folder).to_string_lossy().into_owned();
                        out.push_str(&serde_json::to_string(&abs).unwrap());
                        out.push('\n');
                    }
                    out
                }
            };
            let path = options
                .env
                .iter()
                .find(|(key, _)| key == "PHASE_PYTEST_LISTINGS")
                .map(|(_, value)| PathBuf::from(value))
                .unwrap_or_else(|| log_dir.parent().expect("unit dir").join("listings.txt"));
            fs::write(path, text).unwrap();
        }
    }

    impl Tracer for PluginTracer {
        fn check(&self) -> Result<(), String> {
            Ok(())
        }

        fn run(
            &self,
            command: &str,
            options: &RunOptions,
            log_dir: &Path,
        ) -> Result<(RunOutcome, TraceLog), PhaseError> {
            let (outcome, split) = self.run_split(command, options, log_dir)?;
            Ok((outcome, split.whole()))
        }

        fn run_split(
            &self,
            command: &str,
            options: &RunOptions,
            log_dir: &Path,
        ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
            let files = FakeTracer::test_files(command);
            write_fake_report(command, &files, &|_| false);
            let report = command
                .split_whitespace()
                .map(unquote)
                .find_map(|arg| arg.strip_prefix("--junitxml=").map(str::to_string))
                .expect("a report");
            self.write_logs(&files[0], &report, log_dir);
            self.write_listings(&files[0], options, log_dir);
            let outcome = RunOutcome {
                exit_code: 0,
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: 10,
                cpu_ms: None,
                peak_memory_bytes: None,
                timed_out: false,
            };
            Ok((outcome, parse_log_dir(log_dir)?.split()))
        }
    }

    fn run_all(project: &PyProject, tracer: &PluginTracer) -> Report {
        let report = project
            .run_with(
                &all_args(),
                &tracer.factory(),
                &FakeUntraced::new(&[]).runner(),
            )
            .expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        report
    }

    fn selected(project: &PyProject, tracer: &PluginTracer) -> Vec<String> {
        let report = project.run(&dry_run(), &tracer.factory()).expect("dry run");
        ids(&report, "selected")
    }

    fn remove(project: &PyProject, path: &str) {
        fs::remove_file(under(project.root(), path)).expect("remove a file");
    }

    fn listed(folder: &str) -> Observation {
        Observation::Listed(folder.to_string())
    }

    fn setup_helper_a(root: &Path) {
        write(root, "src/helper.py", UNUSED_GLOB_MODULE);
        write(root, "tests/test_a.py", USES_HELPER);
    }

    #[test]
    fn a_module_with_glob_in_unused_code_does_not_select_the_test() {
        let project = PyProject::new(&["dyn"], None);
        let root = project.root();
        setup_helper_a(root);
        write(
            root,
            "tests/test_b.py",
            "import os\ndef unused(): return os.listdir('.')\ndef test_it(): assert True\n",
        );
        write(
            root,
            "tests/test_dyn.py",
            "import importlib\ndef unused(n): return importlib.import_module(n)\ndef test_it(): assert True\n",
        );

        let tracer =
            PluginTracer::new(&project).with_pytest(&[("tests/test_a.py", &["O src/helper.py"])]);
        run_all(&project, &tracer);
        assert!(selected(&project, &tracer).is_empty());

        let store = project.store();
        let digest = store
            .get(PY_A)
            .and_then(|r| r.trace.as_ref())
            .and_then(|t| t.observations.get(&listed("tests")))
            .expect("listed tests");
        assert!(digest.starts_with(WITHOUT_TESTS), "{digest}");

        write(root, "tests/test_new.py", PLAIN);
        assert_eq!(selected(&project, &tracer), [NEW]);
        let report = project.run(&args(), &tracer.factory()).expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(ids(&report, "selected"), [NEW]);
        assert!(selected(&project, &tracer).is_empty());
    }

    #[test]
    fn a_test_that_globs_the_folder_is_selected_without_regard_to_case() {
        let project = PyProject::new(&["root", "src"], None);
        let root = project.root();
        let mixed_tests = format!(
            "{}/TESTS",
            project.repo.root().to_string_lossy().replace('\\', "/")
        );
        let folders = |list: &[&str]| PluginNote::Folders(strings(list));
        let tracer = PluginTracer::new(&project).with_notes(&[
            ("tests/test_b.py", folders(&[&mixed_tests])),
            ("tests/test_root.py", folders(&[""])),
            ("tests/test_src.py", folders(&["src"])),
        ]);
        run_all(&project, &tracer);
        assert!(selected(&project, &tracer).is_empty());

        write(root, "tests/test_new.py", PLAIN);
        assert_eq!(selected(&project, &tracer), [PY_B, NEW]);

        remove(&project, "tests/test_new.py");
        write(root, "test_top.py", PLAIN);
        assert_eq!(
            selected(&project, &tracer),
            ["python:test_top.py", "python:tests/test_root.py"]
        );
    }

    #[test]
    fn a_child_process_that_lists_the_folder_selects_the_test() {
        let project = PyProject::new(&[], None);
        let root = project.root();
        setup_helper_a(root);

        let tracer = PluginTracer::new(&project)
            .with_pytest(&[("tests/test_a.py", &["O src/helper.py"])])
            .with_program(&[("tests/test_b.py", &["L tests"])]);
        run_all(&project, &tracer);
        assert!(selected(&project, &tracer).is_empty());

        write(root, "tests/test_new.py", PLAIN);
        assert_eq!(selected(&project, &tracer), [PY_B, NEW]);
    }

    #[test]
    fn without_the_listings_file_the_words_decide() {
        let project = PyProject::new(&["star"], None);
        let root = project.root();
        setup_helper_a(root);
        write(root, "tests/test_star.py", USES_HELPER);

        let tracer = PluginTracer::new(&project)
            .with_default_note(PluginNote::Missing)
            .with_notes(&[("tests/test_star.py", PluginNote::Raw("ok\n*\n".into()))])
            .with_pytest(&[
                ("tests/test_a.py", &["O src/helper.py"]),
                ("tests/test_star.py", &["O src/helper.py"]),
            ]);
        run_all(&project, &tracer);
        assert!(selected(&project, &tracer).is_empty());

        write(root, "tests/test_new.py", PLAIN);
        assert_eq!(
            selected(&project, &tracer),
            [PY_A, NEW, "python:tests/test_star.py"]
        );
    }

    #[test]
    fn a_repository_pyd_or_dll_makes_the_words_decide() {
        let project = PyProject::new(&["dll", "site"], None);
        let root = project.root();
        setup_helper_a(root);
        write(root, "src/native/_ext.pyd", "compiled");
        write(root, "native/helper.DLL", "compiled");
        write(root, ".venv/Lib/site-packages/pkg/_fast.pyd", "compiled");
        write(root, "tests/test_dll.py", USES_HELPER);
        write(root, "tests/test_site.py", USES_HELPER);

        let tracer = PluginTracer::new(&project).with_pytest(&[
            (
                "tests/test_a.py",
                &["O src/helper.py", "O src/native/_ext.pyd"],
            ),
            (
                "tests/test_dll.py",
                &["O src/helper.py", "O native/helper.DLL"],
            ),
            ("tests/test_b.py", &["O src/native/_ext.pyd"]),
            (
                "tests/test_site.py",
                &[
                    "O src/helper.py",
                    "O .venv/Lib/site-packages/pkg/_fast.pyd",
                    "O C:\\Python312\\DLLs\\_ssl.pyd",
                ],
            ),
        ]);
        run_all(&project, &tracer);
        assert!(selected(&project, &tracer).is_empty());

        write(root, "tests/test_new.py", PLAIN);
        assert_eq!(
            selected(&project, &tracer),
            [PY_A, "python:tests/test_dll.py", NEW]
        );
    }

    #[test]
    fn a_new_conftest_init_or_module_selects_all_and_named_test_counts() {
        let project = PyProject::new(&[], None);
        let root = project.root();
        setup_helper_a(root);
        write(
            root,
            "tests/test_b.py",
            "from src import helper\ntry:\n    import test_new\nexcept ImportError:\n    test_new = None\ndef test_it(): assert callable(helper.unused)\n",
        );

        let tracer = PluginTracer::new(&project).with_pytest(&[
            ("tests/test_a.py", &["O src/helper.py"]),
            ("tests/test_b.py", &["O src/helper.py"]),
        ]);
        run_all(&project, &tracer);
        assert!(selected(&project, &tracer).is_empty());

        write(root, "tests/test_other.py", PLAIN);
        assert_eq!(selected(&project, &tracer), ["python:tests/test_other.py"]);
        remove(&project, "tests/test_other.py");

        write(root, "tests/test_new.py", PLAIN);
        assert_eq!(selected(&project, &tracer), [PY_B, NEW]);
        remove(&project, "tests/test_new.py");

        for path in ["tests/conftest.py", "tests/__init__.py", "tests/helpers.py"] {
            write(root, path, "X = 1\n");
            assert_eq!(selected(&project, &tracer), [PY_A, PY_B], "{path}");
            remove(&project, path);
            assert!(selected(&project, &tracer).is_empty(), "{path}");
        }
    }

    #[test]
    fn an_older_record_without_without_tests_runs_once_more_on_the_next_new_file() {
        let project = PyProject::new(&[], None);
        let root = project.root();
        setup_helper_a(root);

        let tracer =
            PluginTracer::new(&project).with_pytest(&[("tests/test_a.py", &["O src/helper.py"])]);
        run_all(&project, &tracer);

        let mut store = project.store();
        let mut record = store.get(PY_A).expect("a record").clone();
        let traced = record.trace.as_mut().expect("a trace");
        let universe = FileUniverse::from_git(project.repo.root()).expect("universe");
        let context = DigestContext::new(project.repo.root(), &universe);
        let mut observations = BTreeMap::clone(&traced.observations);
        for folder in ["", "tests"] {
            let whole = trace::digest(&listed(folder), &context).expect("digest");
            let prev = observations.insert(listed(folder), whole).expect("listed");
            assert!(prev.starts_with(WITHOUT_TESTS), "{folder}: {prev}");
        }
        traced.observations = observations.into();
        store.record_pass(PY_A, record);
        store.save().expect("save");
        assert!(selected(&project, &tracer).is_empty());

        write(root, "tests/test_new.py", PLAIN);
        assert_eq!(selected(&project, &tracer), [PY_A, NEW]);
        let report = project.run(&args(), &tracer.factory()).expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(ids(&report, "selected"), [PY_A, NEW]);

        write(root, "tests/test_newer.py", PLAIN);
        assert_eq!(selected(&project, &tracer), ["python:tests/test_newer.py"]);
    }
}
