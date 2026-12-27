//! The file universe of a checkout and the ignore list (T-178).
//!
//! The universe is every tracked and every untracked, not ignored file that
//! one call of `git ls-files` lists (each start of git costs 15 to 40 ms),
//! minus the deleted ones and the `__pycache__` ones (PEP 3147: compiled
//! output, never an input), each with its git blob id. A clean tracked file
//! takes its id from the index; a modified, conflicted or
//! untracked file is hashed with `git hash-object --stdin-paths`, which
//! applies the same clean filters (such as line-ending conversion) that `git
//! add` would. Git is the only source of truth: no file is read directly.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use crate::error::PhaseError;
use crate::select::in_dir;

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Environment variables that would point git at another repository.
const GIT_REDIRECT_ENV: [&str; 5] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

/// Patterns that never trigger a test, before the configured ones.
pub const DEFAULT_IGNORE: [&str; 1] = ["*.md"];

/// Git file mode of a submodule entry; its id is a commit, not a blob.
const GITLINK_MODE: &str = "160000";

/// Every file of a checkout with its git blob id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileUniverse {
    files: BTreeMap<String, String>,
}

impl FileUniverse {
    /// A universe from `(path, blob)` pairs. Paths are repository-relative;
    /// backslashes become `/`. Used by tests and by callers that already know
    /// the blob ids.
    pub fn from_entries<I, P, B>(entries: I) -> Self
    where
        I: IntoIterator<Item = (P, B)>,
        P: Into<String>,
        B: Into<String>,
    {
        let files = entries
            .into_iter()
            .map(|(path, blob)| (path.into().replace('\\', "/"), blob.into()))
            .collect();
        Self { files }
    }

    /// Builds the universe of the work tree at `root` from git.
    pub fn from_git(root: &Path) -> Result<Self, PhaseError> {
        let Listing {
            staged,
            untracked,
            modified,
            deleted,
        } = parse_listing(&git(
            root,
            &["ls-files", "-t", "-sdmo", "--exclude-standard", "-z"],
        )?);

        let mut files = BTreeMap::new();
        let mut to_hash = Vec::new();
        for path in staged.keys().chain(&untracked).cloned() {
            // A nested repository shows up as `dir/`; it is not a file.
            if path.ends_with('/') || deleted.contains(&path) {
                continue;
            }
            // Python never imports a `__pycache__` .pyc without its source
            // (PEP 3147), so compiled output is not an input: the source is.
            if is_pycache(&path) {
                continue;
            }
            match staged.get(&path) {
                Some(entry) if entry.mode == GITLINK_MODE => {
                    files.insert(path, entry.id.clone());
                }
                Some(entry) if !entry.conflicted && !modified.contains(&path) => {
                    files.insert(path, entry.id.clone());
                }
                _ => to_hash.push(path),
            }
        }
        for (path, blob) in hash_paths(root, &to_hash)? {
            files.insert(path, blob);
        }
        Ok(Self { files })
    }

    /// The blob id of `path`, or `None` when the file is not in the universe.
    pub fn blob(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }

    /// True when `path` is in the universe.
    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    /// Every `(path, blob)` pair, sorted by path.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files
            .iter()
            .map(|(path, blob)| (path.as_str(), blob.as_str()))
    }

    /// Every `(path, blob)` pair inside the directory `dir` (empty for the
    /// repository root), sorted by path.
    pub fn under<'a>(&'a self, dir: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        self.iter().filter(move |(path, _)| in_dir(path, dir))
    }

    /// Number of files.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// True when the universe has no file.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// The default ignore list: [`DEFAULT_IGNORE`] followed by the `clean_ignore`
