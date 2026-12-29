# Phase Test Rules

For everyone who writes or refactors tests in a project with a `phase.toml`, in every phase and also with no cycle running.

Two goals: a change runs only the tests it can affect, and these tests run side by side. phase does both by itself when the tests fit it. The README of phase, section "Test selection", has the details.

## How phase sees tests

- phase picks and runs **units**. A unit is one test file (Python, JS/TS, Dart), or for Rust one test program (`tests/<name>.rs`, bin, example) or one test module of a library.
- phase records what each unit opened, listed and looked for while it ran. It runs the unit again when one of these changed. Everything a test touches is a reason to run it again.
- Units run side by side, `[test_select] jobs` at a time. Two units that write the same file are marked and run one after the other from then on.
- The time of a run is never shorter than its slowest unit.

## Rules for every language

1. **One topic per file.** Aim for 100 to 500 lines, never more than 500. A file that takes longer than 20 seconds is split, whatever its length. Do not make a file for one tiny test: every file costs a start.
2. **Touch only what the test needs.** Import the module under test directly, not through a barrel file (`index.ts`, `lib.dart`) that loads everything. Do not read or list the whole repository, `README.md`, `TODO.md` or a source folder.
3. **Small shared helpers.** A shared setup file is an input of every test that loads it. Split helpers by topic and load only the needed one.
4. **Own files.** Write only into a temporary folder of the test. Never write a fixed path in the repository, the home folder or a cache.
5. **Independent of the order.** No test needs another test, a running server of another test or leftovers. Use port 0, not a fixed port. Do not change global environment variables or the current folder of a process that runs other tests at the same time.
6. **No fixed waiting.** Poll for the condition with a time limit instead of `sleep`. No real network, and no real clock where a fixed time will do.
7. **Checks are no tests.** Lint, format and type checks (`clippy`, `ruff`, `pyright`, `tsc`, `svelte-check`, `flutter analyze`) go into `[[test_stages]]`, not into a test that starts them on the whole project.
8. **Test at the cheapest level.** Logic in a plain unit test. A browser, a real process or an end-to-end run only for what cannot be tested without it.
9. **Whole files in task checks.** Write `verify` with whole targets or files (`cargo test --test name`, `vitest run file`, `pytest file`, `flutter test file`). phase then counts the check as covered by its run. A check with a test name filter always runs a second time.

## Rust

- **The crate is the border.** A test program contains the crates it uses. A change in a crate selects the units of that crate and of the crates that depend on it. Those whose built program is still the same are skipped after the build. So code that changes often belongs in small crates with few dependents. Split a crate only when that helps; it is a change of its own, not part of a test refactoring.
- Unit tests stay in `src`, next to the code. All of them are one program, and phase runs each test module as its own unit. Do not move them to `tests/`: every file there is one more program to link.
- `tests/*.rs`: one topic per file. Shared helpers go into `tests/support/<topic>.rs`, and a test file declares only those it uses (`#[path = "support/topic.rs"] mod topic;`).
- Tests in one program run as threads of one process: no `std::env::set_var`, no `set_current_dir`. Use `tempfile::TempDir`. Start the own program through `env!("CARGO_BIN_EXE_<name>")`.
- Start programs such as `git` only where the test is about them. Many starts are what makes a Rust test slow.
- `build.rs` names its inputs with `cargo::rerun-if-changed`. Without it every file of the package counts.
- In a workspace phase builds the tests of all packages in one call with the features of the workspace; a package that breaks fails only its own tests and those that use it. A test for the build without a feature needs a package, or a `rust_args` setting, that leaves it off.
- A dev profile without full debug info (`debug = 0` or `"line-tables-only"`) links much faster.

## Python (pytest)

