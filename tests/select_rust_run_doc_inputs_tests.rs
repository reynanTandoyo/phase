#[path = "support/select_rust_run.rs"]
mod support;

use phase::select::rust_run::{DOC_SEARCH_PATTERNS, DocInputs, doc_inputs};
use phase::select::trace::{DigestContext, Observation, digest_all};
use phase::select::{Deps, FileUniverse};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use support::*;
use tempfile::TempDir;

/// Digests `inputs` the way `doc_observations` does: `files` as `Read`,
/// `folders` as `Listed` and `searched` as `Searched` with
/// [`DOC_SEARCH_PATTERNS`].
fn doc_digests(
    inputs: &DocInputs,
    root: &Path,
    universe: &FileUniverse,
) -> BTreeMap<Observation, String> {
    let searched = inputs.searched.iter().flat_map(|folder| {
        DOC_SEARCH_PATTERNS
            .into_iter()
            .map(move |pattern| Observation::Searched {
                folder: folder.clone(),
                pattern: pattern.to_string(),
            })
    });
    let observations: BTreeSet<Observation> = inputs
        .files
        .iter()
        .cloned()
        .map(Observation::Read)
        .chain(inputs.folders.iter().cloned().map(Observation::Listed))
        .chain(searched)
        .collect();
    digest_all(&observations, &DigestContext::new(root, universe)).unwrap()
}

/// Writes a workspace at the repository root with a member package
/// `crates/app`, a `web/` folder, doc sources outside the packages and a
/// non-doc static dependency file.
fn write_root_workspace(root: &Path) -> BTreeMap<String, String> {
    let files = [
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"crates/app\"]\n",
        ),
        (
            "crates/app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("crates/app/src/lib.rs", ""),
        ("crates/app/notes.txt", "package data\n"),
        ("docs/guide.MD", "doc text\n"),
        ("extra/helper.RS", "pub fn helper() {}\n"),
        ("web/app.ts", "export const x = 1;\n"),
        ("web/nested/util.ts", "export const y = 2;\n"),
        ("assets/snippet.txt", "included\n"),
    ];
    let mut entries = BTreeMap::new();
    for (path, content) in files {
        write_file(root, path, content);
        entries.insert(path.to_string(), "blob-1".to_string());
    }
    entries
}

fn universe_from(entries: &BTreeMap<String, String>) -> FileUniverse {
    FileUniverse::from_entries(
        entries
            .iter()
            .map(|(path, blob)| (path.as_str(), blob.as_str())),
    )
}

#[test]
fn root_workspace_excludes_non_doc_files_outside_packages() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let entries = write_root_workspace(root);
    let universe = universe_from(&entries);

    let mut app = make_unit("rust:app:doc", "doc", "app", "");
    app.deps = Deps::Files(BTreeSet::from(["assets/snippet.txt".to_string()]));
    let project = demo_project(vec![app.clone()]);

    let found = doc_inputs(root, &project, &app, &universe, &[], Some(0)).unwrap();
    assert_eq!(found.manifest, "crates/app/Cargo.toml");
    assert_eq!(
        found.files,
        names(&[
            "Cargo.lock",
            "Cargo.toml",
            "assets/snippet.txt",
            "crates/app/Cargo.toml",
            "crates/app/notes.txt",
            "crates/app/src/lib.rs",
            "docs/guide.MD",
            "extra/helper.RS",
        ])
    );
    assert_eq!(found.folders, names(&["crates/app", "crates/app/src"]));
    assert_eq!(found.searched, names(&["", "crates", "docs", "extra"]));
}

