//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use std::collections::{BTreeMap, BTreeSet};
use support1::*;
use support2::*;
use support3::*;

/// What a test file `name` read when its trace is exact.
fn own_reads(name: &str) -> BTreeSet<String> {
    BTreeSet::from([
        "lib/registrant.dart".to_string(),
        format!("lib/{name}.dart"),
        "pubspec.yaml".to_string(),
        test_file(name),
        format!("test/fixtures/{name}.json"),
    ])
}

#[test]
fn flutter_files_share_one_traced_call_and_each_has_its_own_record() {
    let names = ["a", "b", "c", "d", "e", "f"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(project.state(&names));
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(first.data["warning"].is_null(), "{}", first.data);
    assert_eq!(calls_of(&tracer), ["a b c d e f"]);
    let command = &tracer.calls()[0].command;
    assert!(
        command.starts_with("flutter test --reporter json test/a_test.dart "),
        "{command}"
    );
    assert_eq!(ids(&first, "results"), dart_ids(&names));
    for name in names {
        assert!(results_passed(&first, &dart_id(name)), "{name}");
        assert_eq!(project.reads(name), own_reads(name), "{name}");
    }
    // Every file has the path the tool writes: that is no clash.
    assert_eq!(project.serial(), Vec::<String>::new());

    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert!(ids(&dry, "selected").is_empty(), "{}", dry.human);

    // A fixture that one file reads selects only that file.
    write(project.root(), "test/fixtures/c.json", "{\"changed\": 1}\n");
    let second = project.run(&args(), &tracer, &untraced);
    assert_eq!(ids(&second, "results"), [dart_id("c")], "{}", second.human);
    // So does a source that only one file imports.
    write(project.root(), "lib/b.dart", "int value() => 2;\n");
    let third = project.run(&args(), &tracer, &untraced);
    assert_eq!(ids(&third, "results"), [dart_id("b")], "{}", third.human);
    assert_eq!(calls_of(&tracer), ["a b c d e f", "c", "b"]);

    // The compiler read a source that no file imports for all of them.
    write(
        project.root(),
        "lib/registrant.dart",
        "void register() {}\n\n",
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names));

    let audited = project.run(&audit(), &tracer, &untraced);
    assert!(audited.failed.is_none(), "{}", audited.human);
    assert_eq!(calls_of(&tracer)[3..], ["a b c d e f"]);
    assert!(untraced.calls().is_empty(), "{:?}", untraced.calls());
}

#[test]
fn a_dart_source_only_an_unselected_test_imports_does_not_count_for_the_call() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(project.state(&names));
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(calls_of(&tracer), ["a b c"]);

    // Edit a and b so only they run in the next shared call; c stays unselected.
    // With a warm build cache, the compiler also reads lib/c.dart (imported only
    // by c) as well as lib/registrant.dart (imported by nobody).
    write(project.root(), "lib/a.dart", "int value() => 2;\n");
    write(project.root(), "lib/b.dart", "int value() => 2;\n");
    let mut warm_state = project.state(&names);
    warm_state.shared_reads.push("lib/c.dart".to_string());
    let warm = FakeTracer::new(warm_state);

    let second = project.run(&args(), &warm, &untraced);
    assert!(second.failed.is_none(), "{}", second.human);
    assert_eq!(calls_of(&warm), ["a b"]);
    assert_eq!(project.reads("a"), own_reads("a"));
    assert_eq!(project.reads("b"), own_reads("b"));

    // Changing lib/c.dart selects only c, not a or b.
    write(project.root(), "lib/c.dart", "int value() => 2;\n");
    let dry = project.run(&dry_run(), &warm, &untraced);
    assert_eq!(ids(&dry, "selected"), [dart_id("c")], "{}", dry.human);
    assert_eq!(ids(&dry, "skipped"), dart_ids(&["a", "b"]), "{}", dry.human);

    // Changing lib/registrant.dart (in nobody's graph) still selects every file.
    write(
        project.root(),
        "lib/registrant.dart",
        "void register() {}\n\n",
    );
    let dry = project.run(&dry_run(), &warm, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
}

#[test]
fn a_failing_file_and_one_that_does_not_compile_do_not_touch_the_others() {
    let names = ["a", "b", "c", "d"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        failing: files_of(&["b", "c"]),
        without_process: files_of(&["c"]),
        ..project.state(&names)
    });
    let untraced = FakeUntraced::new(&["test/b_test.dart", "test/c_test.dart"]);

    let report = project.run(&args(), &tracer, &untraced);
    let failure = report.failed.as_deref().expect("the run failed");
    assert!(failure.starts_with("2 test unit(s) failed"), "{failure}");
    assert!(report.data["warning"].is_null(), "{}", report.data);
    // Only the two failed files run again: alone traced, then alone untraced.
    assert_eq!(calls_of(&tracer), ["a b c d", "b", "c"]);
    assert_eq!(untraced.calls().len(), 2, "{:?}", untraced.calls());
    for (name, passed) in names.into_iter().zip([true, false, false, true]) {
        assert_eq!(results_passed(&report, &dart_id(name)), passed, "{name}");
        assert_eq!(project.store().is_failed(&dart_id(name)), !passed, "{name}");
    }
    assert_eq!(project.reads("a"), own_reads("a"));
    assert_eq!(project.reads("d"), own_reads("d"));
    assert_eq!(project.serial(), Vec::<String>::new());

    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&["b", "c"]));
}

