//! Tests for the JS/TS import graph of `phase test-changed` (T-183): test

#[path = "support/select_js.rs"]
mod support;

use phase::select::engine::Reason;
use phase::select::js::JsGraph;
use phase::select::store::PassStore;
use phase::select::{StackGraph, select};
use support::*;

// ---------------------------------------------------------------------------
// With the engine
// ---------------------------------------------------------------------------

#[test]
fn a_changed_dependency_selects_only_the_units_that_reach_it() {
    let before: [(&str, &str); 5] = [
        ("package.json", PKG),
        ("src/a.ts", "export const a = 1;"),
        ("src/b.ts", "export const b = 1;"),
        ("src/a.test.ts", "import { a } from './a';"),
        ("src/b.test.ts", "import { b } from './b.js';"),
    ];
    let (dir, universe) = repo(&before);
    let graph = JsGraph::with_toolchain(NODE);
    let projects = graph.discover(&universe, dir.path()).unwrap();
    let mut store = PassStore::empty(dir.path().join("passes.json"));
    let first = select(&projects, &universe, &[], &[], &store, false);
    assert_eq!(first.selected.len(), 2);
    for choice in &first.selected {
        store.record_result(choice, true, "1111111111", "2026-12-16T20:00:00Z");
    }
    let again = select(&projects, &universe, &[], &[], &store, false);
    assert!(again.selected.is_empty());

    let mut after = before;
    after[2] = ("src/b.ts", "export const b = 2;");
    let (dir2, universe2) = repo(&after);
    let projects2 = graph.discover(&universe2, dir2.path()).unwrap();
    let selection = select(&projects2, &universe2, &[], &[], &store, false);
    assert_eq!(selection.selected_ids(), vec!["js:src/b.test.ts"]);
    assert_eq!(
        selection.selected[0].reason,
        Reason::Changed {
            paths: vec!["src/b.ts".to_string()],
            more: 0
        }
    );
}
