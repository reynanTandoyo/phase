//! Git inspection for `phase`: repository discovery, the shared git common
//! directory, HEAD SHA, dirty and changed paths, stamp freshness and the
//! audit of linked worktrees (DEC-003, DEC-019).
//!
//! The root, the common directory and HEAD are read from the files of git
//! ([`crate::git_files`]); every other query, and every checkout those files
//! cannot explain, goes to the `git` binary. On Windows the child process
//! is started with `CREATE_NO_WINDOW` so no console window flashes up, and
//! all returned paths are normalized so that the main checkout and every
//! linked worktree resolve the exact same `<git-common-dir>/phase/` directory.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::PhaseError;
use crate::git_files;

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Environment variables that would redirect git to another repository than
/// the one named by `-C`. They are removed so a hook or a parent process
/// cannot make `phase` look at the wrong repository.
const GIT_REDIRECT_ENV: [&str; 5] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

/// Largest number of candidate paths for which the line-ending check of
/// [`Repo::stale_paths`] runs (DEC-033). Each path costs two git calls, so a
/// longer change list is reported as it is.
const LINE_ENDING_CHECK_LIMIT: usize = 50;

/// A git checkout: either the main checkout or a linked worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    root: PathBuf,
    common_dir: PathBuf,
}

/// One entry of `git worktree list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Normalized absolute path of the worktree directory.
    pub path: PathBuf,
    /// The commit checked out in the worktree, when git reports one.
    pub head: Option<String>,
    /// The checked-out branch without `refs/heads/`; `None` when detached.
    pub branch: Option<String>,
    /// True for the bare repository entry.
    pub bare: bool,
    /// True when the worktree directory is gone and `git worktree prune` would remove it.
    pub prunable: bool,
}

/// A worktree whose checked-out commits are not yet merged into the target branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmergedWorktree {
    /// Normalized absolute path of the worktree directory.
    pub path: PathBuf,
    /// The checked-out branch; `None` for a detached HEAD.
    pub branch: Option<String>,
    /// The commit that is not contained in the target branch.
    pub head: String,
}

/// The result of [`Repo::rebase_onto`] when git itself did not fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// The checked-out branch now sits on top of the target branch.
    Rebased,
    /// The rebase stopped on these conflicting paths, relative to the work tree
    /// root and sorted. The rebase was aborted again, so the branch and the
    /// work tree are back where they were before it started.
    Conflict(Vec<String>),
}

/// The result of [`Repo::squash_onto`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SquashOutcome {
    /// The checked-out branch now points at this one new commit: HEAD's tree
    /// with the base as its only parent.
    Squashed(String),
    /// HEAD's tree equals the base's tree, so there was nothing of its own to
    /// keep: the checked-out branch now points at the base itself.
    NoChange,
}

/// The result of [`Repo::ff_merge`] when git itself did not fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FfOutcome {
    /// The target branch in the main checkout now points at the branch's commit.
    Merged,
    /// The branch is not a descendant of the target, so git refused to fast-forward.
    /// Nothing changed; the branch has to be rebased first.
    NotFastForward,
    /// Uncommitted changes in the main checkout touch files the merge would
    /// rewrite. Nothing changed; git's message is kept.
    LocalChanges(String),
    /// Another git process holds the index lock of the main checkout. Nothing
    /// changed; git's message is kept. Running the same command again may work.
    Busy(String),
}

impl Repo {
    /// Finds the checkout that contains `dir` (a subdirectory is fine).
    ///
    /// Fails with a `git_error` when `dir` is not inside a work tree, and with
    /// `prereq_missing` when the `git` binary cannot be started.
    pub fn discover(dir: &Path) -> Result<Self, PhaseError> {
        if let Some((root, common_dir)) = git_files::find_checkout(&normalize_path(dir)) {
            return Ok(Self {
                root: normalize_path(&root),
                common_dir: normalize_path(&common_dir),
            });
        }
        let top =
            run_text(dir, &["rev-parse", "--show-toplevel"]).map_err(|error| match error {
                PhaseError::PrereqMissing { .. } => error,
                other => PhaseError::git_error(format!(
                    "{} is not inside a git work tree ({})",
                    dir.display(),
                    other
                ))
                .with_hint("run phase inside a git checkout, or run `git init` first"),
            })?;
        let root = normalize_path(Path::new(&top));
        let common_dir = resolve_common_dir(&root)?;
        Ok(Self { root, common_dir })
    }