#[test]
fn a_file_that_fails_only_in_the_shared_call_is_marked_serial_and_then_runs_alone() {
    // One worker: the files of one call still run side by side.
    for jobs in ["jobs = 1", "jobs = 4"] {
        let names = ["a", "b", "c"];
        let project = FlutterProject::new(&names, jobs);
        let tracer = FakeTracer::new(FakeState {
            fail_when_shared: files_of(&["b"]),
            ..project.state(&names)
        });
        let untraced = FakeUntraced::new(&[]);

        let first = project.run(&args(), &tracer, &untraced);
        assert!(first.failed.is_none(), "{}", first.human);
        assert_eq!(calls_of(&tracer), ["a b c", "b"], "{jobs}");
        assert_eq!(project.serial(), ["b"], "{jobs}");
        assert_eq!(project.reads("b"), own_reads("b"));

        let second = project.run(&all_args(), &tracer, &untraced);
        assert!(second.failed.is_none(), "{}", second.human);
        assert_eq!(calls_of(&tracer)[2..], ["a c", "b"], "{jobs}");
        assert!(untraced.calls().is_empty(), "{:?}", untraced.calls());
    }
}

#[test]
fn a_shared_call_that_dies_records_nothing_and_its_files_run_one_by_one() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        dies_when_shared: true,
        failing: files_of(&["c"]),
        ..project.state(&names)
    });
    let untraced = FakeUntraced::new(&["test/c_test.dart"]);

    let report = project.run(&args(), &tracer, &untraced);
    assert_eq!(calls_of(&tracer), ["a b c", "a", "b", "c"]);
    assert!(results_passed(&report, &dart_id("a")));
    assert!(results_passed(&report, &dart_id("b")));
    assert!(!results_passed(&report, &dart_id("c")));
    assert_eq!(ids(&report, "results").len(), 3, "{}", report.data);
    // Nothing shows which file is to blame.
    assert_eq!(project.serial(), Vec::<String>::new());
}

