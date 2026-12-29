//! Reads what one `cargo test --workspace --doc --no-fail-fast` says about each
//! package (T-481, FND-079).
//!
//! One call for all selected doc units compiles a shared crate once, not again
//! for each package. Its output is text for people, so [`doc_results`] gives a
//! result only when everything in it fits together; else the caller runs the
//! units one by one. Nothing here starts a program.

use std::collections::BTreeSet;

/// A library of the workspace whose doc tests cargo runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocLibrary {
    /// The name of its package.
    pub package: String,
    /// The crate name of the library.
    pub crate_name: String,
    /// The folder of the package relative to the workspace, with `/`; empty for
    /// the workspace folder itself.
    pub folder: String,
}

/// What the call says about one doc unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocResult {
    /// True when no doc test of the package failed.
    pub passed: bool,
    /// How many doc tests the package has.
    pub doc_tests: usize,
}

/// The result of the doc unit of each package in `selected`, in that order.
///
/// `libraries` are all libraries of the workspace with doc tests, also those of
/// packages that are not selected: the call runs them too. `stdout`, `stderr` and
/// `success` are what the call printed and whether it succeeded.
///
/// `None` when a result is not certain:
///
/// - a selected package has no `Doc-tests` line (nothing ran, such as after a
///   compiler error), or a line names an unknown library or one twice;
/// - two libraries have the same crate name;
/// - there are not as many test lines as the `running N tests` lines say;
/// - a test line lies in no package folder;
/// - cargo failed and names no package, or it succeeded and names one;
/// - a test failed in the folder of a package that cargo does not name;
/// - a library took over a source file from the folder of another package
///   (`#[path]`), so that its doc tests look like those of the other one. Each
///   library prints a block of its own, also for no tests: then a block holds
///   tests of two packages, or fewer blocks are empty than packages have no test.
pub fn doc_results(
    selected: &[&str],
    libraries: &[DocLibrary],
    stdout: &str,
    stderr: &str,
    success: bool,
) -> Option<Vec<DocResult>> {
    if has_same_crate_name(libraries) {
        return None;
    }
    let mut ran = BTreeSet::new();
    let mut failed = BTreeSet::new();
    for line in stderr.lines().map(without_colors) {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("Doc-tests ") {
            let name = crate_name(name.trim());
            let library = libraries
                .iter()
                .find(|library| crate_name(&library.crate_name) == name)?;
            if !ran.insert(library.package.as_str()) {
                return None;
            }
        } else if line.starts_with("error: doctest failed") {
            let package = failed_package(line)?;
            let library = libraries
                .iter()
                .find(|library| library.package == package)?;
            failed.insert(library.package.as_str());
        }
    }
    if success != failed.is_empty() {
        return None;
    }

    // How many tests each block announces, and the packages of those it lists.
    let mut blocks: Vec<(usize, Vec<&str>)> = Vec::new();
    for line in stdout.lines().map(without_colors) {
        let line = line.trim();
        if let Some(count) = announced_tests(line) {
            blocks.push((count, Vec::new()));
        } else if let Some((name, outcome)) = test_line(line) {
            let package = owner(libraries, name)?;
            if outcome.starts_with("FAILED") && !failed.contains(package) {
                return None;
            }
            blocks.last_mut()?.1.push(package);
        }
    }
    let fits = |(count, tests): &(usize, Vec<&str>)| {
        tests.len() == *count && tests.windows(2).all(|pair| pair[0] == pair[1])
    };
    let tests_of = |package: &str| -> usize {
        let blocks = blocks.iter().map(|(_, tests)| tests);
        blocks
            .filter(|tests| tests.first() == Some(&package))
            .map(Vec::len)
            .sum()
    };
    let without_tests = ran.iter().filter(|package| tests_of(package) == 0).count();
    let empty_blocks = blocks.iter().filter(|(count, _)| *count == 0).count();
    if !blocks.iter().all(fits) || empty_blocks < without_tests {
        return None;
    }

    selected
        .iter()
        .map(|package| {
            ran.contains(package).then(|| DocResult {
                passed: !failed.contains(package),
                doc_tests: tests_of(package),
            })
        })
        .collect()
}

/// True when two of `libraries` have the same crate name, so that a `Doc-tests`
/// line does not say which one it means.
pub fn has_same_crate_name(libraries: &[DocLibrary]) -> bool {
    let mut names = BTreeSet::new();
    !libraries
        .iter()
        .all(|library| names.insert(crate_name(&library.crate_name)))
}

/// Older versions of cargo name a library like its package, with `-`.
fn crate_name(name: &str) -> String {
    name.replace('-', "_")
}

/// The package in ``error: doctest failed, to rerun pass `-p <package> --doc` ``.
fn failed_package(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once("`-p ")?;
    let (package, _) = rest.split_once(" --doc`")?;
    Some(package)
}

/// The number in `running N tests`.
fn announced_tests(line: &str) -> Option<usize> {
    let rest = line.strip_prefix("running ")?;
    let count = rest
        .strip_suffix(" tests")
        .or_else(|| rest.strip_suffix(" test"))?;
    count.parse().ok()
}

/// The name and the outcome in `test <path> - <item> (line n) ... ok`.
fn test_line(line: &str) -> Option<(&str, &str)> {
    line.strip_prefix("test ")?.split_once(" ... ")
}

/// The package of `libraries` with the deepest folder that the doc test `name`
/// lies in.
fn owner<'a>(libraries: &'a [DocLibrary], name: &str) -> Option<&'a str> {
    let path = name.replace('\\', "/");
    // Only a path relative to the workspace says in which package it lies.
    let is_drive = path.as_bytes().get(1) == Some(&b':');
    if is_drive || path.starts_with('/') || path.starts_with("../") {
        return None;
    }
    libraries
        .iter()
        .filter(|library| {
            library.folder.is_empty()
                || path
                    .strip_prefix(library.folder.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|library| library.folder.len())
        .map(|library| library.package.as_str())
}

/// `line` without the color codes (`ESC [ ... m`) of cargo and rustdoc.
fn without_colors(line: &str) -> String {
    let mut parts = line.split("\u{1b}[");
    let mut plain = parts.next().unwrap_or_default().to_string();
    for part in parts {
        plain.push_str(part.split_once('m').map_or(part, |(_, rest)| rest));
    }
    plain
}