    /// Normalized absolute path of this checkout's work tree root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Normalized absolute path of the git common directory, which the main
    /// checkout and all linked worktrees share.
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// The shared `<git-common-dir>/phase/` directory that holds state, lock
    /// and journal. It is the same path for the main checkout and every
    /// linked worktree.
    pub fn phase_dir(&self) -> PathBuf {
        self.common_dir.join("phase")
    }

    /// The full SHA of HEAD. Fails when the repository has no commit yet.
    pub fn head_sha(&self) -> Result<String, PhaseError> {
        if let Some(sha) = git_files::head_sha(&self.root, &self.common_dir) {
            return Ok(sha);
        }
        let sha = run_text(&self.root, &["rev-parse", "--verify", "HEAD"]).map_err(|error| {
            PhaseError::git_error(format!("cannot resolve HEAD ({error})"))
                .with_hint("make at least one commit first")
        })?;
        check_sha(&sha)?;
        Ok(sha)
    }

    /// The checked-out branch name, or `None` when HEAD is detached.
    pub fn current_branch(&self) -> Result<Option<String>, PhaseError> {
        if let Some(branch) = git_files::current_branch(&self.root) {
            return Ok(branch);
        }
        let name = run_text(&self.root, &["branch", "--show-current"])?;
        Ok(if name.is_empty() { None } else { Some(name) })
    }

    /// Paths that differ from HEAD in this work tree: modified, staged,
    /// deleted and untracked files. Paths are relative to the work tree root,
    /// use `/`, and are sorted and unique. Both sides of a rename are listed.
    pub fn dirty_paths(&self) -> Result<Vec<String>, PhaseError> {
        let raw = run_bytes(
            &self.root,
            &["status", "--porcelain", "-z", "--untracked-files=all"],
        )?;
        Ok(parse_status_z(&raw))
    }

    /// Paths that changed between `from_sha` and HEAD
    /// (`git diff --name-only <from_sha> HEAD`), sorted and unique.
    pub fn changed_paths(&self, from_sha: &str) -> Result<Vec<String>, PhaseError> {
        check_sha(from_sha)?;
        let range = format!("{from_sha}^{{commit}}");
        let raw = run_bytes(
            &self.root,
            &["diff", "--name-only", "-z", &range, "HEAD", "--"],
        )?;
        Ok(split_nul_paths(&raw))
    }

    /// The paths that make a stamp taken at `stamp_sha` stale: everything
    /// dirty now plus everything committed since, minus the paths under
    /// `clean_ignore`. A path that differs from its version at `stamp_sha`
    /// only in line endings is not a change (DEC-033); that check runs only
    /// when at most [`LINE_ENDING_CHECK_LIMIT`] candidates are left. An empty
    /// result means the stamp is fresh (DEC-019).
    pub fn stale_paths(
        &self,
        stamp_sha: &str,
        clean_ignore: &[String],
    ) -> Result<Vec<String>, PhaseError> {
        let changed = self.changed_paths(stamp_sha)?;
        let dirty = self.dirty_paths()?;
        let mut paths: BTreeSet<String> = changed
            .into_iter()
            .chain(dirty)
            .filter(|path| !is_clean_ignored(path, clean_ignore))
            .collect();
        if paths.len() <= LINE_ENDING_CHECK_LIMIT {
            paths.retain(|path| !self.differs_only_in_line_endings(stamp_sha, path));
        }
        Ok(paths.into_iter().collect())
    }

    /// True when `path` existed at `stamp_sha` and its work-tree content
    /// differs from that version only in line endings (DEC-033). Any git
    /// failure answers false, so the path stays listed (fail closed).
    fn differs_only_in_line_endings(&self, stamp_sha: &str, path: &str) -> bool {
        let object = format!("{stamp_sha}:{path}");
        self.git_exits_zero(&["cat-file", "-e", &object])
            && self.git_exits_zero(&[
                "--literal-pathspecs",
                "diff",
                "--quiet",
                "--ignore-cr-at-eol",
                stamp_sha,
                "--",
                path,
            ])
    }

