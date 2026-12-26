//! The size of the build cache, measured in one place for `phase status` and
//! `phase finish` (DEC-077).
//!
//! It sums the build-cache folders of the main checkout and of every linked
//! worktree. Each checkout is searched for its own folders
//! ([`CompiledConfig::build_cache_dirs_in`]), no folder is counted twice, and
//! links and Windows junctions are never followed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use crate::atomic;
use crate::config::{CompiledConfig, DEFAULT_MAX_BUILD_CACHE_GB};
use crate::git::{Repo, normalize_path};

/// Bytes in one gigabyte (SI).
const BYTES_PER_GB: f64 = 1_000_000_000.0;

/// File in `<git-common-dir>/phase/` holding the last build-cache measurement.
/// It is a cache, not state: it sits outside the hash chain and may be deleted.
const BUILD_CACHE_FILE: &str = "build-cache.json";

/// A stored measurement this many seconds old or older is measured again.
const BUILD_CACHE_MAX_AGE_SECS: i64 = 600;

/// The stored build-cache measurement (`build-cache.json`).
#[derive(Debug, Serialize, Deserialize)]
struct StoredBuildCache {
    /// When the walk started (RFC 3339).
    measured_at: String,
    /// One entry per checked folder: its path and top-level modification time.
    /// A new or removed checkout, or a clean of a folder, changes it.
    fingerprint: Vec<String>,
    /// The measured total in bytes.
    bytes: u64,
}

/// Build-cache disk usage across the repository and its linked worktrees (DEC-024).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BuildCacheStatus {
    /// Total size in bytes of the preset build-cache folders across all worktrees.
    pub bytes: u64,
    /// Configured warning limit in GB (`0` disables the check).
    pub limit_gb: f64,
    /// True when `limit_gb > 0` and `bytes` exceeds the limit.
    pub over: bool,
    /// When `bytes` was measured (RFC 3339); earlier than now when a recent
    /// measurement was reused. `None` when no measurement was needed.
    pub measured_at: Option<String>,
}

/// The build-cache size for `phase status`. Never fails; unreadable entries are
/// skipped. A measurement younger than 10 minutes for the same set of folders
/// is reused unless `refresh` is set (T-063).
pub fn build_cache_status(
    repo: &Repo,
    config: Option<&CompiledConfig>,
    refresh: bool,
) -> BuildCacheStatus {
    let limit_gb = config.map_or(
        DEFAULT_MAX_BUILD_CACHE_GB,
        CompiledConfig::max_build_cache_gb,
    );
    let Some(config) = config.filter(|config| needs_measurement(config)) else {
        return unmeasured(limit_gb);
    };
    let now = Utc::now();
    let folders = cache_folders(repo, config);
    let fingerprint = cache_fingerprint(&folders);
    let reused = if refresh {
        None
    } else {
        load_recent_measurement(&cache_path(repo), &fingerprint, now)
    };
    let stored = reused.unwrap_or_else(|| walk_and_store(repo, &folders, fingerprint, now));
    measured(stored.bytes, limit_gb, stored.measured_at)
}

/// The build-cache size for `phase finish`: always a new walk, never a stored
/// value. Folders in `left_out` (absolute paths: worktrees, or folders inside a
/// build cache) are not counted. The result is stored for `phase status` only
/// when `left_out` is empty. Like `phase status` it measures nothing, and
/// `measured_at` is `None`, when the limit is `0` or no preset has a folder.
pub fn measure_build_cache(
    repo: &Repo,
    config: &CompiledConfig,
    left_out: &[PathBuf],
) -> BuildCacheStatus {
    let limit_gb = config.max_build_cache_gb();
    if !needs_measurement(config) {
        return unmeasured(limit_gb);
    }
    let now = Utc::now();
    let folders = cache_folders(repo, config);
    if left_out.is_empty() {
        let fingerprint = cache_fingerprint(&folders);
        let stored = walk_and_store(repo, &folders, fingerprint, now);
        return measured(stored.bytes, limit_gb, stored.measured_at);
    }
    measured(total_size(&folders, left_out), limit_gb, now.to_rfc3339())
}

fn needs_measurement(config: &CompiledConfig) -> bool {
    config.max_build_cache_gb() > 0.0 && !config.build_cache_dirs().is_empty()
}

fn unmeasured(limit_gb: f64) -> BuildCacheStatus {
    BuildCacheStatus {
        bytes: 0,
        limit_gb,
        over: false,
        measured_at: None,
    }
}

fn measured(bytes: u64, limit_gb: f64, measured_at: String) -> BuildCacheStatus {
    BuildCacheStatus {
        bytes,
        limit_gb,
        over: (bytes as f64) > limit_gb * BYTES_PER_GB,
        measured_at: Some(measured_at),
    }
}

fn cache_path(repo: &Repo) -> PathBuf {
    repo.phase_dir().join(BUILD_CACHE_FILE)
}

