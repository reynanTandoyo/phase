//! `phase` reads the root, the common directory and HEAD from the files of
//! git. Here every answer is compared with the one of `git` itself.

use phase::git::{Repo, normalize_path};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

/// The trimmed output, or `None` when git fails.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "protocol.file.allow=always", "-C"])
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap().trim().to_owned())
}

fn run(dir: &Path, args: &[&str]) {
    assert!(git(dir, args).is_some(), "git {args:?} failed");
}

/// Compares every answer about `dir` with git.
fn assert_same_as_git(what: &str, dir: &Path) {
    let path = |args: &[&str]| git(dir, args).map(|text| normalize_path(Path::new(&text)));
    let root = path(&["rev-parse", "--show-toplevel"]);
    let repo = Repo::discover(dir).ok();
    assert_eq!(
        repo.as_ref().map(|repo| repo.root()),
        root.as_deref(),
        "{what}"
    );
    let Some(repo) = repo else { return };
    let common = path(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    assert_eq!(Some(repo.common_dir()), common.as_deref(), "{what}");
    let head = git(dir, &["rev-parse", "--verify", "HEAD"]);
    assert_eq!(repo.head_sha().ok(), head, "{what}");
    let branch = git(dir, &["branch", "--show-current"]).unwrap();
    let expected = (!branch.is_empty()).then_some(branch);
    assert_eq!(repo.current_branch().unwrap(), expected, "{what}");
}

#[test]
fn the_files_of_git_say_the_same_as_git() {
    let tmp = TempDir::new().unwrap();
    let main = tmp.path().join("main");
    let sub = main.join("a/b");
    fs::create_dir_all(&sub).unwrap();
    assert_same_as_git("no repository", &main);
    assert_same_as_git("no folder", &tmp.path().join("gone"));

    run(&main, &["init", "-q", "-b", "main"]);
    assert_same_as_git("no commit yet", &main);
    run(&main, &["commit", "-q", "--allow-empty", "-m", "one"]);
    assert_same_as_git("root", &main);
    assert_same_as_git("subfolder", &sub);
    assert_same_as_git("inside .git", &main.join(".git/refs"));

    let linked = tmp.path().join("linked");
    let linked_text = linked.to_str().unwrap();
    run(
        &main,
        &["worktree", "add", "-q", "-b", "topic/x", linked_text],
    );
    run(&linked, &["commit", "-q", "--allow-empty", "-m", "two"]);
    assert_same_as_git("linked worktree", &linked);

    run(&main, &["pack-refs", "--all"]);
    assert_same_as_git("packed refs", &main);
    assert_same_as_git("packed refs, linked worktree", &linked);
    run(&main, &["commit", "-q", "--allow-empty", "-m", "three"]);
    assert_same_as_git("newer than the packed ref", &main);
    run(&main, &["checkout", "-q", "--detach"]);
    assert_same_as_git("detached", &main);

    let bare = tmp.path().join("bare.git");
    run(
        tmp.path(),
        &["init", "-q", "--bare", bare.to_str().unwrap()],
    );
    assert_same_as_git("bare repository", &bare);

    let source = linked.to_str().unwrap();
    run(&main, &["submodule", "--quiet", "add", source, "module"]);
    assert_same_as_git("submodule", &main.join("module"));

    // Not supported, and phase says so.
    let moved = tmp.path().join("moved");
    fs::create_dir(&moved).unwrap();
    run(&main, &["config", "core.worktree", moved.to_str().unwrap()]);
    assert!(Repo::discover(&main).is_err());

    let table = tmp.path().join("table");
    fs::create_dir(&table).unwrap();
    // Git older than 2.45 does not know this storage.
    if git(&table, &["init", "-q", "--ref-format=reftable"]).is_some() {
        run(&table, &["commit", "-q", "--allow-empty", "-m", "one"]);
        assert_same_as_git("reftable", &table);
    }
}
