//! Task checks with the settings and commands that projects really use
//! (`src/select/covered.rs`, T-408, DEC-087).

#[path = "support/select_rust.rs"]
mod support;

#[path = "support/covered.rs"]
mod covered;

use covered::*;
use phase::select::LeftOutTarget;
use support::*;

const B: &str = "js:web/src/b.test.ts";
const PY_A: &str = "python:tests/test_a.py";

#[test]
fn a_check_need_not_repeat_the_rust_args_but_may_not_add_to_them() {
    let mut run = workspace();
    run.rust_args = strings(&["--all-features", "--profile", "ci", "--config", "a=1"]);

    for options in [
        "",
        "--all-features",
        "--profile ci",
        "--profile=ci --all-features",
        "--config a=1 --all-features --profile ci",
    ] {
        run.assert_units(&format!("cargo test {options} --test a_test"), &[APP[4]]);
    }
    run.assert_refused(&[
        "cargo test --profile dev --test a_test",
        "cargo test --config a=2 --test a_test",
        "cargo test --all-features --locked --test a_test",
        "cargo test --release --test a_test",
        "cargo test --features x --test a_test",
    ]);
}

#[test]
fn a_configured_runner_counts_when_it_names_the_program() {
    let mut run = Run::files();
    let (python, js) = (
        "pytest tests/test_a.py",
        "cd web && npx vitest run src/b.test.ts",
    );
    for (python_runner, js_runner) in [
        ("uv run pytest", "pnpm exec vitest"),
        (
            r".venv\Scripts\python.exe -m pytest --confcutdir=tests",
            "pnpm --silent -w exec node scripts/phase-js.mjs vitest",
        ),
        (
            ".venv/Scripts/python.exe -m pytest",
            "npx vitest --project unit",
        ),
    ] {
        run.python_runner = Some(python_runner);
        run.js_runner = Some(js_runner);
        run.assert_units(python, &[PY_A]);
        run.assert_units(js, &[B]);
        run.assert_refused(&["cd old && npx jest b.test.js"]);
    }
    for (python_runner, js_runner) in [
        ("python scripts/run.py", "node scripts/run.mjs"),
        ("python scripts/pytest-all.py", "node scripts/vitest.mjs"),
        ("python -m unittest", "npx jest"),
    ] {
        run.python_runner = Some(python_runner);
        run.js_runner = Some(js_runner);
        run.assert_refused(&[python, js]);
    }
}

#[test]
fn options_that_do_not_widen_what_runs_are_understood() {
    let run = Run::files();
    for command in [
        "cd web && npx vitest run --project unit src/b.test.ts",
        "cd web && npx vitest run src/b.test.ts --project=unit",
    ] {
        run.assert_units(command, &[B]);
    }
    for command in [
        "pytest -q tests/test_a.py",
        "pytest tests/test_a.py -v -x",
        "pytest --quiet tests/test_a.py --verbose --exitfirst",
        "uv run --extra dev pytest tests/test_a.py",
        "uv run --extra dev --extra gui python -m pytest -q tests/test_a.py",
    ] {
        run.assert_units(command, &[PY_A]);
    }
    run.assert_refused(&[
        "cd web && npx vitest run --project unit",
        "cd web && npx vitest run src/b.test.ts --project",
        "cd web && npx vitest run --project= src/b.test.ts",
        "cd web && npx vitest run --project --bail src/b.test.ts",
        "cd web && npx vitest run --project 'u*' src/b.test.ts",
        "cd web && npx vitest run --config other.ts src/b.test.ts",
        "cd web && npx vitest --project unit run src/b.test.ts",
        "cd old && npx jest --project unit b.test.js",
        "pytest -q",
        "pytest -k it tests/test_a.py",
        "pytest -m fast tests/test_a.py",
        "pytest --lf tests/test_a.py",
        "uv run --extra pytest tests/test_a.py",
        "uv run --with x pytest tests/test_a.py",
        "poetry run --extra dev pytest tests/test_a.py",
    ]);
}