- Every selected file is a pytest process of its own. Its imports and its session fixtures are paid once per file: merge tiny files of one topic, and do not import heavy packages or load big data at the top of a file that does not need them.
- `conftest.py` is an input of every test file below it. Keep the one at the top small, and put fixtures into the `conftest.py` of the folder that uses them.
- Do not look into the tests folder or the project folder (`glob`, `listdir`, `iterdir`, `walk`, `copytree`). Name the files. A new test file runs only itself and the tests that list the folder; what pytest lists itself does not count.
- No imports with a computed name (`import_module(name)`), no dynamic `pytest_plugins`.
- Use `tmp_path` and `monkeypatch`.

## JS, TypeScript and Svelte (Vitest)

- **Get the shared call.** Vitest 4 or newer, `pool: "forks"` and isolation on (both are the default). Then all selected files run in one call with one start. Files in browser mode, in threads or with `isolate: false` each get a call of their own, which is much slower. After a change of the pool to `forks`, the next run puts the marked files into the shared call by itself.
- **Move logic out of `.svelte` files** into `.ts` or `.svelte.ts` files and test it in the `node` environment. Browser mode only for what needs a real page: layout, focus, events, rendering. Keep both kinds in separate Vitest projects and separate files.
- **The config reads no sources.** What the Vitest config or a plugin reads by itself (a `glob` over `src`, a scan for icons or messages) counts for every test file, so each change can run all of them. Generate such a list into a file that git tracks, with one test that checks it.
- `setupFiles` and `globalSetup` count for every file. Keep them small.
- Import a module directly, not through `index.ts`. `import.meta.glob` and an import with a variable path load the whole folder.
- **`js_runner` only when nothing else works.** It switches the shared call off. A runner script that takes several files and passes on all other arguments, also `list --filesOnly --json`, can set `vitest_batch = true`. Files for Node's own runner (`node:test`) need no `js_runner` any more.
- Jest runs one call per file.

## Dart and Flutter

- The selected files of a Flutter package share one `flutter test` call. Flutter runs files side by side, but the tests inside a file one after the other: split long files.
- Import the file under test directly, not a file that exports the whole app.
- `flutter_test_config.dart` counts for every test below it: only what all of them need, and no import of the app.
- Prefer `test()` to `testWidgets()` where no widget is needed. `pump` with a duration instead of real waiting.
- Golden files with a literal name in `matchesGoldenFile`. Tests on a device stay in `integration_test/`.
- A plain Dart package runs one call per file.
- A new version in `pubspec.yaml` runs only tests that read the file.

## How to refactor an existing project

Work outside a cycle or as planned tasks, one area at a time, one commit per area. Change tests and test settings only. If product code has to change (moving logic out of a component, splitting a crate), plan it as a task of its own.

1. **Measure first.** Note the number of tests the project's own runner lists (`cargo test -- --list`, `vitest list`, `pytest --collect-only`, the summary of `flutter test`), the time of `phase test-changed --all`, the 20 slowest units and the files over 500 lines.
2. **Look at what runs too often.** Run `phase test-changed --dry-run`, then `phase test-changed --explain <file>` for five files that change often. Read the reasons, and look for `always runs`, `one at a time` and `calls of their own`.
3. **Fix in this order:** units that always run, units that run one at a time, inputs that select everything (config, setup, barrel files), slow units, long files.
4. **Delete only real duplicates,** unused helpers and tests of code that is gone. Keep a list of every deleted test with the reason. Never delete, skip or weaken a test because it fails or is slow.
5. **Prove it.** The number of tests is the old one minus the list plus the new ones. Then, with no cycle running:
   - `phase test-changed --all` passes.
   - `phase test-changed` right after it selects nothing, except units that always run for a reason you can name.
   - A change in one source file selects only tests that use it.
   - `phase test-changed --audit` reports no `MISSED`.
6. **Report** in a small table: tests before and after, deleted, full run before and after, units for a typical change before and after.

A change of `phase.toml` that loosens a rule is accepted by the orchestrator with `phase config accept --reason "<why>"`.