    /// Runs git in this work tree and returns true only when it exits 0.
    /// A git that cannot be started counts as a failure.
    fn git_exits_zero(&self, args: &[&str]) -> bool {
        matches!(run_raw(&self.root, args), Ok(out) if out.code == Some(0))
    }

    /// True when a stamp taken at `stamp_sha` is still fresh: the work tree
    /// has no dirty path and no commit since `stamp_sha` touched a path
    /// outside `clean_ignore`. A line-ending-only difference from the stamp
    /// is not a change (DEC-033). Fails closed: when git cannot answer
    /// (unknown SHA, git error) the stamp counts as stale. Use
    /// [`Repo::stale_paths`] to see the reason.
    pub fn is_fresh(&self, stamp_sha: &str, clean_ignore: &[String]) -> bool {
        self.stale_paths(stamp_sha, clean_ignore)
            .map(|paths| paths.is_empty())
            .unwrap_or(false)
    }

    /// All worktrees of the repository, the main checkout first.
    pub fn worktrees(&self) -> Result<Vec<Worktree>, PhaseError> {
        let text = run_text(&self.root, &["worktree", "list", "--porcelain"])?;
        let mut worktrees = parse_worktree_list(&text);
        for worktree in &mut worktrees {
            worktree.path = normalize_path(&worktree.path);
        }
        Ok(worktrees)
    }

    /// Worktrees whose checked-out commit is not an ancestor of `target`
    /// (usually the target branch, such as `main`). A worktree that has
    /// `target` itself checked out, a bare entry and a worktree without any
    /// commit are not reported.
    pub fn unmerged_worktree_branches(
        &self,
        target: &str,
    ) -> Result<Vec<UnmergedWorktree>, PhaseError> {
        reject_option_like(target, "target branch")?;
        let mut unmerged = Vec::new();
        for worktree in self.worktrees()? {
            if worktree.bare || worktree.branch.as_deref() == Some(target) {
                continue;
            }
            let Some(head) = worktree.head else {
                continue;
            };
            if head.chars().all(|c| c == '0') {
                continue;
            }
            let out = run_raw(&self.root, &["merge-base", "--is-ancestor", &head, target])?;
            match out.code {
                Some(0) => {}
                Some(1) => unmerged.push(UnmergedWorktree {
                    path: worktree.path,
                    branch: worktree.branch,
                    head,
                }),
                _ => return Err(command_error(&["merge-base", "--is-ancestor"], &out)),
            }
        }
        Ok(unmerged)
    }

    /// Number of commits reachable from HEAD that `target` does not have
    /// (`git rev-list --count <target>..HEAD`).
    pub fn commits_ahead(&self, target: &str) -> Result<u64, PhaseError> {
        reject_option_like(target, "target branch")?;
        let range = format!("{target}..HEAD");
        let text = run_text(&self.root, &["rev-list", "--count", &range])?;
        text.parse::<u64>().map_err(|err| {
            PhaseError::git_error(format!(
                "`git rev-list --count` returned `{text}`, not a commit count: {err}"
            ))
        })
    }

    /// The merge commits reachable from HEAD that `target` does not have
    /// (`git rev-list --merges <target>..HEAD`), newest first. A task branch
    /// that merged the target into itself has at least one (GitHub #23).
    pub fn merge_commits_since(&self, target: &str) -> Result<Vec<String>, PhaseError> {
        reject_option_like(target, "target branch")?;
        let range = format!("{target}..HEAD");
        let text = run_text(&self.root, &["rev-list", "--merges", &range])?;
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// The best common ancestor of `a` and `b` (`git merge-base <a> <b>`) as a
    /// full SHA. Fails when the two have no common ancestor.
    pub fn merge_base(&self, a: &str, b: &str) -> Result<String, PhaseError> {
        reject_option_like(a, "revision")?;
        reject_option_like(b, "revision")?;
        let sha = run_text(&self.root, &["merge-base", a, b])?;
        check_sha(&sha)?;
        Ok(sha)
    }

    /// The full SHA of the commit that `rev` names
    /// (`git rev-parse --verify <rev>^{commit}`).
    pub fn commit_sha(&self, rev: &str) -> Result<String, PhaseError> {
        reject_option_like(rev, "commit")?;
        let spec = format!("{rev}^{{commit}}");
        let sha = run_text(&self.root, &["rev-parse", "--verify", &spec])?;
        check_sha(&sha)?;
        Ok(sha)
    }

    /// True when `descendant` contains `ancestor`; a commit contains itself
    /// (`git merge-base --is-ancestor <ancestor> <descendant>`).
    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, PhaseError> {
        reject_option_like(ancestor, "revision")?;
        reject_option_like(descendant, "revision")?;
        let args = ["merge-base", "--is-ancestor", ancestor, descendant];
        let out = run_raw(&self.root, &args)?;
        match out.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(command_error(&["merge-base", "--is-ancestor"], &out)),
        }
    }