/// entries (such as `TODO.md` and `DOSSIER/`). The `clean_ignore` entries
/// are anchored at the repository root, as `clean_ignore` itself is, so
/// `TODO.md` does not ignore `docs/TODO.md`.
pub fn default_ignore(clean_ignore: &[String]) -> Vec<String> {
    let anchored = clean_ignore.iter().filter_map(|entry| {
        let entry = entry.replace('\\', "/");
        let mut entry = entry.trim();
        while let Some(rest) = entry.strip_prefix("./") {
            entry = rest;
        }
        let entry = entry.trim_start_matches('/');
        (!entry.trim_end_matches('/').is_empty()).then(|| format!("/{entry}"))
    });
    DEFAULT_IGNORE
        .iter()
        .map(|pattern| (*pattern).to_string())
        .chain(anchored)
        .collect()
}

/// True when the repository-relative `path` matches one of `patterns`.
///
/// - A pattern without `/` (ignoring a trailing one) matches the file name or
///   any directory name on the path: `*.md` matches `docs/a.md`, `target/`
///   matches `target/x` and `a/target/x`.
/// - A pattern with a leading or inner `/` is anchored at the repository root
///   and matches the path or any of its parent directories: `/DOSSIER/`
///   matches everything under the top-level `DOSSIER`, `docs/*.txt` matches
///   `docs/a.txt` but not `docs/sub/a.txt`.
/// - `*` matches within one path segment, `**` across segments and `?` one
///   character other than `/`.
pub fn is_ignored(path: &str, patterns: &[String]) -> bool {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./");
    patterns
        .iter()
        .any(|pattern| matches_pattern(path, pattern))
}

fn matches_pattern(path: &str, pattern: &str) -> bool {
    let pattern = pattern.replace('\\', "/");
    let mut pattern = pattern.trim();
    while let Some(rest) = pattern.strip_prefix("./") {
        pattern = rest;
    }
    let trimmed = pattern.trim_end_matches('/');
    let body = trimmed.trim_start_matches('/');
    if body.is_empty() {
        return false;
    }
    let segments: Vec<&str> = path.split('/').collect();
    if trimmed.contains('/') {
        // Anchored: the path itself or one of its parent directories.
        (1..=segments.len()).any(|n| glob_match(body, &segments[..n].join("/")))
    } else {
        segments.iter().any(|segment| glob_match(body, segment))
    }
}

/// Glob match of a whole `text` against `pattern` with `*`, `**` and `?`.
fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    glob_at(&pattern, &text)
}

fn glob_at(pattern: &[char], text: &[char]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some('*') => {
            let double = pattern.get(1) == Some(&'*');
            let rest = if double { &pattern[2..] } else { &pattern[1..] };
            // `**/` also matches no directory at all.
            if double && rest.first() == Some(&'/') && glob_at(&rest[1..], text) {
                return true;
            }
            for split in 0..=text.len() {
                if glob_at(rest, &text[split..]) {
                    return true;
                }
                if !double && text.get(split) == Some(&'/') {
                    return false;
                }
            }
            false
        }
        Some('?') => match text.first() {
            Some(ch) if *ch != '/' => glob_at(&pattern[1..], &text[1..]),
            _ => false,
        },
        Some(expected) => match text.first() {
            Some(ch) if ch == expected => glob_at(&pattern[1..], &text[1..]),
            _ => false,
        },
    }
}

/// One entry of `git ls-files -s`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StageEntry {
    mode: String,
    id: String,
    conflicted: bool,
}

/// What one `git ls-files -t -sdmo -z` says.
#[derive(Debug, Default)]
struct Listing {
    staged: BTreeMap<String, StageEntry>,
    untracked: BTreeSet<String>,
    modified: BTreeSet<String>,
    deleted: BTreeSet<String>,
}

