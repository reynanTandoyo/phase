# Changelog

## 2.6.0 (2027-01-02)

M65: Queue priorities, expected run times, warnings for hanging tests, and faster landings (GitHub #90). **Note:** every project on the PC needs 2.6.0 for queue priorities to work; run `phase agents install` and `phase skill install` once in each project to get the new texts.

- The machine queue sorts waiting runs by priority level from `0` (first) to `5` (last, the default), and by arrival within a level (T-504).
- `--priority <0..5>` is available on `phase run`, `phase test-changed`, `phase baseline` and `phase advance` (T-505).
- `phase` records how long each test took so future runs can estimate their length (T-506).
- A running command reports its expected end time and any slow tests to the queue (T-507).
- The end of a test run is estimated from the recorded times of its selected tests (T-508).
- A test or run that takes far longer than usual is named in a warning and never stopped (T-509).
- `phase queue` and `phase status` show priority level, expected start and end times, and any hanging tests (T-510).
- A waiting test run estimates its own length before it starts (T-511).
- Updated the built-in playbooks and the README to explain queue priorities, time estimates and hanging-test warnings (T-512, T-515).
- `phase finish` keeps the land check cache while the build cache is within its limit (T-516, #90).
- A worktree with its own target folder uses the shared built-in Rust land check too, so only one check runs at a time (T-517, #90).
- The next group land check includes tasks that passed but have not landed yet, and tasks whose group check became void are checked again together instead of one by one (T-518, T-519, #90).
- Updated the README and playbooks to describe the kept land check cache and the shared check (T-520, #90).
- Added live checks for queue priority, time estimates, hanging tests, the kept land check cache, and shared group checks (T-513, T-521).

## 2.5.0 (2026-12-31)

M64: A new terminal, another `PATH` or a phase update runs only the tests that it can change. **Note:** each test runs once more with this version before a changed `PATH` can be compared.

- `phase test-changed` compares `PATH` by the programs and files a test looked for there, not by its text; a test runs again when it would find another file or when that is not certain (DEC-102, T-496, #89).
- Variables that coding agents set (`AGY_*`, `GIT_EDITOR`, `COREPACK_ENABLE_AUTO_PIN`, `BUN_ENABLE_CRASH_REPORTING`, `NoDefaultCurrentDirectoryInExePath`) are no input and are taken out of the tests (T-495, #89).
- New `[test_select] ignore_env = ["NAME", "PREFIX_*"]` leaves out more variables, which the tests then do not see; adding an entry needs `phase config accept --reason` (T-497, #89).
- When all selected tests share a changed environment or toolchain, the reason is said once, with the `PATH` folders that are new or gone (T-500, #89).
- `where.exe`, which Flutter calls, depends only on the names it looks for, so a new file in a `PATH` folder, such as `phase.old.exe` during an update, selects no Flutter test (T-494, #88).
- Pub's lists of package versions (`hosted/<server>/.cache/*-versions.json`) are no input, so `flutter pub get` in one project selects no test of another (T-501).

## 2.4.3 (2026-12-29)

M63: Repeating one failed test takes seconds, not a new place in the queue. **Note:** run `phase agents install` and `phase skill install` once in each project to get the new texts.

- With `retry_failed_alone = true`, `phase run test` repeats failed steps at once in the place in the machine queue that it already holds. Only when a step fails again and another project was beside the run does phase wait for a run without neighbours and repeat it once more (DEC-101, T-489, T-492, #87).
- `phase test-changed` leaves out tests that always run when they already passed in the same `phase run test`, so a repeat runs only what failed (T-490, #87).

## 2.4.2 (2026-12-29)

M61: The doc tests of a large Rust workspace run in one cargo call.

- `phase test-changed` runs the selected doc tests of a Rust workspace in one `cargo test --workspace --doc` call, so shared crates are not compiled again for each package, while each unit keeps its own safe result; in a workspace of 39 packages this takes about 95 s instead of 436 s after a change in a shared crate (T-481, FND-079).

## 2.4.1 (2026-12-29)

M62: The guard sees through output shorteners, and workers read less per command. **Note:** run `phase agents install` and `phase skill install` once in each project to get the new texts.

- `phase guard` judges the command behind `tkr` and `rtk` like the command itself, skipping their options and subcommand (T-477).
- The worker help has a Reading Files section that tells workers to read only the lines they need (T-478).
- `phase run test` retries every given-back task created in the cycle: blocked tasks in scope join the retry under the same conditions as pending ones (T-483).

## 2.4.0 (2026-12-29)

M60: GitHub #74 to #86: fewer needless tests, one Rust build, safe and fast landings. **Note:** after the update most Rust and Flutter tests run once more, because the programs are built in another way and some records have a new form; run `phase agents install` and `phase skill install` once in each project to get the new texts.

- `phase test-changed` builds all selected Rust test programs of a workspace in one `cargo test --workspace --no-run` call, keeping each package's inputs to its own dependency closure so shared crates are compiled once and a broken package fails only its own tests and those that use it (T-456, T-457, #74).
- `phase run test` starts no deferred task check and retries no given-back task while `test_cmd` is red; pending checks stay pending for the next run (T-462, #75).
- `phase land <id>` takes a follow-up fix on the task branch of a task that has already landed (before `phase leave`), checking the changed files and adding a todo note while the task stays done (T-460, #76).
- Flutter's SDK version check and lock files in `bin/cache` (`flutter_version_check.stamp`, `lockfile`, `flutter.bat.lock`) are no input of a test (T-449, #77).
- The pytest plugin records which folders are listed by code other than pytest itself (and ignores Python's plugin search before the first `conftest.py`), so adding a new pytest file selects only itself and the tests that really list the folder (T-453, T-454, T-473, #78).
- A new app build number or Flutter's own startup files no longer run every Flutter test: root versions and the order of the packages (which every `pub get` changes) in `.dart_tool/package_graph.json` and `date_created` in `.flutter-plugins-dependencies` are ignored, `android/local.properties` and home-folder listings from the flutter tool are dropped in shared calls, and the top-level `version:` line in `pubspec.yaml` selects only tests that read the file themselves (T-450, T-451, T-452, #79).
- Rust doc tests in a workspace only take `.rs` and `.md` files outside local packages as inputs, so changes in other stacks such as web files select no Rust doc unit (T-455, #80).
- The built-in Rust land check runs on a copy of the commit in `target/phase-land-check/tree`, one check at a time, so landings no longer fail or pass because of another task's worktree files; broken code can no longer pass because cargo took over a package of another task (T-458, T-459, T-480, #81, #85).
- `phase dispatch` records a worker as unconfirmed before starting it and confirms it on launch or land, so a worker whose start was interrupted can still land its work (T-461, #82).
- Covered task checks count even when other tests in the run failed or a step passed alone, and `phase run test` and `phase test-changed` report how many checks were covered and why the rest run again (T-463, T-464, #83).
- Paths inside a package's own folder no longer trigger a Rust land check for unrelated root files, and tasks waiting for the built-in Rust land check are checked together in one go, isolating only the task that breaks if the group fails (T-470, T-471, T-472, #84).
- What cargo downloads for every project of the PC (`registry/index`, `registry/cache` and `registry/src`) is no input of a test, so another project's `cargo update` selects no tests here, and `phase test-changed --explain <path>` also knows files outside the repository (T-482, #86).
- Updated the built-in help texts and the README for 2.4.0 (T-465, T-469).

## 2.3.2 (2026-12-27)

M59: GitHub #73.

- A task also waits for what the milestones above it wait for. `phase status`, its `next` commands and the gates no longer offer such a task, and `phase dispatch` refuses it with the name of what it waits for (T-446, #73).
- The release build of phase uses 8 parts instead of one, which takes about 1 minute instead of 5; the program is 7 % larger and as fast as before (T-447).

## 2.3.1 (2026-12-27)

M58: GitHub #72: Flutter's own notes about build hooks select no test any more.

- A `flutter` call outside phase no longer selects every Flutter test again when only Flutter's own notes about build hooks changed. In `.dart_tool/hooks_runner` these are `.lock`, `stdout.txt`, `stderr.txt`, `dependencies.dependencies_hash_file.json` and the time stamp in `output.json`; they are no input of a test any more. The hook itself, its `input.json` and the library it builds still count (T-441, #72).

## 2.3.0 (2026-12-27)

M57: GitHub #70 and #71: no command needs the owner at a terminal any more, and tests wait for each other only when they really disturb each other. **Note:** run `phase agents install` and `phase skill install` once in each project to get the new texts. A mark whose paths no longer count is lifted when its unit next runs, so the marks that cargo's and Vite's own files caused go away by themselves.

- No command needs the owner at a terminal any more. `off`, `set --force`, `repair`, `config accept`, `baseline accept`, `hooks uninstall`, `queue free-screen` and `run test --all` (in a cycle) run with `--reason "<why>"`; the reason is written to the journal and shown in `phase status` and at DONE. A worker that `phase dispatch` started is still refused (T-433, T-434, T-435, T-436, T-437, T-438).
- Cargo's lock files (`.cargo-lock`, `.cargo-build-lock`, `.cargo-artifact-lock`), the `.d` files in a folder with one of them or in one of the two folders above it, and what Vite writes below `node_modules/.vite` (except its `deps` folders) are no clash, so the units that start cargo or Vite no longer run one at a time because of them (T-426, #70, #71).
- A unit that runs one at a time because of a clash keeps every clashing path: the warning names them, `--dry-run` and `--json` show the first one that still counts, and the JSON key `clashes` lists all of them with the number of units that share each (T-427, #70).
- A Vitest file that was marked while it ran in a call of its own joins the shared call again on its next run. Its mark is lifted when it passes there and its own processes did not use the marked path, so a change of the pool to `forks` brings the marked files back by itself (T-428, #71).
- A warning says when marks keep Vitest files out of the shared call: `warning: N Vitest files run one at a time and not in the shared call: they use <path>` (T-429, #71).

## 2.2.0 (2026-12-27)

GitHub #67, #68 and #69. **Note:** in a workspace where this applies, every Rust unit runs once more after the update.

- Rust tests are built with the features that `cargo test --workspace` gives each package. Before, a test behind a feature that only another member turns on was left out without a word (T-415, T-416).
- `phase test-changed` names these features, and warns when cargo does not tell them (T-417).
- A task check such as `cargo test -p core` is no longer counted as covered when phase built `core` with features of the workspace (T-418).
- A test that opens an existing folder with write rights no longer makes other tests run one at a time, and old marks for this reason go away by themselves (T-421, T-422, #68).
- The device path of a volume, opened without access to its data, no longer makes a test always run (T-423, #69).

## 2.1.1 (2026-12-27)

- After a Rust build, tests start much sooner: phase reads the new test programs on several threads. Windows scans each new program when it is first read, so reading them one by one cost phase's own test run about 45 seconds (T-412).
- A test that kills a program right after its start no longer runs again without a reason when the PC is busy: the process that started the program now reports its exit code itself (T-413, the rest of #63).

## 2.1.0 (2026-12-27)

- `phase help tests` prints the rules for tests that fit phase: few of them run after a change, and they run side by side. They cover Rust, Python, JS/TS/Svelte and Dart/Flutter, and say how to refactor the tests of an existing project (T-411).
- Both playbooks and the phase block in `AGENTS.md` tell agents to read them before they write or change tests. Run `phase agents install` and `phase skill install` once in each project to get the new texts.

## 2.0.0 (2026-12-27)

M51 and M54: GitHub #47, #50, #53, #54, #55, #57 and #59: selected Vitest files share one call, Rust tests whose program did not change are skipped, and fewer runs and task checks repeat. **Note:** after the update every Rust unit runs once more when the target folder is missing, because older records hold the content of the programs (T-376). Older Rust records also run once more at their next change before the same program can skip them (T-403).

- The selected Vitest files of a project run in one traced `vitest` call, and each file keeps its own result, trace and pass record, as for Flutter. This needs Vitest 4 or newer. Files in browser mode, with threads, without isolation or as type tests run in calls of their own. `[test_select] vitest_batch = false` switches the shared call off, and a project with its own `js_runner` keeps one call per file (T-364, #47).
- Adding a Python test file runs that file, not every Python test (T-375, #59).
- A missing target folder or a new worktree selects no Rust test by itself: what cargo built is judged by its sources (T-376, #55).
- `phase test-changed` reports the task checks that it covered, without a script of your own (T-386, #50), also with the settings and commands that projects really use (T-408).
- Test files for Node's own test runner run with `node --test`; a missing Vitest or Jest is one error that names the runner, the project and `js_runner` (T-387, #53).
- Traced Rust tests start as under `cargo test`: through cargo's runner, with the `[env]` variables and the library folders of the build in front of `PATH` (T-388, #54).
- The installed skill file has one kind of line ending (T-389, #57).
- A Rust test whose built program, start and observations are the same as at its last pass is skipped (T-403).
- A `node:test` file with brackets in its name, such as `[id].test.mjs`, really runs (T-406).
- Traced Rust tests get the `cargo::rustc-env` variables of their own build script (T-407).
- `phase test-changed --explain`, `--dry-run` and `--help` work in CODE when `test_cmd` is `phase test-changed` (T-409).
- phase starts git about 15000 times less in a full run of its own tests: it reads the root, the common directory and HEAD from the files of git and asks for the file list once (T-402).
- Cargo's last-use notes and empty lock files and PowerShell's start-up profiles are no inputs of a test, and the lock files make no units run one at a time (T-402).
- A test that fails only under the tracer is no longer tried under it again after each build: for Rust only a change of its `tests/<name>.rs` does, or of the test executable when there is none (T-402).

## 1.14.0 (2026-12-27)

M52: GitHub #52, #59, #60, #61, #63, #65 and #66: a change reruns only what it can affect. **Note:** after the update every Rust unit runs once, because its old record does not hold the new inputs (T-399). Records of other units stay valid; one that lists a whole `PATH` folder can still select its unit until that unit has passed once.

- A process ID that Windows uses twice no longer stops the split of a shared `flutter test` call; a process that stays unclear counts only for the test files it can belong to (T-370, #61).
- Cargo's `.rustc_info.json` in a target folder is no input of a test, so running clippy before the tests no longer makes them run again (T-371, #61).
- A Flutter call that cannot be split still leaves out the Dart sources that only other tests of the package import, and so does a call for one file (T-372, #61).
- A program that a test ends before it began no longer makes that test run every time (T-373, #63).
- Runs of named pytest files load a small plugin that ignores the files next to them, so a change in one test file or in a README no longer selects nearly all Python tests (T-374, #59).
- New `[test_select] shared_files` names files that tests may write at the same time without disturbing each other; adding an entry needs `phase config accept` (T-377, #52).
- Units run one at a time only when they really disturb each other: paths in `ignore` or `shared_files`, the `.lock` of a Python environment, the package cache of uv and two known driver and browser files do not count, and a warning names the file. Old marks without a path are tried side by side again (T-378, #52, #60).
- A search for a program through `PATH` depends only on the names it asked for, so installing another program into a `PATH` folder selects no test (T-394, #65).
- A unit that cannot be started fails alone and the run goes on; a run that ends early says which selected units have no result (T-395, #66).
- A Dart file that a test reads while it runs stays an input after a Flutter call that could not be split, and in every run of `dart test`. In `dart test` this was wrong since 1.9.0, so a test could be skipped although such a file had changed (T-397).
- A file or folder that a local build script names with `rerun-if-changed` (every file of the package when it names none) is an input of the Rust tests built with it. Before, such a change selected no test. Cargo's settings files (`.cargo/config.toml` and the others it reads) are inputs of every Rust unit too, for the same reason (T-399).

## 1.13.0 (2026-12-27)

M53: GitHub #51 and #62: choosing the tests takes seconds, also with a long history, and the pass store stays small. **Note:** after the update every test runs once, because tests now start without the variables that the shell sets.

Measured with 200 tests that each read about 5400 files, 1.12.0 against 1.13.0: the pass store shrank from 233 MB to 0.6 MB, choosing the tests from 16 s to 1.2 s, and the peak memory of a full run from 1137 MB to 433 MB, with the same tests picked.

- Each path outside git is looked up once per run, on several threads, instead of once for every unit. Measured on a made-up store of 300 units that share 6000 paths: the selection takes 0.6 to 0.8 s instead of 33 s (T-381, #62).
- The pass store keeps each path and digest once, and a run adds finished tests to a second file, `passes.added.jsonl`, instead of writing the whole store again each time. A store written by an earlier version is still read (T-382, #51).
- Paths that `[test_select] ignore` matches are no longer stored; a unit runs again when an entry that left something out is removed (T-383, #51).
- The variables that the shell starting phase sets no longer make every test run again; `PATH` still counts (T-396).

## 1.12.0 (2026-12-27)

M49: GitHub #47, #48, #56, #58 and #64: runs after a small change are fast, free CPU is used, and no Rust test is lost. **Note:** every project on the PC needs 1.12.0 to use the third and fourth compute seat.

- phase's queue folder and Dart's two telemetry files are no inputs of a test (T-346, #47, DEC-082).
- The Windows devices `\Device\DfsClient` and `PhysicalDrive<n>` opened without access to its data are no inputs; a raw read of a disk still counts (T-347, #47, DEC-082).
- A unit that fails only under the tracer runs once per run, untraced, and is tried under the tracer again with `--all`, `--audit`, after a phase update and when its own test file or executable changed (T-348, #47).
- The tracer follows Git Bash and what it starts, and a reason about a lost process names its program (T-349, #47).
- A Rust doc unit that ran no doc tests is skipped until something it depends on changes (T-357, #47, #56, DEC-082).
- Up to four projects share the compute lane when CPU and memory allow it (T-358, #48, DEC-083).
- `phase status` names every neighbour, and the help texts fit up to four runs (T-359, #48).
- `phase test-changed` takes a known memory peak into the queue, and tests run three real projects side by side (T-360, #48).
- Playbooks and the phase skill say that up to four projects share the compute lane (T-361, #48).
- `phase test-changed` with nothing to run does not wait in the queue (T-368, #56).
- npm's log folder `_logs` is no input of a test (T-392, #47).
- Features that a dependency turns on count for `required-features`, as cargo itself counts them, so these Rust test targets have a unit again (T-393, #64).
- A line names the Rust targets left out because a required feature is off (T-390, #58, #64).
- With a large pass history a run no longer spends most of its time saving it: after each save phase waits at least 20 times as long as the save took, and the file has no indentation (#51; the smaller format follows).

## 1.11.0 (2026-12-27)

M50: GitHub #49: `phase test-changed` leaves no test out. **Note:** some projects now get more units and run tests that were left out before, so a run may take longer and fail on tests that never ran.

- Rust: every library with `test = true` has the rest unit `rust:<pkg>:lib`, so tests that the source text does not show (such as a module declared by a macro) run too, and the run names them (T-352, #49).
- Rust: every bin, example and bench target with `test = true` gets a unit; a target whose `required-features` are not switched on gets none, as with `cargo test` (T-353, #49).
- JS/TS: Vitest or Jest is asked for its test files, so files that only the project's own pattern names are found; a runner that cannot list is a warning (T-354, #49).
- Python: pytest is asked for the files it collects, so doctests and files that only a plugin collects are found (T-355, #49).
- Rust: a source file of a member package that no target reaches now counts for every unit of the project that has no trace yet (T-367, #49).
- Documented the Rust units, the questions to the runners and the new messages in the README (T-356, #49).

## 1.10.0 (2026-12-26)

M48: GitHub #46: `phase test-changed` is enforced in every cycle, exceptions only from the owner (DEC-079). **Note:** `phase start` now refuses projects whose `test_cmd` runs whole suites instead of `phase test-changed`.

- New `[test_select] enforce` (default `true`) and `[[test_select.exception]]` (`stack`, `reason`, `until` as a phase version or `YYYY-MM-DD` date) in `phase.toml`; `phase init` now sets `test_cmd = "phase test-changed"` from the first cycle (T-333, #46, DEC-079).
- `phase test-changed` appends a JSON mark to `PHASE_TEST_SELECTION_PATH` that `phase run test` records across scripts and stages; `phase test-changed` does not pass `PHASE_TEST_SELECTION_PATH` or `PHASE_TEST_ALL` on to the tests it starts (T-334, T-342, #46, DEC-079).
- `phase start` and `phase run test` refuse when a supported stack with tests does not run through `phase test-changed` (or has an expired exception), and a passing `phase run test` gets no test stamp without selection marks from `phase test-changed`. Even a repository's first `phase.toml` requires `phase config accept` by the owner when it sets `enforce = false` or defines a `[[test_select.exception]]` (T-335, T-341, #46, DEC-079).
- New `phase run test --all` (usable with `--alone`) sets `PHASE_TEST_ALL=1` for test stages and `test_cmd` so `phase test-changed` runs every test unit; in a cycle it is owner-only and blocked by `phase guard` for agents, while in DONE and OFF anyone may run it (T-336, #46, DEC-079).
- `phase status` shows picked/skipped test counts (per stack when several), open `[[test_select.exception]]` entries with expiry, the last `phase test-changed --audit` with cycles since, and an audit hint in DONE/OFF after ten finished cycles without an audit or since the last one; `phase history` shows test selection shares per cycle and per run with `--all` runs marked (T-337, #46, DEC-079).
- `phase test-changed` strips session, terminal and agent environment variables from test runs and excludes them from the environment digest so a new agent session or shell does not rerun every test, and `environment changed` names the variables that changed. This includes `PROMPT`, which cmd.exe adds (T-340, T-343).
- One clear test-selection rule in the README, playbooks, phase skill and `AGENTS.md` block, with migration steps for existing projects (T-338, #46).

## 1.9.0 (2026-12-26)

M47: GitHub #44 and #45: Flutter test files of a package share one traced call, `[test_select] rust_args` passes cargo options, and `--explain` names the Dart import path (DEC-078).

- New `[test_select] rust_args` passes cargo options such as `--all-features` to `cargo metadata`, `cargo test --no-run` and doc tests in `phase test-changed`, refusing options that change which tests run or where output goes. Changing it invalidates old Rust pass records, and reducing features requires `phase config accept` (T-327, #45).
- The Windows tracer splits a shared `flutter test` call into one trace per test file by matching each `flutter_tester` process to its file, falling back to the full call trace when a file cannot be matched (T-328, #44, DEC-078).
- `phase test-changed` runs the selected Flutter test files of a package in one traced `flutter test` call while keeping per-file results, traces and pass records, retrying failing files alone and keeping `dart test` packages one file at a time; `[test_select] dart_batch = false` switches shared calls off. Dart sources that only other tests of the package import do not count for the files of the call (T-329, T-339, #44, DEC-078).
- `phase test-changed --explain` prints the shortest Dart import path (`via ...` and JSON `import_path`), including `flutter_test_config.dart`, and `--dry-run` prints a hint when a changed file selects every unit of a Dart project only through `flutter_test_config.dart` (T-330, #44).
- Documented `rust_args`, `dart_batch`, shared Flutter calls and `--explain` import paths in the README, the orchestrator playbook and the phase skill (T-331, #44, #45).

## 1.8.0 (2026-12-26)

M46: GitHub #42 and #43: `phase finish` keeps the build cache until it is over the limit (DEC-077).

- The build cache is measured in one shared place, also for Rust projects in a subfolder (T-323, #43).
- `phase finish` runs the clean command only when the build cache is above `max_build_cache_gb`, and says why it kept or cleaned it, also with `--dry-run` and `--json` (T-324, #43).
- Documented `clean_cmd` and `max_build_cache_gb` in the README, the `phase.toml` template, the playbook and the phase skill (T-325, #42).

## 1.7.0 (2026-12-26)

M45: GitHub #34, #35 and #40: runs after DONE are recorded, tests that fail only under load are told apart, and short measurements are possible (DEC-075, DEC-076).

- `phase run test`, `build` and `live-check` work in DONE and OFF as plain runs: they use the accepted commands, give no stamp, open no gate and run no task checks (T-314, #40).
- `phase status` shows them on a `Since the cycle:` line, `phase history` as later runs of the last cycle, and `phase start` names a passed plain test run (T-315, #40).
- New opt-in `retry_failed_alone` in `phase.toml`: inside a cycle, failed steps of `test_cmd` run once more, alone, with `PHASE_RETRY_ALONE=1`, and count as passed when they pass then. Turning it on needs `phase config accept` (T-316, #35).
- `phase status` and `phase history` show the steps that passed only when alone (T-317, #35).
- Commands started by phase can have a time limit (T-318).
- New `phase run probe --reason <text> -- <command>`: one short measurement in CODE or TEST, limited by `probe_minutes` (10) and `probes_per_cycle` (5), with no stamp. A `cargo build` that names an example or a bench is allowed (T-319, #34).
- Updated README, `AGENTS.md`, playbooks and phase skill (T-320).

## 1.6.0 (2026-12-26)

M44: landing without needless checks, a guard that judges only real work orders, and short output (GitHub #32, #33, #36 to #39).

- The built-in Rust land check runs only when a changed file can affect it: a file outside every Cargo package and workspace file set counts only when Rust code of a package names it, also through shared Rust files, macro crates and split build scripts (T-303, T-321).
- Fresh worktrees share the compiled dependencies of the land check in `<main checkout>/target/phase-land-check` and check one after the other; `phase finish` deletes the folder (T-304).
- `phase land` waits up to 10 minutes for a clean main checkout instead of throwing away its passed check, and `phase status` says so on the `Land:` line (T-307).
- New `phase land <id> --already-landed <commit>` finishes a landing that the orchestrator took over (T-306).
- `phase dispatch --again` records the new worktree also when it has the old name (T-305).
- The guard refuses a direct worker start only while a cycle runs and only for a real work order of it; a refusal shows only the part that matched and says that nothing in a shell command was run (T-308, T-309).
- `phase status` is short in DONE and OFF and counts stale files; `phase status --full` prints everything (T-310).
- `phase help <command>` prints the help of that command, and `phase help` lists all commands (T-311).
- Updated README, playbooks and phase skill (T-312).

## 1.5.0 (2026-12-25)

M43: two projects share the CPU when the PC has room (DEC-074).

- The Compute lane of the machine-wide queue has two seats at the same below-normal Windows priority, so Windows shares the cores and no idle core is reserved. A second run starts beside a running one only when it is first in line, belongs to another repository, neither run asked to be alone, the 15-second average CPU use of the whole PC is at most 50%, and free memory covers the usual peak of the waiting run, what the running one still needs up to its usual peak, and 2 GB spare (4 GB count for an unknown peak). Anything unknown means wait, nobody overtakes, and there is still nothing to set in `phase.toml` (T-295, T-296, T-301).
- Every compute run records its CPU time (`cpu_ms`) and peak committed memory (`peak_memory_bytes`) via a whole-run Windows Job Object (with a per-command fallback), passes its usual peak from the last passing run to the queue, prints wait reasons and `Running beside <project> (<target>).`, and records `shared_with` on both sides. New `phase run test --alone` (and always-alone `phase baseline`) runs without a neighbour; a failed shared `phase run test` stays a failure, names its neighbour, and adds `phase run test --alone` to `next` (T-294, T-297).
- `phase queue` shows both active compute seats (`holders` in JSON) and the first waiter's reason (`reason`); `phase status` finds either seat and names the neighbour (T-298).
- `phase history` shows each run's average logical cores, peak memory and neighbour (`beside`, `alone` or `unknown`), plus shared run counts and shared vs unshared test failure counts in totals and JSON (`average_cores`, `peak_memory_bytes`, `shared_with`, `totals.shared_runs`) (T-299).
- Updated README, playbooks and phase skill for shared runs, `phase run test --alone` and DEC-074 (T-300).

## 1.4.0 (2026-12-25)

M42: `phase history`, a record of all cycles that an agent can read (DEC-072).

- New `phase history` command computes the full record of every delivery cycle from the journal on every call (compact text capped for agent context, or `--json` for the complete record), with totals across cycles, per-phase and waiting times, tasks with level, model, duration and land checks, runs with failure reasons and output tails, returns to CODE, and forced changes. Supports `--limit N`, `--all`, and `phase history last|<cycle id>|<task or milestone id>` for full detail. Read-only and works in every phase; older cycles show `unknown` / `null` for fields earlier versions did not record (T-289, T-291).
- Failed `phase run test` (including failing test stages), `phase run build` (`build_bounce`) and `phase run live-check` runs keep the last 30 non-empty lines (up to 3,000 characters, ANSI codes stripped) as `output_tail` in the journal (T-290).
- Updated README, `AGENTS.md`, the orchestrator playbook and the phase skill for `phase history` (T-292).

## 1.3.1 (2026-12-25)

M41: GitHub #30 and #31.

- `phase test-changed`: find a Rust binary's dep-info file under cargo 1.100's `build/<package>/<hash>/out` layout (matched by file ID or identical content, keeping the older layout beside the binary), so packages with binaries skip unchanged units again (T-284, #30).
- `phase test-changed`: pass the `CARGO_*` runtime environment variables (`CARGO`, `CARGO_MANIFEST_*`, `CARGO_PKG_*`, and `CARGO_BIN_EXE_<name>` for integration tests) to directly started Rust units, so integration tests that start the package's own binary pass as under `cargo test` (T-286, #30).
- `phase run live-check`: open the keep-survivors log file with `write(true)` instead of `append(true)` so Git for Windows `bash` scripts can write to it, and warn in human and JSON output when a failed live check printed nothing (T-285, #31).

## 1.3.0 (2026-12-25)

M40: no test runs twice in `phase run test` (GitHub #29, DEC-071).

- `phase run test` runs `test_cmd` before the task checks. `test_cmd` reads the pending checks from `PHASE_TASK_CHECKS_PATH` and appends the task IDs whose tests really ran to `PHASE_COVERED_CHECKS_PATH`; when it passes, phase marks those as verified and runs only the rest.
- The time of the task checks is shown and recorded apart from `test_cmd` (`checks_ms` in JSON and the journal).
- A task check that times out is reported as timed out and tried once more before its task stays given back.
- Land checks run at below-normal priority, since several can run at once.
- `phase status` says when a project in `LIVE_TEST` does not have the screen (`data.queue.has_screen`).

## 1.2.0 (2026-12-25)

M39: workers land in order of arrival and hold the land lock only briefly (GitHub #28, DEC-070).

- `phase land` serves waiting workers of one repository in order of arrival (`LandLine`) and waits as long as the holder is alive, without a 600 s time limit. `land.lock` remains the held lock so older `phase` binaries still exclude it; after a wait, the cycle and worktree are checked again, and `phase status` shows a `Land:` line (`Land: T-012 for 40 s; waiting: T-013, T-014`) and `data.land` in JSON (T-275, T-276).
- The land check runs before the worker joins the land line, so other workers never wait for another worker's first check. Under the lock, `phase land` rebases again when the target branch moved and repeats the check only when the incoming commits changed a file the check depends on (outside `clean_ignore` for an owner-configured `land_check_cmd`; inside a Cargo package or workspace file set for the built-in Rust check). The built-in Rust check is skipped completely when the task branch changed no file it depends on; an owner-configured `land_check_cmd` still always runs on the branch itself. `phase land` prints one line saying why a check was skipped or repeated and adds `land_check` to JSON and to the `land` journal entry (T-276).

## 1.1.0 (2026-12-25)

M38: only one project at a time is in LIVE_TEST (DEC-069).

- The Live lane of the machine-wide queue covers the whole `LIVE_TEST` phase of one project: `phase advance` from `BUILD` waits for the screen and claims it before entering `LIVE_TEST`, keeping it through `phase run live-check` and hands-on testing until the project reaches `DONE`, goes back to `CODE`, or is switched `OFF`. Waiting projects stay in `BUILD` and advance by themselves, first come, first served; `phase advance --no-wait` exits with code 3 instead of waiting, and the wait time (`waited_ms`) is excluded from BUILD time (T-270, T-271).
- `phase queue` and `phase status` show who has the screen, for how long, and who waits for it. There is no time limit; the owner can free the screen with the new owner-only command `phase queue free-screen`, which `phase guard` blocks for agents (T-272).
- Updated README, playbooks, skill and owner-only command lists for `phase advance` waiting in the background, finishing `LIVE_TEST` promptly, and `phase queue free-screen` (T-273).

## 1.0.1 (2026-12-24)

- Fixed a false integrity mismatch: decimal numbers in the journal, such as the cycle times of `phase finish`, could change in the last digit when read back, so `phase status` reported a damaged journal and `phase start` refused. Affected journals verify again without `phase repair` (T-268).

## 1.0.0 (2026-12-24)

M37: heavy steps of all projects on this PC take turns (DEC-068).

- A machine-wide queue with two lanes: `run test`, `run build`, `baseline` and `test-changed` run one at a time (compute, at below-normal priority), `run live-check` one at a time beside them (live). First come, first served; a crashed or killed run frees its lane at once (T-263, T-264).
- `--no-wait` exits with code 3 instead of waiting. The wait is recorded as `waited_ms` in the journal and JSON and left out of cycle times; time after a failed build no longer counts as BUILD (T-264, T-266).
- New `phase queue` shows both lanes; `phase status` has a `Queue:` line (T-265).
- While a cycle runs, the guard refuses commands that set `PHASE_QUEUE_DIR` or `PHASE_QUEUE_TOKEN`; the playbooks and skill say to start heavy commands in the background and to let a waiting run wait (T-267).

## 0.11.0 (2026-12-24)

- The worker models per level are built into phase instead of copied into each `phase.toml`, so installing a new phase changes them in every repository. A level set in `phase.toml` still overrides the built-in list. The unchanged defaults an older `phase init` wrote are ignored, so existing repositories need no edit and no `phase config accept` (T-260, DEC-067).
- New models: level 1 `claude-haiku-5-5` xhigh or `gemini-4-neon` low; level 2 `claude-sonnet-5-6` low or `gemini-4-neon` medium; level 3 `claude-opus-5-6` low or `gemini-4-neon` xhigh; level 4 `claude-opus-5-6` xhigh (T-260, DEC-067).
- A running cycle keeps the models in force at `phase start`. `phase status` lists the models per level (T-260).

## 0.10.0 (2026-12-18)

M35: cycle time per phase.

- phase works out each cycle's time in CODE, TEST, BUILD and LIVE_TEST from its journal, so cycles from before this version are included. A return to a phase adds to that phase's time; the clock stops at DONE or OFF; a running cycle counts until now (T-258, DEC-066).
- `phase status` shows the cycle's `Time:` line with the current phase marked `(now)`; reaching DONE and `phase finish` print `Cycle time:`; `phase log --cycles` lists recent cycles with their phase times, total and test, build and live-check run counts. `--json` gives `data.time`, `data.cycle_time` and `data.cycles` (T-259, DEC-066).

## 0.9.0 (2026-12-18)

M33: GitHub #23 to #27. M34: a follow-up from its live test.

- `phase land` squashes a task branch that merged its target into one commit on the merge base before it rebases, so a conflict the worker resolved by merging the target stays resolved instead of coming back (T-250, #23, DEC-061).
- New `phase adopt <id> --reason "<why>"`: a task the orchestrator closed by hand in CODE or TEST passes the dispatch-record gate with the reason journaled and listed in `phase status`, instead of being reopened and redone (T-251, #24, DEC-062).
- The dispatch-record gate also checks tasks created after `phase start`, so a task added and closed by hand mid-cycle needs a dispatch or `phase adopt` like any other (T-256, M34).
- `land_check_cmd` gets `PHASE_TASK` and the files the branch changed (`PHASE_CHANGED_FILES`, `_PATH`, `_TRUNCATED`); `phase land <id> --check` runs the land check in the worktree before landing, without rebasing, landing or recording anything (T-252, #25, DEC-063).
- `[[test_stages]]` (`name`, `cmd`) in `phase.toml` run in order at the start of `phase run test` with `PHASE_STAGE` set; the first failing stage stops the run before the deferred task checks and `test_cmd`. Any change to the stages needs the owner's `phase config accept` (T-253, #27, DEC-064).
- The CODE refusal of a test command says a generator run through a test target can be listed in `allowed_in_code`; the worker and orchestrator playbooks cover `phase land --check`, no lint suppressions, resolving land conflicts, `phase adopt` and test stages (T-254, #26, DEC-065).

## 0.8.1 (2026-12-18)

M32: GitHub #22.

- On Windows, the commands in `phase.toml` (`test_cmd`, `build_cmd`, `live_check_cmd` and the others) share phase's console when phase has one, as they do when started from a terminal. Only without a console are they started with `CREATE_NO_WINDOW`, so no window pops up. stdin stays empty (T-248, #22, DEC-060).
- `phase set <phase> --force` to BUILD, LIVE_TEST or DONE says which stamp is still missing (`phase run build` needs a fresh test stamp, `phase run live-check` a fresh build stamp) and the commands that get it (T-247, #22).

## 0.8.0 (2026-12-18)

M31: GitHub #17 to #21, and todo 1.8.0.

- `phase test-changed`: a test unit without pass history runs only when one of its import-graph inputs changed since the cycle's start commit (outside a cycle, since the merge-base with the target branch); the others are skipped as `no history, unchanged since <sha>`. `--dry-run` and the run report count them. So the first run no longer runs the whole suite (T-240, #17, DEC-059).
- `phase land` lands a task with no commits of its own as one empty commit under the worker's name (T-241, #18, DEC-055).
- `phase dispatch --again` records the new worker's worktree (`<task>-2`), not the first worker's, and `phase land` never lands a worktree other than the one it runs in (T-245, #21).
- `phase run test` runs `test_cmd` even when deferred task checks fail, and one report lists both; the run still fails and nothing is stamped (T-242, #19, DEC-056).
- The CODE gate accepts a task its dispatched worker landed that a given-back retry closed again (T-243, #20, DEC-057).
- phase needs todo 1.8.0; `phase defer` suggests `todo block --release`, so a deferred task holds no files (T-244, DEC-058).

## 0.7.0 (2026-12-17)

M29: GitHub #14, #15 and #16.

- `phase test-changed` skips a crate inside a workspace that is not one of its members when `cargo metadata` fails for it (a vendored crate the root `Cargo.toml` only patches in); other `cargo metadata` failures stay errors, with a hint (T-232, #14).
- Every lock writes who holds it (process id, command, folder, start time). A waiting `phase land` prints `waiting for the land lock, held by ...`, and a timed-out lock names the holder or says that it no longer runs (T-233, #15).
- `allowed_in_code` in `phase.toml`: exact commands, such as a generator run through a test target, that may run in CODE although `blocked_in_code` matches them. Adding an entry is a loosening the owner accepts with `phase config accept` (T-234, #16, DEC-048).

M30: follow-ups from the M29 live check.

- A crate listed in a workspace's `exclude` without its own `[workspace]` table is no test project, like `cargo test` at the workspace root; an excluded folder with its own workspace stays a project (T-236, DEC-051).
- On Windows, `blocked_in_code` and `blocked_in_test` patterns (presets and `phase.toml`) match without regard to case, so `CARGO TEST` is blocked like `cargo test`; `allowed_in_code` stays an exact match (T-235, DEC-052).
- `[test_select] global` and `ignore` also apply with the tracer on: a change to a `global` file selects every unit of the project, an `ignore` path never selects a unit, and no project is discovered in an ignored folder. Only the owner's entries count; the built-in `*.md` ignore does not apply to traced units (T-238, DEC-053).

## 0.6.0 (2026-12-17)

- M25: `phase test-changed` runs a unit only when something its last passing run observed has changed. On Windows each unit runs in its own process tree under phase's tracer (Microsoft Detours, MIT): the files it and its child processes opened, the folders they listed, the paths they looked for while missing, the Rust sources it was compiled from, its environment and its toolchain. Other systems and `[test_select] tracer = "off"` run every unit. `[test_select] jobs` sets how many units run at once, and `phase test-changed --audit` runs every unit traced and reports any failure the selection would have skipped (T-197, DEC-044, DEC-045).

M28: traced selection on a real project. A full traced run of MusicDownloader (367 units in Rust, Python and Flutter), then an unchanged rerun skips 362 units, and a change to a source file that a test reaches only through `ruff` selects that test.

- Console host processes (`conhost.exe`) of console children no longer make a trace untraceable (T-223).
- A killed process (flutter_tester, for example) keeps its trace, because every access is logged before the call returns; a failed log write deletes that process's log, which makes the trace untraceable (T-224).
- Traced commands are parsed by cmd once, as untraced ones are, so quoted pipes and redirections work (T-224).
- pytest runs with `-p no:cacheprovider`, so Python units no longer reselect each other through `.pytest_cache` (T-225).
- Git-ignored and outside files are compared by content when their size or time differs, so files rewritten with the same content do not count as changed (T-226).
- Dart and Flutter units of one package run one at a time, because parallel `flutter test` runs corrupt the package's `build/` folder (T-227).
- Files a unit writes are its outputs, not its inputs (T-228).
- Children started with their own environment block are traced too (T-229), and an untraceable reason for an unresolved path names the path (T-230).
- Python 3.12+ `os.stat` and `os.path.exists` (NtQueryInformationByName) and rename or hard-link targets are traced (T-220).

## 0.5.0 (2026-12-17)

M23: `phase test-changed` runs exactly the tests whose inputs changed since they last passed, for Rust, Python, JS/TS and Dart/Flutter. The choice is a deterministic function of git blob ids and each language's import graph, with no LLM and no coverage data (DEC-043).

- `phase test-changed` selects a test unit when its inputs (its import-graph dependencies, the project's global files and every other non-ignored file of the checkout) differ from the last pass, or when it never passed, failed last time, or its toolchain changed. The pass store is `<git-common-dir>/phase/test-select/passes.json`, shared by every worktree (T-177, T-178).
- Import graphs for Rust, Python, JS/TS and Dart/Flutter. Where an import cannot be resolved exactly, the affected units depend on every file of their project; files of unknown kind, source files of other stacks and files outside the project are inputs of every unit (T-180, T-182, T-183, T-184, T-192).
- Runners per stack: `cargo test --no-run` followed by each selected target, pytest, Vitest or Jest, and `flutter test` or `dart test`. Each unit prints a `PHASE-STEP` line, and a skipped unit prints `skipped 0` (T-181, T-185, T-186, T-187, T-188).
- `phase test-changed --dry-run`, `--explain <path>...` and `--all`. `--dry-run` and `--explain` work in every phase; the guard refuses `phase test-changed --all` for agents in TEST under the default `test_scope = "changed"` (T-185, T-189).
- `[test_select]` in `phase.toml`: `ignore`, `global`, `separate`, `python_roots`, `python_runner`, `js_runner` and `dart_integration_tests` (T-179).
- README gets a Test selection section, and both playbooks tell agents to use `phase test-changed` and `--explain` instead of whole-suite commands (T-190).

M24: fixes from the M23 live test.

- Untracked `__pycache__` files are never test inputs, so a Python run no longer reselects every unit the next time (T-194).
- A unit whose last run failed is listed as `failed last run` instead of `new` (T-195).
- phase's own tests no longer echo fixture output past the test capture, so the outer `phase run test` no longer counts fixture `PHASE-STEP` lines as steps (T-196). `phase run test` clears the `PHASE_*` run variables it inherited before setting its own.

Known limit of `phase test-changed` in this release: it selects from the import graph, so a test that reaches files without importing them (for example one that runs ruff over `src/`) can be skipped when such a file changes. Traced selection, which records what each test really opened, replaces it in a later release (DEC-044). Until then, keep the full test suite as the TEST gate.

Fixes #5 to #8: TEST runs get step results, durations and the changed files, failures that were already there before the cycle can be accepted as a baseline, and whole-suite test commands are refused under the default `test_scope`.

- Fixes #5: `phase baseline` records the steps that fail on the cycle's start commit, and the owner accepts them with `phase baseline accept`. Once accepted, `phase run test` passes when only those steps fail and names any new failure; `phase status` shows the baseline (T-172, T-173, T-174, T-175, DEC-042).
- Fixes #6: `test_cmd` reports each step with `PHASE-STEP <name> <ok|failed|skipped> <seconds>` lines, and every run records its steps. `phase run test` gives `test_cmd` `PHASE_RERUN_STEPS` (the failed steps of the last run) and `PHASE_CHANGED_SINCE` (the SHA of that run), so a rerun can test only what failed and what the fix touched (T-162, T-165, T-166, DEC-040).
- Fixes #7: every run of `phase run test`, `build` and `live-check` records its duration, and `phase status` shows the last run of each target in the Runs block. `phase run test` warns about a rerun that repeats passed steps, a run much slower than the one before, and a run over the new `max_test_minutes` key. The warnings never change the outcome (T-163, T-167, T-169, DEC-040).
- Fixes #8: `phase run test` gives `test_cmd` the cycle's changed files and the files changed since the last run (`PHASE_CHANGED_FILES`, `PHASE_CHANGED_SINCE_LAST_RUN` and their `_PATH` and `_TRUNCATED` variables). The new `test_scope` key, `"changed"` by default, makes the guard refuse whole-suite test commands in TEST for the rust, node, python and flutter presets. `phase start` and `phase status` warn when `test_cmd` runs the whole suite (T-163, T-168, T-170, T-171, DEC-041).
- Tasks added to `todo` during a cycle count as the cycle's tasks, so `phase run test` checks their deferred checks and `phase status` lists them (T-161, DEC-039).

Fixes #9 to #13: status and run test say what they mean, and live-check keeps the app running.

- Fixes #9: `phase status --deferred` clears the checks of earlier tasks with `todo verify --mark-verified --only <ids>` (at most 100 ids per command), never with `--before`, which also covered tasks of the running cycle (T-212).
- Fixes #12: `phase status` shows deferred checks as counts; `phase status --deferred` lists the ids, only the pending ones (T-212, T-219).
- Fixes #10: `phase run test` prints one result line after the given-back retry and after the deferred checks (run, passed, given back, scope tasks with no pending check), and each failure with its exit code and log path (T-213).
- Fixes #11: processes that `live_check_cmd` starts keep running after it ends. Their output goes to a log file, so they neither keep the caller waiting nor break on a closed pipe when phase exits; test, build and check commands still have their leftover processes killed (T-214, T-218).
- Fixes #13: in LIVE_TEST, `phase status` names the one command that closes each deferred live-check task after the hand check (T-215).

## 0.4.0 (2026-12-16)

Fixes #4: `phase run test` checks only the tasks of the current cycle, so a project with old unverified tasks can pass TEST (DEC-038). phase now needs todo 1.6.0 or newer.

- Fixes #4: `phase run test` passes the cycle's tasks to the retry (`todo verify --retry-given-back --only`) and to the deferred checks (`todo verify --wave --only`), so `todo verify --wave` no longer runs every unverified done task of the repository (T-150, DEC-038).
- Fixes #4: `phase.toml` gets `deferred_checks = "cycle"` (default) or `"all"`. `"all"` runs the whole wave as before; changing it from `"all"` to `"cycle"` needs the owner (`phase config accept`) (T-148, T-149, DEC-038).
- Fixes #4: phase needs todo 1.6.0 or newer. An older todo, or one that reports no version, is refused with `prereq_missing`, and the old-todo fallbacks are gone: the `--no-verify --force` finish for todo 1.3.0 is removed (T-145, T-153, DEC-038).
- `phase status` and `phase start` list the pending checks of tasks finished before the cycle as information only; they never block TEST (T-154, DEC-038).
- The last old-todo fallbacks are gone: the capability probes and the `todo list` retry without `--fields` (T-153, T-157, T-158).
- `phase init` lists `deferred_checks` with the optional keys of the `phase.toml` it writes (T-159).

## 0.3.0 (2026-12-16)

Workers land their own branch and remove their own worktree (`phase land`, `phase leave`), GitHub issues #1, #2 and #3 are fixed, and a cycle can be scoped to a milestone at any depth.

Fixes #1: task verify checks now run in TEST instead of CODE (DEC-029).

- Guard: in CODE, refuse `todo verify` and any `todo done` that has neither `--defer-verify` nor `--no-verify`.
- Guard: split PowerShell commands with PowerShell quoting so backticks are treated as escapes rather than POSIX command substitutions.
- `phase run test`: after `test_cmd` passes, run `todo verify --wave` so every deferred task check runs once in TEST, keeping TEST open while any check fails.
- Worker brief, gate fix, and playbooks: close CODE tasks with `--defer-verify` when the installed `todo` supports it (or `--no-verify --force` on todo 1.3.0), and report CODE check failures with `todo stuck`.
- Guard: in LIVE_TEST, edits to files outside the repository and its linked worktrees are no longer blocked, so agents can keep notes and helper scripts elsewhere while live-testing.
- `phase dispatch` passes `--repo path:<main checkout>` to the default Orca launch (`{repo}` in the template), so Orca never creates a worker in another repository.
- `phase leave` and its detached `--wait` retry find a worktree that git only half removed (from the recorded worktree path), and finish it instead of failing.
- Fixes #2: a refused custom gate command (`unmerged_cmd`, `open_tasks_cmd`) names its exit code, or says it exited 0 but printed on stdout, shows the first two and last three output lines, gives the command itself as the fix, and is announced on stderr before it runs (T-078, DEC-031).
- Fixes #2: `phase status` no longer runs `unmerged_cmd` and `open_tasks_cmd`; it notes each one as not run, and `phase status --gates` runs them on request. `phase advance` still runs them (T-079, DEC-032).
- Fixes #3: `phase run test` retries the tasks a failed check gave back with `todo verify --retry-given-back` (todo 1.5.0) and runs the deferred task checks before `test_cmd`, so a broken check refuses the run without a full test run (T-080, DEC-030).
- Fixes #3: `phase start` and `phase status` report the pending deferred checks, and those of tasks finished before the cycle, by task ID (T-081, DEC-030).
- Fixes #3: `phase run test`, `build` and `live-check` report the tracked or new files their command changed; a path that differs from the stamp only in line endings no longer makes the stamp stale (T-082, DEC-033).
- Fixes #3: a `live_check_cmd` that cannot be found is refused as a config error with no stamp; exit 2 is recorded as a failed live check with the command and a usage-error line (T-083, DEC-034).
- Fixes #3: `phase finish` finds Cargo workspaces in sub-folders for the Rust clean default, exits 0 with a warning when only the clean step failed, removes worktrees whose only changes are line endings, and lists the changed paths of the worktrees it keeps (T-084, DEC-035).
- Fixes #3: the owner-only guard judges `phase config accept` and the other owner-only commands where they run, not inside another program's quoted arguments (T-085, DEC-036).

### Added

- `phase land <id> [--note ..]`: a worker's finish in CODE. It rebases the task branch onto the target branch, runs `land_check_cmd` in the worktree, fast-forwards the target in the main checkout, pushes it when it has an upstream, and runs `todo done` for the task with the deferred check. A rebase conflict changes nothing (DEC-037).
- `phase leave <id>`: removes the task worktree and branch after the land, through `orca worktree rm --delete-branch` when Orca manages the worktree and through `git worktree remove` and `git branch -d` otherwise. A detached `--wait` retries while the folder is in use (DEC-037).
- `land_check_cmd` in `phase.toml`: the command `phase land` runs after the rebase. The presets default to `cargo check --all-targets` (Rust) and `flutter analyze` (Flutter). A change to it needs the owner, like `clean_cmd` (DEC-037).

### Changed

- The worker brief finishes with `phase land` and `phase leave` instead of `todo done`, and the orchestrator playbook no longer merges worker branches: it dispatches each task as soon as its dependencies have landed and resolves the land conflicts that workers report (DEC-037).
- `phase dispatch` removes the worktrees of landed tasks whose workers could not leave, and `phase status` shows which dispatched tasks have landed and left (DEC-037).
- `phase start --only <milestone>` covers nested milestones: a milestone ID covers every task below it at any depth (M18, T-136).
- A milestone is skipped by the CODE to TEST gate, so closing a milestone during CODE no longer blocks `phase advance` (T-136).
- `phase dispatch` refuses a milestone before it picks a worker, because milestones are never dispatched (T-137).
- `phase land` checks `todo done` for the rebased commit before it fast-forwards the target branch, so a refused land leaves the target unchanged (T-138).

## 0.2.0 (2026-12-15)

The release after the first live cycles: phase now runs its own repository.

- Antigravity: the guard reads the real `toolCall` hook payload, answers with a strict `deny`, and installs as a user-level hook group because Orca-launched sessions never load workspace hooks (DEC-022).
- Level 4 on Antigravity runs `gemini-4-neon-xhigh` without an effort flag; an `[agents]` entry may leave `effort` out (DEC-023).
- The guard matches blocked commands only where a command starts, also inside `bash -c`, `cmd /c`, `pwsh -Command` and `$(...)`, so a `todo add --verify "cargo test"` is no longer denied.
- Configured `test_cmd` and `build_cmd` are blocked in CODE even without presets.
- `phase finish` removes the merged, clean worktrees that `phase dispatch` started and then runs the clean command; manual worktrees are left alone (DEC-024, DEC-026).
- `clean_cmd` with preset defaults (`cargo clean --profile dev` for Rust, `flutter clean` for Flutter) and `phase run clean` in DONE or OFF.
- `phase status` reports the build-cache size against `max_build_cache_gb` (default 20), reuses a measurement younger than 10 minutes, and takes `--refresh-cache`.
- Pluggable worker launcher: `[runners.<name>] launch` and `installed_check`; Orca is the default, not a requirement (DEC-025). Dispatch falls back to a custom launcher when Orca is missing.
- The DONE gate checks only worktrees started by `phase dispatch` (DEC-026).
- Dispatch and the gate hints respect todo dependencies.
- Every bug filed during LIVE_TEST needs a dossier finding linked with `dossier found --task <id>`; the LIVE_TEST -> DONE gate refuses until each has one, drafts included (DEC-027). The playbooks, skill and next steps say so.
- A custom launcher's worktree is recorded when its folder or its branch's last segment is the task ID, so `phase finish` can remove it.

## 0.1.0

First version: the CODE -> TEST -> BUILD -> LIVE_TEST -> DONE state machine with HEAD stamps, the `phase guard` PreToolUse hook for Claude Code and Antigravity, `phase.toml` with stack presets and an owner-accepted frozen copy, the hash-chained journal, mixed Claude Code and Antigravity worker dispatch per todo level, and the hooks, skill and agents installers.
