//! Tests of the rule that a cycle runs its tests through `phase test-changed`

#[path = "support/test_rule.rs"]
mod support;

use phase::accepted;
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{CycleState, PhaseKind, TestRule};
use serde_json::json;
use support::*;

// ---------------------------------------------------------------- phase start

#[test]
fn start_refuses_a_whole_suite_test_cmd_and_changes_nothing() {
    let fx = Fixture::new(&[JS], &toml("npm test", ""));

    let err = fx.start().unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert_contains(
        &err.to_string(),
        &[
            "cannot start a cycle: neither test_cmd nor a test stage starts `phase test-changed`",
            "the tests of js",
            TEST_CMD_LINE,
        ],
    );
    assert_eq!(err.fixes(), [TEST_CMD_LINE]);
    assert_contains(
        err.hint().unwrap(),
        &[
            "[[test_stages]]",
            "[[test_select.exception]]",
            "phase config accept --reason \"<why>\"",
        ],
    );
    assert_eq!(fx.state(), CycleState::default());
    assert!(accepted::load_accepted(&fx.repo).unwrap().is_none());
}

#[test]
fn start_reads_the_script_that_test_cmd_names() {
    let fx = Fixture::new(&[JS], &toml(CHECK, ""));
    fx.write(CHECK_FILE, &check_script("npm test"));

    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &[&format!("(also read: {CHECK_FILE})")]);

    fx.write(CHECK_FILE, &check_script("phase test-changed"));
    fx.start().unwrap();
    assert_eq!(fx.state().test_rule, Some(TestRule::default()));
}

#[test]
fn start_accepts_test_changed_in_test_cmd_and_in_a_stage() {
    for (test_cmd, rest) in [
        ("phase test-changed", String::new()),
        (
            "\"C:/Program Files/phase.exe\" test-changed --no-wait",
            String::new(),
        ),
        ("npm run lint", stage("tests", "phase test-changed")),
    ] {
        let fx = Fixture::new(&[JS], &toml(test_cmd, &rest));
        fx.start().unwrap();
        let state = fx.state();
        assert_eq!(state.phase, PhaseKind::Code, "{test_cmd}");
        assert_eq!(state.test_rule, Some(TestRule::default()), "{test_cmd}");
    }
}

#[test]
fn start_refuses_a_run_of_every_test() {
    for flag in ["--all", "--audit"] {
        let whole = format!("phase test-changed {flag}");
        let in_script = format!("{CHECK_FILE} (named by test_cmd)");
        for (test_cmd, rest, place) in [
            (whole.as_str(), String::new(), "test_cmd"),
            (
                "phase test-changed",
                stage("full", &whole),
                "test stage `full`",
            ),
            (CHECK, String::new(), in_script.as_str()),
        ] {
            let fx = Fixture::new(&[JS], &toml(test_cmd, &rest));
            fx.write(CHECK_FILE, &check_script(&whole));

            let err = fx.start().unwrap_err();

            assert_eq!(err.code(), "gate_refused");
            let problem = format!("{place} starts `{whole}`, which runs every test");
            assert_contains(&err.to_string(), &[&problem, TEST_CMD_LINE]);
        }

        // Which branch of a script runs is only known after the run.
        let fx = Fixture::new(&[JS], &toml(CHECK, ""));
        fx.write(
            CHECK_FILE,
            &check_script(&format!("{UNUSED_CALL}\n{whole}")),
        );
        fx.start().unwrap();
    }
}

#[test]
fn start_names_every_stack_but_not_an_ignored_one() {
    let fx = Fixture::new(&[JS, PYTHON], &toml("npm test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of python and js"]);

    let ignore = "[test_select]\nignore = [\"web/\"]\n";
    let fx = Fixture::new(&[JS, PYTHON], &toml("npm test", ignore));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of python in a cycle"]);

    let fx = Fixture::new(&[JS], &toml("npm test", ignore));
    fx.start().unwrap();
}