    /// Every path that differs between the commits `from` and `to`, sorted and
    /// unique. A rename counts as a deleted and an added path, so both sides
    /// are listed.
    pub fn paths_between(&self, from: &str, to: &str) -> Result<Vec<String>, PhaseError> {
        reject_option_like(from, "revision")?;
        reject_option_like(to, "revision")?;
        let raw = run_bytes(
            &self.root,
            &["diff", "--name-only", "--no-renames", "-z", from, to, "--"],
        )?;
        Ok(split_nul_paths(&raw))
    }

    /// Moves the checked-out branch, the index and the work tree to `commit`
    /// (`git reset --keep`). git refuses when that would overwrite a local change.
    pub fn move_branch_to(&self, commit: &str) -> Result<(), PhaseError> {
        check_sha(commit)?;
        // `reset --keep` also refuses a file that was only rewritten with the same
        // content. The refresh exits 1 for a real change, which the reset reports.
        run_raw(&self.root, &["update-index", "-q", "--refresh"])?;
        run_bytes(&self.root, &["reset", "-q", "--keep", commit])?;
        Ok(())
    }

    /// The subjects of the commits reachable from HEAD that `target` does not
    /// have, without merge commits, oldest first
    /// (`git log --no-merges --reverse --format=%s <target>..HEAD`).
    pub fn own_commit_subjects(&self, target: &str) -> Result<Vec<String>, PhaseError> {
        reject_option_like(target, "target branch")?;
        let range = format!("{target}..HEAD");
        let text = run_text(
            &self.root,
            &[
                "log",
                "--no-merges",
                "--reverse",
                "--no-color",
                "--format=%s",
                &range,
                "--",
            ],
        )?;
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// True when the commits `a` and `b` have the same tree, so they hold the
    /// same files with the same content.
    pub fn same_tree(&self, a: &str, b: &str) -> Result<bool, PhaseError> {
        Ok(self.tree_of(a)? == self.tree_of(b)?)
    }

    /// The tree object of the commit `rev` (`git rev-parse --verify <rev>^{tree}`).
    fn tree_of(&self, rev: &str) -> Result<String, PhaseError> {
        reject_option_like(rev, "revision")?;
        let spec = format!("{rev}^{{tree}}");
        let sha = run_text(&self.root, &["rev-parse", "--verify", &spec])?;
        check_sha(&sha)?;
        Ok(sha)
    }

    /// Replaces the commits of the checked-out branch since `base` with one
    /// commit that has HEAD's tree, `base` as its only parent and `message`
    /// (`git commit-tree HEAD^{tree} -p <base> -m <message>`), and moves the
    /// branch to it with `git reset --soft`. The index and the work tree already
    /// hold that tree, so they stay as they are. When HEAD's tree equals the
    /// tree of `base`, no commit is made and the branch moves to `base` itself
    /// ([`SquashOutcome::NoChange`]). Used by `phase land` for a branch that
    /// merged its target (DEC-061).
    pub fn squash_onto(&self, base: &str, message: &str) -> Result<SquashOutcome, PhaseError> {
        reject_option_like(base, "base commit")?;
        if message.trim().is_empty() {
            return Err(PhaseError::git_error(
                "the squashed commit needs a non-empty message",
            ));
        }
        let spec = format!("{base}^{{commit}}");
        let base_sha = run_text(&self.root, &["rev-parse", "--verify", &spec])?;
        check_sha(&base_sha)?;
        if self.same_tree("HEAD", &base_sha)? {
            run_bytes(&self.root, &["reset", "-q", "--soft", &base_sha])?;
            return Ok(SquashOutcome::NoChange);
        }
        let sha = run_text(
            &self.root,
            &["commit-tree", "HEAD^{tree}", "-p", &base_sha, "-m", message],
        )?;
        check_sha(&sha)?;
        run_bytes(&self.root, &["reset", "-q", "--soft", &sha])?;
        Ok(SquashOutcome::Squashed(sha))
    }

    /// Creates an empty commit on HEAD with `message`
    /// (`git commit --allow-empty -m <message>`), using the configured identity
    /// of this work tree.
    pub fn commit_empty(&self, message: &str) -> Result<(), PhaseError> {
        run_bytes(&self.root, &["commit", "--allow-empty", "-m", message])?;
        Ok(())
    }

    /// Rebases the branch checked out in this work tree onto `target`
    /// (`git rebase <target>`). When the rebase stops on conflicts, the
    /// conflicting paths are returned and the rebase is aborted, so the branch
    /// and the work tree are left as they were. Any other failure, such as a
    /// dirty work tree or an unknown target, is a `git_error` with git's message.
    pub fn rebase_onto(&self, target: &str) -> Result<RebaseOutcome, PhaseError> {
        reject_option_like(target, "target branch")?;
        let rebase = run_raw(&self.root, &["rebase", target])?;
        if rebase.code == Some(0) {
            return Ok(RebaseOutcome::Rebased);
        }
        // The unmerged paths exist only while the rebase is in progress, so
        // they are read before the abort clears them.
        let conflicted = run_bytes(
            &self.root,
            &["diff", "--name-only", "--diff-filter=U", "-z"],
        );
        if let Ok(raw) = &conflicted {
            let files = split_nul_paths(raw);
            if !files.is_empty() {
                let aborted = run_raw(&self.root, &["rebase", "--abort"])?;
                if aborted.code != Some(0) {
                    return Err(command_error(&["rebase", "--abort"], &aborted));
                }
                return Ok(RebaseOutcome::Conflict(files));
            }
        }
        // Not a conflict: the rebase may never have started, so the abort only
        // tidies up a rebase that did start and its result does not matter.
        let _ = run_raw(&self.root, &["rebase", "--abort"]);
        Err(command_error(&["rebase"], &rebase))
    }

    /// Fast-forwards `branch` into the checked-out target of the main checkout
    /// (`git merge --ff-only <branch>`, run in this work tree). Git's refusals
    /// are returned as [`FfOutcome`] variants; any other failure is a
    /// `git_error` with git's message.
    pub fn ff_merge(&self, branch: &str) -> Result<FfOutcome, PhaseError> {
        reject_option_like(branch, "branch")?;
        let merge = run_raw(&self.root, &["merge", "--ff-only", branch])?;
        if merge.code == Some(0) {
            return Ok(FfOutcome::Merged);
        }
        let stderr = &merge.stderr;
        if stderr.contains("Not possible to fast-forward")
            || stderr.contains("not possible to fast-forward")
        {
            Ok(FfOutcome::NotFastForward)
        } else if stderr.contains("would be overwritten") {
            Ok(FfOutcome::LocalChanges(stderr.clone()))
        } else if stderr.contains("index.lock") {
            Ok(FfOutcome::Busy(stderr.clone()))
        } else {
            Err(command_error(&["merge", "--ff-only"], &merge))
        }
    }

    /// The upstream of `branch` as `(remote, remote branch)`, such as
    /// `("origin", "main")`, from `git rev-parse <branch>@{upstream}`. `None`
    /// when the branch has no upstream or git cannot answer.
    pub fn upstream(&self, branch: &str) -> Option<(String, String)> {
        reject_option_like(branch, "branch").ok()?;
        let spec = format!("{branch}@{{upstream}}");
        let text = run_text(
            &self.root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", &spec],
        )
        .ok()?;
        let (remote, remote_branch) = text.split_once('/')?;
        if remote.is_empty() || remote_branch.is_empty() {
            return None;
        }
        Some((remote.to_string(), remote_branch.to_string()))
    }

    /// Pushes `branch` to `remote` (`git push <remote> <branch>`, run in this
    /// work tree). On failure the error is the last non-empty line git printed.
    pub fn push(&self, remote: &str, branch: &str) -> Result<(), String> {
        reject_option_like(remote, "remote").map_err(|error| error.to_string())?;
        reject_option_like(branch, "branch").map_err(|error| error.to_string())?;
        let out =
            run_raw(&self.root, &["push", remote, branch]).map_err(|error| error.to_string())?;
        if out.code == Some(0) {
            return Ok(());
        }
        Err(out
            .stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("git push failed")
            .to_string())
    }
}

/// Resolves a path to one canonical spelling so equal places compare equal.
///
/// The path is canonicalized (symlinks, `..`, 8.3 short names and drive
/// letter case are resolved); on Windows the `\\?\` verbatim prefix that
/// `fs::canonicalize` adds is removed. A path that does not exist is only
/// cleaned up lexically.
pub fn normalize_path(path: &Path) -> PathBuf {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.components().collect());
    if cfg!(windows)
        && let Some(text) = resolved.to_str()
    {
        return PathBuf::from(clean_windows_path(text));
    }
    resolved
}

