//! Serial marks that older clash rules set because of a folder (GitHub #68).

#[path = "support/clash.rs"]
mod clash;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use clash::*;
use phase::select::store::{CLASH_RULE, SerialCause};
use support1::*;
use support2::*;

/// True when `test_a.py` is still marked after a run that follows the mark
/// `cause`, read from its JSON.
fn stays_marked(cause: &str) -> bool {
    let project = clash_project("");
    write(project.root(), "shared/state.txt", "x\n");
    run_both_writing(&project, &[], &[]);
    let cause: SerialCause = serde_json::from_str(cause).expect("a cause");
    let mut store = project.store();
    store.mark_serial_because(PY_A, cause);
    store.save().expect("save");
    assert!(project.store().is_serial(PY_A));
    run_both_writing(&project, &[], &[]);
    project.store().is_serial(PY_A)
}

#[test]
fn an_old_mark_for_a_folder_is_lifted() {
    for kind in ["wrote", "read", "looked_for"] {
        let cause = format!(r#"{{"clash":{{"path":"shared","kind":"{kind}"}}}}"#);
        assert!(!stays_marked(&cause), "{kind}");
    }
}

#[test]
fn an_old_mark_for_a_file_or_a_listing_stays() {
    assert!(stays_marked(
        r#"{"clash":{"path":"shared/state.txt","kind":"wrote"}}"#
    ));
    assert!(stays_marked(
        r#"{"clash":{"path":"shared","kind":"listed"}}"#
    ));
}

#[test]
fn a_new_mark_for_a_folder_stays() {
    let cause = format!(r#"{{"clash":{{"path":"shared","kind":"wrote","rule":{CLASH_RULE}}}}}"#);
    assert!(stays_marked(&cause));
}