#[test]
fn a_stack_whose_search_fails_counts_when_it_has_files() {
    let broken = ("Cargo.toml", "[package\n");
    let with_code: Files = &[broken, ("src/lib.rs", "pub fn a() {}\n")];
    let fx = Fixture::new(&[with_code], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(
        &err.to_string(),
        &["the tests of rust could not be searched, so its files count: "],
    );

    let fx = Fixture::new(&[&[broken]], &toml("cargo test", ""));
    fx.start().unwrap();
}

#[test]
fn a_repository_without_tests_starts_and_gets_its_stamp() {
    let fx = Fixture::in_test(&[NO_TESTS], &toml("exit 0", ""));

    let report = fx.run_test().unwrap();

    assert_eq!(report.data["warnings"], json!([]));
    fx.assert_stamped();
}

#[test]
fn start_accepts_a_rust_repo_with_only_bins_without_visible_tests() {
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let plain_bin: Files = &[("Cargo.toml", manifest), ("src/main.rs", "fn main() {}\n")];
    let fx = Fixture::new(&[plain_bin], &toml("cargo test", ""));
    fx.start().unwrap();

    // A plain example and a plain bench (test = false by default) still do not
    // make it a stack with tests.
    let with_plain_example: Files = &[
        ("Cargo.toml", manifest),
        ("src/main.rs", "fn main() {}\n"),
        ("examples/demo.rs", "fn main() {}\n"),
        ("benches/perf.rs", "#[test]\nfn b() {}\n"),
    ];
    let fx = Fixture::new(&[with_plain_example], &toml("cargo test", ""));
    fx.start().unwrap();

    // A bin with a visible test does count as a stack with tests.
    let tested_bin: Files = &[
        ("Cargo.toml", manifest),
        ("src/main.rs", "fn main() {}\n#[test]\nfn ok() {}\n"),
    ];
    let fx = Fixture::new(&[tested_bin], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);

    // An example with test = true counts as a stack with tests.
    let tested_example_manifest =
        format!("{manifest}\n[[example]]\nname = \"demo\"\ntest = true\n");
    let tested_example: Files = &[
        ("Cargo.toml", tested_example_manifest.as_str()),
        ("src/main.rs", "fn main() {}\n"),
        ("examples/demo.rs", "fn main() {}\n"),
    ];
    let fx = Fixture::new(&[tested_example], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);

    // A bench with test = true counts as a stack with tests.
    let bench_manifest = format!("{manifest}\n[[bench]]\nname = \"perf\"\ntest = true\n");
    let with_bench: Files = &[
        ("Cargo.toml", bench_manifest.as_str()),
        ("src/main.rs", "fn main() {}\n"),
        ("benches/perf.rs", "#[test]\nfn b() {}\n"),
    ];
    let fx = Fixture::new(&[with_bench], &toml("cargo test", ""));
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);

    // A tested bin whose required-features are off does not count until the feature is on.
    let gated_manifest = format!(
        "{manifest}\n[features]\nx = []\n\n[[bin]]\nname = \"gated\"\npath = \"src/bin/gated.rs\"\nrequired-features = [\"x\"]\n"
    );
    let gated_bin: Files = &[
        ("Cargo.toml", gated_manifest.as_str()),
        ("src/main.rs", "fn main() {}\n"),
        ("src/bin/gated.rs", "fn main() {}\n#[test]\nfn ok() {}\n"),
    ];
    let fx = Fixture::new(&[gated_bin], &toml("cargo test", ""));
    fx.start().unwrap();

    let fx = Fixture::new(
        &[gated_bin],
        &toml(
            "cargo test",
            "[test_select]\nrust_args = [\"--features\", \"x\"]\n",
        ),
    );
    let err = fx.start().unwrap_err();
    assert_contains(&err.to_string(), &["the tests of rust"]);
}
