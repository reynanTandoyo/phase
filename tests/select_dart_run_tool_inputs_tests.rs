//! What only the flutter tool looks at outside the tests is no input (T-451).

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::select::dart_run::without_tool_inputs;
use phase::select::trace::{ABS_PREFIX, Observation};
use std::collections::BTreeSet;
use std::path::Path;
use support1::*;
use support2::*;
use support3::*;

fn outside(path: &str) -> String {
    format!("{ABS_PREFIX}{path}")
}

fn searched(folder: String) -> Observation {
    Observation::Searched {
        folder,
        pattern: "*".to_string(),
    }
}

#[test]
fn local_properties_and_looks_at_home_and_above_go_and_the_rest_stays() {
    let gone = [
        Observation::Read("app/android/local.properties".to_string()),
        Observation::Absent("App/Android/Local.Properties".to_string()),
        Observation::Listed(outside("C:\\Users\\me")),
        Observation::Listed(outside("c:\\users")),
        Observation::Listed(outside("C:\\")),
        searched(outside("C:\\USERS\\ME")),
    ];
    let stays = [
        Observation::Read("android/local.properties".to_string()),
        Observation::Read("other/android/local.properties".to_string()),
        Observation::Read("app/pubspec.yaml".to_string()),
        Observation::Read(outside("C:\\Users\\me\\AppData\\Pub\\Cache\\a.dart")),
        Observation::Listed(outside("C:\\Users\\me\\AppData")),
        Observation::Listed(outside("C:\\Users\\mex")),
        Observation::Absent(outside("C:\\Users\\me")),
    ];
    let mut shared: BTreeSet<Observation> = gone.iter().chain(&stays).cloned().collect();
    without_tool_inputs(&mut shared, "app", Some(Path::new("C:\\Users\\Me")));
    assert_eq!(shared, stays.into_iter().collect());
}

#[test]
fn a_test_that_reads_local_properties_keeps_it_and_the_others_do_not() {
    let names = ["a", "b"];
    let project = FlutterProject::new(&names, "jobs = 4");
    write(project.root(), "android/local.properties", "sdk.dir=one\n");
    let mut state = project.state(&names);
    state
        .shared_reads
        .push("android/local.properties".to_string());
    state
        .runtime_reads
        .insert(test_file("a"), strings(&["android/local.properties"]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(calls_of(&tracer), ["a b"]);
    assert!(project.reads("a").contains("android/local.properties"));
    assert!(!project.reads("b").contains("android/local.properties"));

    write(project.root(), "android/local.properties", "sdk.dir=two\n");
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), [dart_id("a")], "{}", dry.human);
}