/// Parses `git ls-files -t -sdmo -z`: `? <path>` for an untracked file and
/// `<tag> <mode> <id> <stage>\t<path>` for a tracked one, once for the index
/// and once more with the tag `C` when it is changed and `R` when it is
/// removed. A path with several stages is a merge conflict.
fn parse_listing(raw: &[u8]) -> Listing {
    let text = String::from_utf8_lossy(raw);
    let mut listing = Listing::default();
    for record in text.split('\0') {
        if let Some(path) = record.strip_prefix("? ") {
            listing.untracked.insert(path.to_string());
            continue;
        }
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        let mut fields = meta.split_whitespace();
        let (Some(tag), Some(mode), Some(id), Some(stage)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        match tag {
            "C" => {
                listing.modified.insert(path.to_string());
                continue;
            }
            "R" => {
                listing.deleted.insert(path.to_string());
                continue;
            }
            _ => {}
        }
        let conflicted = stage != "0";
        listing
            .staged
            .entry(path.to_string())
            .and_modify(|entry| entry.conflicted = true)
            .or_insert_with(|| StageEntry {
                mode: mode.to_string(),
                id: id.to_string(),
                conflicted,
            });
    }
    listing
}

/// Hashes the work tree files `paths` (relative to `root`) as git blobs.
fn hash_paths(root: &Path, paths: &[String]) -> Result<Vec<(String, String)>, PhaseError> {
    let (lined, odd): (Vec<&String>, Vec<&String>) = paths
        .iter()
        .partition(|path| !path.contains('\n') && !path.contains('\r'));
    let mut hashed = Vec::with_capacity(paths.len());
    if !lined.is_empty() {
        let mut input = String::new();
        for path in &lined {
            input.push_str(path);
            input.push('\n');
        }
        let out = git_with_stdin(root, &["hash-object", "--stdin-paths"], input.into_bytes())?;
        let ids: Vec<String> = String::from_utf8_lossy(&out)
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
        if ids.len() != lined.len() {
            return Err(PhaseError::git_error(format!(
                "`git hash-object --stdin-paths` returned {} ids for {} paths",
                ids.len(),
                lined.len()
            )));
        }
        hashed.extend(lined.into_iter().cloned().zip(ids));
    }
    // A path with a line break cannot go through --stdin-paths.
    for path in odd {
        let id = String::from_utf8_lossy(&git(root, &["hash-object", "--", path])?)
            .trim()
            .to_string();
        hashed.push((path.clone(), id));
    }
    Ok(hashed)
}

/// True when `path` lies inside a `__pycache__` directory at any depth: a
/// path segment equal to `__pycache__`, not a name that merely contains it.
fn is_pycache(path: &str) -> bool {
    path.split('/').any(|segment| segment == "__pycache__")
}

fn git_command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in GIT_REDIRECT_ENV {
        command.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, PhaseError> {
    let mut command = git_command(root, args);
    command.stdin(Stdio::null());
    let output = command.output().map_err(spawn_error)?;
    finish(args, output)
}

fn git_with_stdin(root: &Path, args: &[&str], input: Vec<u8>) -> Result<Vec<u8>, PhaseError> {
    let mut command = git_command(root, args);
    command.stdin(Stdio::piped());
    let mut child = command.spawn().map_err(spawn_error)?;
    let writer = child.stdin.take().map(|mut stdin| {
        // Written on its own thread so a full stdout pipe cannot deadlock us.
        thread::spawn(move || -> io::Result<()> {
            stdin.write_all(&input)?;
            stdin.flush()
        })
    });
    let output = child.wait_with_output()?;
    if let Some(handle) = writer {
        match handle.join() {
            Ok(result) => result?,
            Err(_) => {
                return Err(PhaseError::git_error(
                    "writing paths to `git hash-object` failed",
                ));
            }
        }
    }
    finish(args, output)
}

fn spawn_error(error: io::Error) -> PhaseError {
    if error.kind() == io::ErrorKind::NotFound {
        PhaseError::prereq_missing("git is not installed or not on PATH")
            .with_hint("install git and make sure `git` runs in a terminal")
    } else {
        PhaseError::from(error)
    }
}

fn finish(args: &[&str], output: std::process::Output) -> Result<Vec<u8>, PhaseError> {
    if output.status.success() {
        return Ok(output.stdout);
    }
    let status = output
        .status
        .code()
        .map_or_else(|| "was killed".to_string(), |c| format!("exited with {c}"));
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    };
    let name = args.first().copied().unwrap_or("");
    Err(PhaseError::git_error(format!(
        "`git {name}` {status}{detail}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn pats(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| (*p).to_string()).collect()
    }

    #[test]
    fn listing_parse_marks_conflicts_and_keeps_modes() {
        let raw = b"? new file.txt\x00H 100644 aaaa 0\tsrc/a.rs\x00C 100644 aaaa 0\tsrc/a.rs\x00M 100644 b1 1\tc.rs\x00M 100644 b2 2\tc.rs\x00H 160000 cccc 0\tsub\x00H 100644 dd 0\tgone\x00R 100644 dd 0\tgone\x00";
        let listing = parse_listing(raw);
        assert_eq!(listing.staged["src/a.rs"].id, "aaaa");
        assert!(!listing.staged["src/a.rs"].conflicted);
        assert!(listing.staged["c.rs"].conflicted);
        assert_eq!(listing.staged["sub"].mode, GITLINK_MODE);
        assert!(listing.modified.iter().eq(["src/a.rs"]));
        assert!(listing.deleted.iter().eq(["gone"]));
        assert!(listing.untracked.iter().eq(["new file.txt"]));
    }

    #[test]
    fn glob_basics() {
        assert!(glob_match("*.md", "a.md"));
        assert!(!glob_match("*.md", "a.mdx"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a/*.txt", "a/b/c.txt"));
        assert!(glob_match("a/**/c.txt", "a/b/c.txt"));
        assert!(glob_match("a/**/c.txt", "a/c.txt"));
    }

    #[test]
    fn ignore_patterns() {
        let p = pats(&["*.md", "/DOSSIER/", "/TODO.txt", "docs/*.txt"]);
        assert!(is_ignored("README.md", &p));
        assert!(is_ignored("docs/guide.md", &p));
        assert!(is_ignored("DOSSIER/decisions/DEC-001.yaml", &p));
        assert!(is_ignored("docs/a.txt", &p));
        assert!(!is_ignored("docs/sub/a.txt", &p));
        assert!(!is_ignored("src/lib.rs", &p));
        assert!(!is_ignored("DOSSIER2/x", &p));
        assert!(!is_ignored("src/DOSSIER/x", &p));
        assert!(is_ignored("TODO.txt", &p));
        assert!(!is_ignored("src/TODO.txt", &p));
        assert!(is_ignored("a/target/x", &pats(&["target/"])));
        assert!(!is_ignored("x", &pats(&["", "/"])));
    }

    fn git_ok(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Phase Test",
                "-c",
                "user.email=phase@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn pycache_files_are_not_in_the_universe() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git_ok(root, &["init", "-q"]);
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/a.py"), "x = 1\n").unwrap();
        git_ok(root, &["add", "-A"]);
        git_ok(root, &["commit", "-q", "-m", "init"]);

        // Python writes compiled modules next to the sources on import; they
        // are untracked and must not become inputs, at any depth.
        fs::create_dir_all(root.join("pkg/__pycache__")).unwrap();
        fs::write(root.join("pkg/__pycache__/a.cpython-313.pyc"), "bytecode").unwrap();
        fs::create_dir_all(root.join("pkg/sub/__pycache__")).unwrap();
        fs::write(
            root.join("pkg/sub/__pycache__/b.cpython-313.pyc"),
            "bytecode",
        )
        .unwrap();
        // A name that only contains `__pycache__` is an ordinary path.
        fs::create_dir_all(root.join("pkg/__pycache__backup")).unwrap();
        fs::write(root.join("pkg/__pycache__backup/keep.txt"), "kept\n").unwrap();

        let uni = FileUniverse::from_git(root).unwrap();
        let paths: BTreeSet<&str> = uni.iter().map(|(p, _)| p).collect();
        let expected: BTreeSet<&str> = ["pkg/__pycache__backup/keep.txt", "pkg/a.py"]
            .into_iter()
            .collect();
        assert_eq!(paths, expected);
        assert!(!uni.contains("pkg/__pycache__/a.cpython-313.pyc"));
        assert!(uni.contains("pkg/a.py"));
    }
}