#[test]
fn a_folder_in_the_call_is_the_one_below_the_current_folder() {
    let run = Run::files();
    for command in [
        "pnpm --dir web exec vitest run src/b.test.ts",
        "pnpm -C ./web/ exec vitest run --project unit src/b.test.ts",
        "pnpm --config.verify-deps-before-run=false --dir web exec vitest run src/b.test.ts",
        "cd web && pnpm --dir . exec vitest run src/b.test.ts",
    ] {
        run.assert_units(command, &[B]);
    }
    run.assert_refused(&[
        "pnpm --dir /web exec vitest run src/b.test.ts",
        "pnpm --dir C:/web exec vitest run src/b.test.ts",
        "pnpm --dir ../web exec vitest run src/b.test.ts",
        "pnpm --dir web/../../web exec vitest run src/b.test.ts",
        "pnpm --dir missing exec vitest run src/b.test.ts",
        "pnpm --dir web run test src/b.test.ts",
        "pnpm --dir exec vitest run src/b.test.ts",
        "pnpm --config.x --dir web exec vitest run src/b.test.ts",
        "pnpm --silent --dir web exec vitest run src/b.test.ts",
        "cd web && pnpm --dir web exec vitest run src/b.test.ts",
    ]);

    let run = workspace();
    for command in [
        "cargo test --manifest-path crates/core/Cargo.toml",
        "cargo test --manifest-path=./crates/core/Cargo.toml",
        "cd crates && cargo test --manifest-path core/Cargo.toml",
        "cd crates/core && cargo test --manifest-path Cargo.toml",
    ] {
        run.assert_units(command, &CORE);
    }
    run.assert_units("cargo test --manifest-path Cargo.toml", &APP);
    run.assert_refused(&[
        "cargo test --manifest-path",
        "cargo test --manifest-path /Cargo.toml",
        "cargo test --manifest-path /crates/core/Cargo.toml",
        "cargo test --manifest-path C:/crates/core/Cargo.toml",
        "cargo test --manifest-path ../Cargo.toml",
        "cargo test --manifest-path crates/core",
        "cargo test --manifest-path crates/Cargo.toml",
        "cargo test --manifest-path vendor/app/Cargo.toml",
        "cargo test --manifest-path Cargo.toml --manifest-path crates/core/Cargo.toml",
    ]);
}

#[test]
fn a_quoted_pattern_names_every_matching_target() {
    let run = workspace();
    let [bin, _, _, _, a, b] = APP;
    run.assert_units("cargo test --test 'a_*'", &[a]);
    run.assert_units("cargo test --test \"?_test\"", &[a, b]);
    run.assert_units("cargo test '--test=*_test' --bin 'a*'", &[bin, a, b]);
    run.assert_units("cargo test -p app --test 'a_test*'", &[a]);
    run.assert_refused(&[
        // sh may expand these.
        "cargo test --test a_*",
        "cargo test --test ?_test",
        "cargo test --test *",
        // They take nothing, also not a target of the other kind.
        "cargo test --test 'c_*'",
        "cargo test --test 'test'",
        "cargo test --test '?a_test'",
        "cargo test --bin '*_test'",
        "cargo test -p core-lib --test '*'",
        // cargo refuses this one.
        "cargo test --test 'a_**'",
        // Not the name of a target.
        "cargo test -p 'a*' --test a_test",
        "cargo test 'a_*'",
        "cd 'crates/c*' && cargo test",
    ]);
}

#[test]
fn a_pattern_that_takes_a_target_without_a_unit_is_refused() {
    let manifest = format!(
        "{}\n[[test]]\nname = \"slow_one\"\ntest = false\n\n[[test]]\nname = \"quick_two\"\n\n[[bin]]\nname = \"tool\"\ntest = false\n",
        package_manifest("app")
    );
    let mut run = Run::cargo(&[
        ("Cargo.toml", &manifest),
        ("src/lib.rs", ""),
        ("src/bin/tool.rs", "fn main() {}\n"),
        ("src/bin/other.rs", "fn main() {}\n"),
        ("tests/slow_one.rs", TEST),
        ("tests/slow_two.rs", TEST),
        ("tests/quick_one.rs", TEST),
        ("tests/quick_two.rs", TEST),
    ]);
    let quick = ["rust:app:test:quick_one", "rust:app:test:quick_two"];
    run.assert_units("cargo test --test 'quick_*'", &quick);
    run.assert_units(
        "cargo test --test '*_two'",
        &[quick[1], "rust:app:test:slow_two"],
    );
    run.assert_units("cargo test --bin 'o*'", &["rust:app:bin:other"]);
    run.assert_refused(&[
        "cargo test --test 'slow_*'",
        "cargo test --test '*'",
        "cargo test --bin '*o*'",
    ]);

    run.projects[0].left_out_targets.push(LeftOutTarget {
        package: "app".to_string(),
        target: "quick_three".to_string(),
        features: strings(&["extra"]),
    });
    run.assert_refused(&["cargo test --test 'quick_*'"]);
    run.assert_units("cargo test --test 'quick_?wo'", &quick[1..]);
}

#[test]
fn parts_of_a_target_folders_and_pipes_stay_refused() {
    let mut run = workspace();
    run.rust_args = strings(&["--locked"]);
    run.assert_refused(&[
        "cargo test -p app --locked works",
        "cargo test --manifest-path crates/core/Cargo.toml works",
        "cargo test --test 'a_*' works",
        "cargo test --test 'a_*' -- --nocapture",
        "cargo test --test 'a_*' | tail -5",
    ]);
    Run::files().assert_refused(&[
        "pnpm --dir web exec vitest run --project unit src",
        "pnpm --dir web exec vitest run --project unit src/b.test.ts -t name",
        "pytest -q tests",
        "pytest -q tests/test_a.py::test_it",
        "pytest -q tests/test_a.py | tail -5",
    ]);
}
