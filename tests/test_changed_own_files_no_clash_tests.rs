//! Files that cargo and Vite manage themselves do not clash (`phase test-changed`).

#[path = "support/clash.rs"]
mod clash;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use clash::*;
use support1::*;
use support2::*;
use support3::*;

#[test]
fn cargo_own_files_are_no_clash() {
    // cargo locks its profile folder itself, so its lock and the dependency file
    // beside it do not disturb another test (GitHub #70).
    let project = clash_project("");
    write(project.root(), "target/debug/.cargo-build-lock", "");
    let cargo = ["target/debug/.cargo-build-lock", "target/debug/app.d"];
    let (report, _) = run_both_writing(&project, &cargo, &[]);
    assert!(project.store().serial().is_empty(), "{}", report.human);
    assert!(report.data["warning"].is_null(), "{}", report.data);

    // A dependency file in a folder that no cargo lock guards is still a clash.
    let project = clash_project("");
    run_both_writing(&project, &["notes/app.d"], &[]);
    assert_eq!(
        project.store().serial_cause(PY_A),
        Some(&wrote("notes/app.d"))
    );
}

#[test]
fn vite_cache_files_are_no_clash() {
    // Vite and its plugins write the same content at each start (GitHub #71).
    let project = clash_project("");
    let cache = "node_modules/.vite/vitest/abc/_svelte_metadata.json";
    let (report, _) = run_both_writing(&project, &[cache], &[]);
    assert!(project.store().serial().is_empty(), "{}", report.human);
    assert!(report.data["warning"].is_null(), "{}", report.data);

    // Vite renames the optimizer folder deps, so its files still clash.
    let project = clash_project("");
    let bundled = "node_modules/.vite/deps/x.js";
    run_both_writing(&project, &[bundled], &[]);
    assert_eq!(project.store().serial_cause(PY_A), Some(&wrote(bundled)));
}