/// Removes the verbatim prefix from a Windows path and upper-cases the drive letter.
fn clean_windows_path(path: &str) -> String {
    let stripped = if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        if has_drive_prefix(rest) {
            rest.to_string()
        } else {
            path.to_string()
        }
    } else {
        path.to_string()
    };
    if has_drive_prefix(&stripped) {
        let mut chars = stripped.chars();
        if let Some(letter) = chars.next() {
            return format!("{}{}", letter.to_ascii_uppercase(), chars.as_str());
        }
    }
    stripped
}

/// True for paths that start with a drive letter and a colon, such as `C:\`.
fn has_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// True when `path` (relative to the repository root, `/` separated) is one
/// of the `clean_ignore` entries or lies under one.
///
/// An entry is a file name or a directory. `TODO.md` matches exactly
/// `TODO.md`; `DOSSIER/` and `DOSSIER` both match everything below the
/// `DOSSIER` directory. Entries never match by substring, so `TODO.md` does
/// not match `docs/TODO.md` or `TODO.md.bak`.
pub fn is_clean_ignored(path: &str, clean_ignore: &[String]) -> bool {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./");
    clean_ignore.iter().any(|entry| {
        let entry = entry.replace('\\', "/");
        let entry = entry.trim_start_matches("./").trim_end_matches('/');
        if entry.is_empty() {
            return false;
        }
        path == entry
            || path
                .strip_prefix(entry)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Finds the absolute, normalized git common directory of the checkout at `root`.
fn resolve_common_dir(root: &Path) -> Result<PathBuf, PhaseError> {
    let printed = match run_text(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ) {
        Ok(text) => text,
        // Git older than 2.31 does not know --path-format and may print a path
        // relative to the root, which is the directory git runs in.
        Err(PhaseError::PrereqMissing { details }) => {
            return Err(PhaseError::PrereqMissing { details });
        }
        Err(_) => run_text(root, &["rev-parse", "--git-common-dir"])?,
    };
    let path = Path::new(&printed);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    Ok(normalize_path(&absolute))
}

/// Parses `git status --porcelain -z` output into sorted, unique paths.
fn parse_status_z(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let mut parts = text.split('\0');
    let mut paths = BTreeSet::new();
    while let Some(entry) = parts.next() {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        paths.insert(path.to_string());
        // A rename or copy is followed by one more entry: the original path.
        if (code.contains('R') || code.contains('C'))
            && let Some(original) = parts.next()
            && !original.is_empty()
        {
            paths.insert(original.to_string());
        }
    }
    paths.into_iter().collect()
}

/// Splits NUL-separated path output into sorted, unique paths.
fn split_nul_paths(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let paths: BTreeSet<String> = text
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();
    paths.into_iter().collect()
}

/// Parses `git worktree list --porcelain` output. Paths are left as git printed them.
fn parse_worktree_list(text: &str) -> Vec<Worktree> {
    let mut worktrees = Vec::new();
    let mut current: Option<Worktree> = None;
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            worktrees.extend(current.take());
            current = Some(Worktree {
                path: PathBuf::from(path),
                head: None,
                branch: None,
                bare: false,
                prunable: false,
            });
            continue;
        }
        let Some(worktree) = current.as_mut() else {
            continue;
        };
        if let Some(head) = line.strip_prefix("HEAD ") {
            worktree.head = Some(head.trim().to_string());
        } else if let Some(branch) = line.strip_prefix("branch ") {
            let branch = branch.trim();
            worktree.branch = Some(
                branch
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch)
                    .to_string(),
            );
        } else if line == "bare" {
            worktree.bare = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            worktree.prunable = true;
        }
    }
    worktrees.extend(current);
    worktrees
}