#[test]
fn digests_change_for_doc_sources_and_not_for_ts_files() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let mut entries = write_root_workspace(root);
    let universe = universe_from(&entries);

    let mut app = make_unit("rust:app:doc", "doc", "app", "");
    app.deps = Deps::Files(BTreeSet::from(["assets/snippet.txt".to_string()]));
    let project = demo_project(vec![app.clone()]);

    let found = doc_inputs(root, &project, &app, &universe, &[], Some(0)).unwrap();
    let baseline = doc_digests(&found, root, &universe);

    // Changing a .ts file in web/ and adding new .ts files there, in the root
    // and beside an existing .rs file change no digest.
    write_file(root, "web/app.ts", "export const x = 2;\n");
    entries.insert("web/app.ts".to_string(), "blob-2".to_string());
    write_file(root, "web/new.ts", "export const z = 3;\n");
    entries.insert("web/new.ts".to_string(), "blob-1".to_string());
    write_file(root, "extra/new.ts", "export const n = 4;\n");
    entries.insert("extra/new.ts".to_string(), "blob-1".to_string());
    write_file(root, "root.ts", "export const r = 5;\n");
    entries.insert("root.ts".to_string(), "blob-1".to_string());
    assert_eq!(
        doc_digests(&found, root, &universe_from(&entries)),
        baseline
    );

    // A changed .rs or .md file outside the packages changes its digest.
    let mut changed_rs = entries.clone();
    changed_rs.insert("extra/helper.RS".to_string(), "blob-2".to_string());
    assert_ne!(
        doc_digests(&found, root, &universe_from(&changed_rs)),
        baseline
    );

    let mut changed_md = entries.clone();
    changed_md.insert("docs/guide.MD".to_string(), "blob-2".to_string());
    assert_ne!(
        doc_digests(&found, root, &universe_from(&changed_md)),
        baseline
    );

    // Any changed file in a package folder and any static dependency count.
    let mut changed_pkg_file = entries.clone();
    changed_pkg_file.insert("crates/app/notes.txt".to_string(), "blob-2".to_string());
    assert_ne!(
        doc_digests(&found, root, &universe_from(&changed_pkg_file)),
        baseline
    );

    let mut changed_dep = entries.clone();
    changed_dep.insert("assets/snippet.txt".to_string(), "blob-2".to_string());
    assert_ne!(
        doc_digests(&found, root, &universe_from(&changed_dep)),
        baseline
    );

    // A new .rs file beside an existing one changes the searched-folder digest.
    write_file(root, "extra/added.rs", "pub fn added() {}\n");
    let mut added_rs = entries.clone();
    added_rs.insert("extra/added.rs".to_string(), "blob-1".to_string());
    let after_rs = doc_digests(&found, root, &universe_from(&added_rs));
    let rs_search = Observation::Searched {
        folder: "extra".to_string(),
        pattern: "*.rs".to_string(),
    };
    assert_ne!(after_rs.get(&rs_search), baseline.get(&rs_search));
}

#[test]
fn root_package_counts_only_its_src_folder_in_full() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"rootpkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", ""),
        ("src/sub/data.txt", "data\n"),
        ("docs/guide.md", "guide\n"),
        ("web/app.ts", "export const x = 1;\n"),
        ("notes.txt", "top-level non-doc\n"),
    ];
    let mut entries = BTreeMap::new();
    for (path, content) in files {
        write_file(root, path, content);
        entries.insert(path.to_string(), "blob-1".to_string());
    }
    let universe = universe_from(&entries);

    let unit = make_unit("rust:rootpkg:doc", "doc", "rootpkg", "");
    let project = demo_project(vec![unit.clone()]);

    let found = doc_inputs(root, &project, &unit, &universe, &[], Some(0)).unwrap();
    assert_eq!(found.manifest, "Cargo.toml");
    assert_eq!(
        found.files,
        names(&[
            "Cargo.lock",
            "Cargo.toml",
            "docs/guide.md",
            "src/lib.rs",
            "src/sub/data.txt",
        ])
    );
    assert_eq!(found.folders, names(&["src", "src/sub"]));
    assert_eq!(found.searched, names(&["", "docs"]));

    let baseline = doc_digests(&found, root, &universe);

    // A new .ts file in the root or in web/ changes no digest.
    write_file(root, "web/other.ts", "export const y = 2;\n");
    entries.insert("web/other.ts".to_string(), "blob-1".to_string());
    write_file(root, "top.ts", "export const t = 3;\n");
    entries.insert("top.ts".to_string(), "blob-1".to_string());
    assert_eq!(
        doc_digests(&found, root, &universe_from(&entries)),
        baseline
    );

    // Any new file inside src/ counts because src/ is listed in full.
    write_file(root, "src/sub/extra.bin", "bytes");
    let mut added_in_src = entries.clone();
    added_in_src.insert("src/sub/extra.bin".to_string(), "blob-1".to_string());
    let after_src = doc_digests(&found, root, &universe_from(&added_in_src));
    let src_listed = Observation::Listed("src/sub".to_string());
    assert_ne!(after_src.get(&src_listed), baseline.get(&src_listed));
}