/// Walks `folders` and stores the result. A result that cannot be written only
/// costs a walk next time.
fn walk_and_store(
    repo: &Repo,
    folders: &[PathBuf],
    fingerprint: Vec<String>,
    now: DateTime<Utc>,
) -> StoredBuildCache {
    let stored = StoredBuildCache {
        measured_at: now.to_rfc3339(),
        fingerprint,
        bytes: total_size(folders, &[]),
    };
    if let Ok(json) = serde_json::to_string(&stored) {
        let _ = atomic::write_atomic_str(cache_path(repo), &json);
    }
    stored
}

/// The build-cache folders of the main checkout and every linked worktree, as
/// absolute paths. A folder reached through a link is dropped. So is one that
/// equals or lies inside another: a worktree may sit inside the main checkout,
/// where both find the same folder.
fn cache_folders(repo: &Repo, config: &CompiledConfig) -> Vec<PathBuf> {
    let roots: BTreeSet<PathBuf> = match repo.worktrees() {
        Ok(worktrees) => worktrees
            .into_iter()
            .filter(|wt| !wt.bare && !wt.prunable)
            .map(|wt| wt.path)
            .collect(),
        Err(_) => BTreeSet::from([repo.root().to_path_buf()]),
    };
    let mut folders: Vec<(PathBuf, PathBuf)> = Vec::new();
    for root in &roots {
        for dir in config.build_cache_dirs_in(root) {
            if passes_link(root, &dir) {
                continue;
            }
            let path = root.join(dir);
            let key = compare_key(&path);
            if folders.iter().any(|(_, other)| key.starts_with(other)) {
                continue;
            }
            folders.retain(|(_, other)| !other.starts_with(&key));
            folders.push((path, key));
        }
    }
    folders.into_iter().map(|(path, _)| path).collect()
}

/// True when `relative` or a folder on the way to it from `root` is a link.
fn passes_link(root: &Path, relative: &Path) -> bool {
    let mut path = root.to_path_buf();
    relative.components().any(|part| {
        path.push(part);
        fs::symlink_metadata(&path).is_ok_and(|meta| is_link_or_junction(&meta))
    })
}

/// `path` in the form used for comparisons: normalized, and in lower case on
/// Windows, where case does not matter.
fn compare_key(path: &Path) -> PathBuf {
    fold_case(&normalize_path(path))
}

fn fold_case(path: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

/// One entry per checked folder: its path and top-level modification time.
fn cache_fingerprint(folders: &[PathBuf]) -> Vec<String> {
    folders
        .iter()
        .map(|path| {
            let mtime = fs::symlink_metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or_else(|| "-".to_owned(), |age| age.as_nanos().to_string());
            format!("{}\t{mtime}", path.display())
        })
        .collect()
}

/// The stored measurement when it is readable, younger than the limit, not
/// from the future and taken for the same `fingerprint`; otherwise `None`.
fn load_recent_measurement(
    path: &Path,
    fingerprint: &[String],
    now: DateTime<Utc>,
) -> Option<StoredBuildCache> {
    let text = fs::read_to_string(path).ok()?;
    let stored: StoredBuildCache = serde_json::from_str(&text).ok()?;
    if stored.fingerprint != fingerprint {
        return None;
    }
    let measured = DateTime::parse_from_rfc3339(&stored.measured_at).ok()?;
    let age = now.signed_duration_since(measured);
    (age >= TimeDelta::zero() && age < TimeDelta::seconds(BUILD_CACHE_MAX_AGE_SECS))
        .then_some(stored)
}

/// The size of all `folders` without anything inside a `left_out` folder.
fn total_size(folders: &[PathBuf], left_out: &[PathBuf]) -> u64 {
    let left_out: Vec<PathBuf> = left_out.iter().map(|path| compare_key(path)).collect();
    folders.iter().fold(0, |total: u64, folder| {
        total.saturating_add(dir_size_no_follow(folder, &left_out))
    })
}

/// Walks `root` iteratively and sums regular file sizes without following
/// symlinks or Windows junctions. Unreadable entries are skipped, and so are
/// folders inside one of `left_out` (paths from [`compare_key`]).
fn dir_size_no_follow(root: &Path, left_out: &[PathBuf]) -> u64 {
    let is_real_folder =
        fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir() && !is_link_or_junction(&meta));
    if !is_real_folder {
        return 0;
    }
    // Links are never followed, so every path below a normalized root is
    // normalized too and only its case is left to compare.
    let root = &normalize_path(root);
    let is_left_out = |path: &Path| {
        !left_out.is_empty() && {
            let key = fold_case(path);
            left_out.iter().any(|out| key.starts_with(out))
        }
    };
    if is_left_out(root) {
        return 0;
    }

    let mut total: u64 = 0;
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link_or_junction(&meta) {
                continue;
            }
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() && !is_left_out(&path) {
                stack.push(path);
            }
        }
    }
    total
}

/// True for a symlink or, on Windows, any reparse point (including junctions).
pub fn is_link_or_junction(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// A size for people, for example `4.00 KB`.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.2} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// A limit in GB without needless decimals.
pub fn format_gb(gb: f64) -> String {
    if gb.fract() == 0.0 {
        format!("{gb:.0}")
    } else {
        format!("{gb}")
    }
}