/// Accepts a hex object name of 4 to 64 characters, so nothing else can reach git as an argument.
fn check_sha(sha: &str) -> Result<(), PhaseError> {
    let valid = (4..=64).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit());
    if valid {
        Ok(())
    } else {
        Err(PhaseError::git_error(format!(
            "`{sha}` is not a valid commit SHA"
        )))
    }
}

/// Refuses values that git would read as an option.
fn reject_option_like(value: &str, what: &str) -> Result<(), PhaseError> {
    if value.is_empty() || value.starts_with('-') {
        Err(PhaseError::git_error(format!(
            "`{value}` is not a valid {what}"
        )))
    } else {
        Ok(())
    }
}

/// The result of one git invocation, whatever its exit status.
struct GitOutput {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

/// Runs `git -C <dir> <args>` and returns its output without judging the exit status.
fn run_raw(dir: &Path, args: &[&str]) -> Result<GitOutput, PhaseError> {
    let mut command = Command::new("git");
    command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    for name in GIT_REDIRECT_ENV {
        command.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            PhaseError::prereq_missing("git is not installed or not on PATH")
                .with_hint("install git and make sure `git` runs in a terminal")
        } else {
            PhaseError::from(error)
        }
    })?;
    Ok(GitOutput {
        code: output.status.code(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    })
}

