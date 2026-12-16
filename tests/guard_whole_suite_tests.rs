use phase::guard::whole_suite::whole_suite_reason;
use phase::presets::StackPreset;

// ---- Rust ----

#[test]
fn rust_blocks_whole_suite_cargo_test_and_nextest() {
    let presets = [StackPreset::Rust];
    for cmd in [
        "cargo test",
        "cargo test --workspace",
        "cargo test --all",
        "cargo test --workspace --test foo",
        "cargo test --all -p my_crate",
        "cargo test -- --nocapture",
        "cargo test --features foo",
        "cargo test --release",
        "cargo +nightly test",
        "cargo nextest run",
        "cargo nextest run --workspace",
        "cargo nextest run --all",
        "cargo nextest run --features foo",
    ] {
        assert!(
            whole_suite_reason(cmd, &presets).is_some(),
            "Rust preset should treat `{cmd}` as whole-suite"
        );
    }
}

#[test]
fn rust_allows_targeted_cargo_test_and_nextest() {
    let presets = [StackPreset::Rust];
    for cmd in [
        "cargo test --test foo",
        "cargo test --test=foo",
        "cargo test -p x",
        "cargo test -p=x",
        "cargo test --package x",
        "cargo test --package=x",
        "cargo test --lib",
        "cargo test --bin my_bin",
        "cargo test --bins",
        "cargo test --example ex",
        "cargo test --bench b",
        "cargo test --doc",
        "cargo test my_filter",
        "cargo test my_filter -- --nocapture",
        "cargo nextest run -p x",
        "cargo nextest run --test foo",
        "cargo nextest run my_filter",
        "cargo test --help",
        "cargo check --all-targets",
        "cargo clippy",
    ] {
        assert!(
            whole_suite_reason(cmd, &presets).is_none(),
            "Rust preset should allow `{cmd}`"
        );
    }
}

// ---- Node ----

#[test]
fn node_blocks_whole_suite_runners() {
    let presets = [StackPreset::Node];
    for cmd in [
        "vitest",
        "vitest run",
        "vitest run --reporter verbose",
        "jest",
        "jest --watchAll=false",
        "npx vitest",
        "npx vitest run",
        "npx jest",
        "npm test",
        "npm run test",
        "pnpm test",
        "pnpm vitest",
        "pnpm vitest run",
        "yarn test",
    ] {
        assert!(
            whole_suite_reason(cmd, &presets).is_some(),
            "Node preset should treat `{cmd}` as whole-suite"
        );
    }
}

#[test]
fn node_allows_targeted_runners() {
    let presets = [StackPreset::Node];
    for cmd in [
        "vitest src/a.test.ts",
        "vitest run src/a.test.ts",
        "npx vitest run src/a.test.ts",
        "npx vitest src/a.test.ts",
        "jest src/a.test.ts",
        "npx jest tests/a.spec.js",
        "npm test -- src/a.test.ts",
        "npm run test -- src/a.test.ts",
        "pnpm test src/a.test.ts",
        "pnpm vitest run src/a.test.ts",
        "yarn test src/a.test.ts",
        "vitest --help",
        "npm run lint",
    ] {
        assert!(
            whole_suite_reason(cmd, &presets).is_none(),
            "Node preset should allow `{cmd}`"
        );
    }
}

// ---- Python ----

#[test]
fn python_blocks_whole_suite_pytest() {
    let presets = [StackPreset::Python];
    for cmd in [
        "pytest",
        "pytest -q",
        "pytest --maxfail 1",
        "python -m pytest",
        "python3 -m pytest -v",
        "uv run pytest",
        "uv run pytest -q",
    ] {
        assert!(
            whole_suite_reason(cmd, &presets).is_some(),
            "Python preset should treat `{cmd}` as whole-suite"
        );
    }
}

#[test]
fn python_allows_targeted_pytest() {
    let presets = [StackPreset::Python];
    for cmd in [
        "pytest tests/test_a.py",
        "pytest tests/test_a.py::test_one",
        "pytest -k foo",
        "pytest -kfoo",
        "python -m pytest tests/test_a.py",
        "python -m pytest -k foo",
        "uv run pytest tests/test_a.py",
        "uv run pytest -k foo",
        "pytest --help",
        "python -m ruff check",
    ] {
        assert!(
            whole_suite_reason(cmd, &presets).is_none(),
            "Python preset should allow `{cmd}`"
        );
    }
}

// ---- Flutter ----

#[test]
fn flutter_blocks_whole_suite_flutter_test() {
    let presets = [StackPreset::Flutter];
    for cmd in ["flutter test", "flutter test --reporter expanded"] {
        assert!(
            whole_suite_reason(cmd, &presets).is_some(),
            "Flutter preset should treat `{cmd}` as whole-suite"
        );
    }
}

#[test]
fn flutter_allows_targeted_flutter_test() {
    let presets = [StackPreset::Flutter];
    for cmd in [
        "flutter test test/widget_test.dart",
        "flutter test test/unit/",
        "flutter test --help",
        "flutter analyze",
    ] {
        assert!(
            whole_suite_reason(cmd, &presets).is_none(),
            "Flutter preset should allow `{cmd}`"
        );
    }
}

// ---- Preset isolation ----

#[test]
fn unmatched_presets_never_block() {
    assert!(whole_suite_reason("pytest", &[StackPreset::Rust]).is_none());
    assert!(whole_suite_reason("cargo test", &[StackPreset::Python]).is_none());
    assert!(whole_suite_reason("vitest run", &[StackPreset::Flutter]).is_none());
    assert!(whole_suite_reason("flutter test", &[StackPreset::Node]).is_none());
    assert!(whole_suite_reason("cargo test", &[]).is_none());
}