#[test]
fn only_dart_sources_are_divided_when_the_trace_cannot_be_split() {
    let names = ["a", "b", "c"];
    let unusable = |state: FakeState| FakeState {
        split_error: Some("a tester hides its file".to_string()),
        ..state
    };
    let stray = |state: FakeState| FakeState {
        stray_file: Some("elsewhere/x_test.dart".to_string()),
        ..state
    };
    let cases: [(&str, &dyn Fn(FakeState) -> FakeState); 2] = [
        ("a tester hides its file", &unusable),
        ("which is not a file of the call", &stray),
    ];
    for (reason, change) in cases {
        let project = FlutterProject::new(&names, "jobs = 4");
        // a and b would clash, but without a split nobody knows who wrote it.
        let mut state = project.state(&names);
        state
            .written
            .insert(test_file("a"), strings(&["shared/state.txt"]));
        state
            .absent
            .insert(test_file("b"), strings(&["shared/state.txt"]));
        let tracer = FakeTracer::new(change(state));
        let untraced = FakeUntraced::new(&[]);

        let report = project.run(&args(), &tracer, &untraced);
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(calls_of(&tracer), ["a b c"]);
        let warning = report.data["warning"].as_str().expect("a warning");
        assert!(warning.contains(reason), "{warning}");
        assert!(warning.contains("divided by imports"), "{warning}");
        // Every data file, but not the Dart sources of the other tests.
        for name in names {
            let mut expected = own_reads(name);
            expected.extend(names.map(|other| format!("test/fixtures/{other}.json")));
            assert_eq!(project.reads(name), expected, "{name}");
        }
        assert_eq!(project.serial(), Vec::<String>::new());

        write(project.root(), "lib/b.dart", "int value() => 2;\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), [dart_id("b")], "{}", dry.human);
        write(project.root(), "lib/b.dart", "int value() => 1;\n");

        write(project.root(), "test/fixtures/c.json", "{\"changed\": 1}\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), dart_ids(&names));
    }
}

#[test]
fn a_dart_source_read_while_a_test_runs_counts_for_every_file_of_an_unsplit_call() {
    let names = ["a", "b", "c"];
    let unusable = |state: FakeState| FakeState {
        split_error: Some("a tester hides its file".to_string()),
        ..state
    };
    let stray = |state: FakeState| FakeState {
        stray_file: Some("elsewhere/x_test.dart".to_string()),
        ..state
    };
    let cases: [&dyn Fn(FakeState) -> FakeState; 2] = [&unusable, &stray];
    for change in cases {
        let project = FlutterProject::new(&names, "jobs = 4");
        // The test in a reads lib/b.dart as text and does not import it.
        let tracer = FakeTracer::new(change(FakeState {
            runtime_reads: BTreeMap::from([(test_file("a"), strings(&["lib/b.dart"]))]),
            ..project.state(&names)
        }));
        let untraced = FakeUntraced::new(&[]);

        let report = project.run(&args(), &tracer, &untraced);
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(calls_of(&tracer), ["a b c"]);
        let warning = report.data["warning"].as_str().expect("a warning");
        assert!(warning.contains("divided by imports"), "{warning}");

        write(project.root(), "lib/b.dart", "int value() => 2;\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
        write(project.root(), "lib/b.dart", "int value() => 1;\n");

        // lib/c.dart was only compiled.
        write(project.root(), "lib/c.dart", "int value() => 2;\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), [dart_id("c")], "{}", dry.human);
    }
}

#[test]
fn no_dart_source_is_left_out_when_the_test_programs_are_not_known() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        split_error: Some("this tracer cannot split".to_string()),
        testers_unknown: true,
        ..project.state(&names)
    });
    let untraced = FakeUntraced::new(&[]);

    let report = project.run(&args(), &tracer, &untraced);
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(calls_of(&tracer), ["a b c"]);
    let warning = report.data["warning"].as_str().expect("a warning");
    assert!(warning.contains("this tracer cannot split"), "{warning}");
    assert!(
        warning.ends_with("each file gets everything the call observed"),
        "{warning}"
    );
    let everything: BTreeSet<String> = names.iter().flat_map(|name| own_reads(name)).collect();
    for name in names {
        assert_eq!(project.reads(name), everything, "{name}");
    }

    write(project.root(), "lib/b.dart", "int value() => 2;\n");
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
}

#[test]
fn a_file_that_is_skipped_as_a_whole_has_no_process_and_the_call_is_still_split() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        without_process: files_of(&["c"]),
        ..project.state(&names)
    });

    let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(report.data["warning"].is_null(), "{}", report.data);
    assert_eq!(calls_of(&tracer), ["a b c"]);
    assert_eq!(project.reads("a"), own_reads("a"));
    assert_eq!(project.reads("b"), own_reads("b"));
    let mut without_fixture = own_reads("c");
    without_fixture.remove("test/fixtures/c.json");
    assert_eq!(project.reads("c"), without_fixture);
}

#[test]
fn files_that_clash_in_a_call_or_across_calls_are_marked_serial() {
    let names = ["a", "b", "c", "d"];
    let project = FlutterProject::new(&names, "jobs = 4");
    project.add_package("second/", &["x", "y"], FLUTTER_PUBSPEC);
    let state = |project: &FlutterProject| {
        let mut state = project.state(&names);
        // a and b clash in one call; c clashes with x of the other package.
        for (file, path) in [("a", "shared/one.txt"), ("c", "shared/two.txt")] {
            state.written.insert(test_file(file), strings(&[path]));
        }
        for (file, path) in [("b", "shared/one.txt"), ("x", "shared/two.txt")] {
            state.absent.insert(test_file(file), strings(&[path]));
        }
        state
    };
    let tracer = FakeTracer::new(state(&project));
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    let calls: BTreeSet<String> = calls_of(&tracer).into_iter().collect();
    assert_eq!(
        calls,
        BTreeSet::from(["a b c d".to_string(), "x y".to_string()])
    );
    assert_eq!(project.serial(), ["x", "a", "b", "c"]);

    // Alone, the compiler reads other sources (its cache holds those of every
    // test file). That is no reason to lift the mark.
    let mut warm = state(&project);
    warm.shared_reads
        .extend(strings(&["lib/b.dart", "lib/c.dart", "lib/d.dart"]));
    let warm = FakeTracer::new(warm);
    project.run(&all_args(), &warm, &untraced);
    let mut calls = calls_of(&warm);
    calls.sort();
    assert_eq!(calls, ["a", "b", "c", "d", "x", "y"]);
    assert_eq!(project.serial(), ["x", "a", "b", "c"]);

    // a no longer writes the file: its mark goes.
    let mut quiet = state(&project);
    quiet.written.remove(&test_file("a"));
    project.run(&all_args(), &FakeTracer::new(quiet), &untraced);
    assert_eq!(project.serial(), ["x", "b", "c"]);
}