/// Builds the error for a git command that exited with a failure status.
fn command_error(args: &[&str], out: &GitOutput) -> PhaseError {
    let status = out
        .code
        .map_or_else(|| "was killed".to_string(), |c| format!("exited with {c}"));
    let name = args.first().copied().unwrap_or("");
    let detail = if out.stderr.is_empty() {
        String::new()
    } else {
        format!(": {}", out.stderr)
    };
    PhaseError::git_error(format!("`git {name}` {status}{detail}"))
}

/// Runs git and returns stdout; a failure status becomes a `git_error`.
fn run_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, PhaseError> {
    let out = run_raw(dir, args)?;
    if out.code == Some(0) {
        Ok(out.stdout)
    } else {
        Err(command_error(args, &out))
    }
}

/// Runs git and returns trimmed stdout as text.
fn run_text(dir: &Path, args: &[&str]) -> Result<String, PhaseError> {
    let bytes = run_bytes(dir, args)?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ignore(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|entry| (*entry).to_string()).collect()
    }

    #[test]
    fn status_parses_modified_untracked_and_staged() {
        let raw = b" M src/lib.rs\0?? new file.txt\0A  staged.txt\0";
        assert_eq!(
            parse_status_z(raw),
            vec!["new file.txt", "src/lib.rs", "staged.txt"]
        );
    }

    #[test]
    fn status_lists_both_sides_of_a_rename() {
        let raw = b"R  src/core.rs\0src/lib.rs\0 M other.rs\0";
        assert_eq!(
            parse_status_z(raw),
            vec!["other.rs", "src/core.rs", "src/lib.rs"]
        );
    }

    #[test]
    fn status_of_a_clean_tree_is_empty() {
        assert!(parse_status_z(b"").is_empty());
    }

    #[test]
    fn nul_paths_are_sorted_and_unique() {
        assert_eq!(split_nul_paths(b"b.rs\0a.rs\0b.rs\0"), vec!["a.rs", "b.rs"]);
        assert!(split_nul_paths(b"").is_empty());
    }

    #[test]
    fn worktree_list_is_parsed() {
        let text = "worktree /repo/main\nHEAD aaaa1111\nbranch refs/heads/main\n\n\
                    worktree /repo/wt\nHEAD bbbb2222\nbranch refs/heads/feature/x\n\n\
                    worktree /repo/det\nHEAD cccc3333\ndetached\n\n\
                    worktree /repo/gone\nHEAD dddd4444\nbranch refs/heads/old\nprunable gitdir file points to non-existent location\n";
        let worktrees = parse_worktree_list(text);
        assert_eq!(worktrees.len(), 4);
        assert_eq!(worktrees[0].branch.as_deref(), Some("main"));
        assert_eq!(worktrees[0].head.as_deref(), Some("aaaa1111"));
        assert_eq!(worktrees[1].branch.as_deref(), Some("feature/x"));
        assert_eq!(worktrees[2].branch, None);
        assert!(!worktrees[2].prunable);
        assert!(worktrees[3].prunable);
        assert!(worktrees.iter().all(|worktree| !worktree.bare));
    }

    #[test]
    fn worktree_list_marks_a_bare_entry() {
        let worktrees = parse_worktree_list("worktree /repo.git\nbare\n");
        assert_eq!(worktrees.len(), 1);
        assert!(worktrees[0].bare);
        assert_eq!(worktrees[0].head, None);
    }

    #[test]
    fn clean_ignore_matches_files_and_directories() {
        let entries = ignore(&["TODO.md", "TODO-archive.md", "DOSSIER/"]);
        assert!(is_clean_ignored("TODO.md", &entries));
        assert!(is_clean_ignored("TODO-archive.md", &entries));
        assert!(is_clean_ignored("DOSSIER/decisions/DEC-001.md", &entries));
        assert!(is_clean_ignored("DOSSIER/x", &entries));
    }

    #[test]
    fn clean_ignore_does_not_match_by_substring() {
        let entries = ignore(&["TODO.md", "DOSSIER/"]);
        assert!(!is_clean_ignored("docs/TODO.md", &entries));
        assert!(!is_clean_ignored("TODO.md.bak", &entries));
        assert!(!is_clean_ignored("DOSSIER2/x.md", &entries));
        assert!(!is_clean_ignored("src/DOSSIER/x.md", &entries));
        assert!(!is_clean_ignored("src/lib.rs", &entries));
    }

    #[test]
    fn clean_ignore_directory_without_slash_and_odd_separators() {
        let entries = ignore(&["DOSSIER", ".\\notes\\"]);
        assert!(is_clean_ignored("DOSSIER/a.md", &entries));
        assert!(is_clean_ignored("notes/a.md", &entries));
        assert!(!is_clean_ignored("DOSSIER", &ignore(&[""])));
    }

    #[test]
    fn empty_clean_ignore_matches_nothing() {
        assert!(!is_clean_ignored("TODO.md", &[]));
        assert!(!is_clean_ignored("TODO.md", &ignore(&["", "/"])));
    }

    #[test]
    fn windows_verbatim_prefix_is_removed() {
        assert_eq!(clean_windows_path(r"\\?\C:\Users\x"), r"C:\Users\x");
        assert_eq!(clean_windows_path(r"\\?\c:\Users\x"), r"C:\Users\x");
        assert_eq!(clean_windows_path(r"c:\Users\x"), r"C:\Users\x");
        assert_eq!(
            clean_windows_path(r"\\?\UNC\server\share\dir"),
            r"\\server\share\dir"
        );
        assert_eq!(clean_windows_path("/home/x"), "/home/x");
    }

    #[test]
    fn sha_check_accepts_hex_only() {
        assert!(check_sha("deadbeef").is_ok());
        assert!(check_sha(&"a".repeat(40)).is_ok());
        assert!(check_sha(&"a".repeat(64)).is_ok());
        assert!(check_sha("abc").is_err());
        assert!(check_sha(&"a".repeat(65)).is_err());
        assert!(check_sha("--output=x").is_err());
        assert!(check_sha("zzzzzzzz").is_err());
    }

    #[test]
    fn option_like_values_are_rejected() {
        assert!(reject_option_like("main", "branch").is_ok());
        assert!(reject_option_like("-x", "branch").is_err());
        assert!(reject_option_like("", "branch").is_err());
    }
}
