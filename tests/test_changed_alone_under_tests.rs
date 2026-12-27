//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::Ctx;
use phase::cmd::test_changed::run_with_tracer;
use phase::git::Repo;
use phase::select::store::PassStore;
use phase::select::trace::Observation;
use std::collections::BTreeMap;
use support1::*;
use tempfile::TempDir;

#[test]
fn js_units_run_alone_under_the_tracer() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    write(
        root,
        "package.json",
        r#"{"name":"demo","devDependencies":{"vitest":"^2.0.0"}}"#,
    );
    write(root, "src/a.js", "export const a = 1;\n");
    write(root, "src/a.test.js", "import { a } from './a.js';\n");
    write(root, "src/b.test.js", "export {};\n");
    // Asked for its test files, this runner prints an empty list.
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\njs_runner = \"echo [] vitest\"\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);
    let repo = Repo::discover(root).expect("discover repo");
    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let tracer = FakeTracer::new(FakeState {
        root: repo.root().to_path_buf(),
        reads: BTreeMap::from([("src/a.test.js".to_string(), vec!["src/a.js".to_string()])]),
        ..FakeState::default()
    });

    let first = run_with_tracer(&args(), &ctx, &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    let selected = ids(&first, "selected");
    assert_eq!(selected.len(), 2, "{selected:?}");
    assert!(
        selected.iter().all(|id| id.starts_with("js:")),
        "{selected:?}"
    );
    let calls = tracer.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    for call in &calls {
        assert_eq!(
            FakeTracer::test_files(&call.command).len(),
            1,
            "{}",
            call.command
        );
        assert!(call.command.contains(" run "), "{}", call.command);
        assert!(call.command.contains("--reporter=json"), "{}", call.command);
        assert!(call.command.contains("--outputFile="), "{}", call.command);
    }
    for id in &selected {
        assert!(results_passed(&first, id), "{id}");
    }
    let store = PassStore::load(&repo.phase_dir()).expect("load store");
    let a_id = selected
        .iter()
        .find(|id| id.contains("a.test.js"))
        .expect("the a unit");
    let traced = store
        .get(a_id)
        .and_then(|record| record.trace.clone())
        .expect("a traced pass");
    assert_eq!(traced.untraceable, None);
    assert!(
        traced
            .observations
            .contains_key(&Observation::Read("src/a.js".to_string())),
        "{:?}",
        traced.observations
    );

    let second = run_with_tracer(&args(), &ctx, &tracer.factory()).expect("second run");
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(tracer.calls().len(), 2);
}
