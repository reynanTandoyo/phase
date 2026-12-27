//! No test file grows large again (T-405).

use std::fs;
use std::path::Path;

/// Small files run side by side, and a change selects few of them.
const MAX_LINES: usize = 500;

/// The files in `dir` with more than [`MAX_LINES`] lines, each with its length.
fn large_files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).expect("read the folder") {
        let path = entry.expect("an entry").path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let lines = fs::read_to_string(&path).expect("a file").lines().count();
            if lines > MAX_LINES {
                found.push(format!("{}: {lines} lines", path.display()));
            }
        }
    }
    found
}

#[test]
fn no_test_file_has_more_than_500_lines() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    for dir in [tests.clone(), tests.join("support")] {
        let large = large_files(&dir);
        assert!(large.is_empty(), "split these by topic: {large:#?}");
    }
}

#[test]
fn a_file_with_501_lines_is_named() {
    let dir = tempfile::tempdir().expect("a folder");
    fs::write(dir.path().join("fits.rs"), "//\n".repeat(500)).expect("write");
    fs::write(dir.path().join("large.rs"), "//\n".repeat(501)).expect("write");
    let large = large_files(dir.path());
    assert_eq!(large.len(), 1);
    assert!(large[0].ends_with("large.rs: 501 lines"), "{large:?}");
}
