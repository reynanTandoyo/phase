//! `phase skill install|uninstall` (DEC-007): writes the phase skill into the
//! Claude Code and Antigravity skill directories of the repository.
//!
//! The installed `SKILL.md` is built at compile time from `src/assets/SKILL.md`
//! (the header and the five states) followed by the orchestrator and worker
//! playbooks, so the skill and `phase help` cannot drift apart. Its line endings
//! are LF whatever the checkout wrote (GitHub #57).
//!
//! Only `phase/SKILL.md` is written or removed. The `phase` skill directory is
//! removed when it is left empty; anything else in it is kept.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::atomic::write_atomic_str;
use crate::cli::{Harness, HarnessArgs, SkillAction, SkillArgs};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;

/// The complete skill text: the header, then the orchestrator and worker playbooks,
/// with every CRLF turned into LF.
///
/// A Windows checkout can hold CRLF files, so a program built from it would
/// otherwise write the skill with mixed line endings.
pub fn skill_md() -> String {
    concat!(
        include_str!("../assets/SKILL.md"),
        "\n",
        include_str!("../assets/orchestrator.md"),
        "\n",
        include_str!("../assets/worker.md"),
    )
    .replace("\r\n", "\n")
}

/// One place the skill is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Target {
    /// The `--harness` value that names this target.
    flag: &'static str,
    /// The name shown to people.
    display: &'static str,
    /// The skill file, relative to the repository root.
    file: &'static str,
}

/// The Claude Code skill file.
const CLAUDE: Target = Target {
    flag: "claude",
    display: "Claude Code",
    file: ".claude/skills/phase/SKILL.md",
};

/// The Antigravity skill file.
const ANTIGRAVITY: Target = Target {
    flag: "antigravity",
    display: "Antigravity",
    file: ".agents/skills/phase/SKILL.md",
};

/// Runs `phase skill`.
pub fn run(args: &SkillArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    match &args.action {
        SkillAction::Install(harness) => install(harness, ctx),
        SkillAction::Uninstall(harness) => uninstall(harness, ctx),
    }
}

/// The targets a `--harness` choice stands for.
fn targets(args: &HarnessArgs) -> Vec<Target> {
    match args.harness {
        Harness::Claude => vec![CLAUDE],
        Harness::Antigravity => vec![ANTIGRAVITY],
        Harness::All => vec![CLAUDE, ANTIGRAVITY],
    }
}

/// The repository root the skill directories live under.
fn repo_root(ctx: &Ctx) -> Result<PathBuf, PhaseError> {
    Ok(Repo::discover(&ctx.dir)?.root().to_path_buf())
}

/// `phase skill install`: writes the skill for each target, rewriting a file only when its text differs.
fn install(args: &HarnessArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let root = repo_root(ctx)?;
    let text = skill_md();
    let mut lines = Vec::new();
    let mut data = Vec::new();
    for target in targets(args) {
        let changed = write_if_changed(&root.join(target.file), &text)?;
        lines.push(format!(
            "{}: {} ({})",
            target.display,
            if changed {
                "phase skill installed"
            } else {
                "phase skill already installed, no change"
            },
            target.file
        ));
        data.push(json!({
            "harness": target.flag,
            "file": target.file,
            "changed": changed,
            "installed": true,
        }));
    }
    Ok(Report::new(
        "skill install",
        json!({ "harnesses": data }),
        lines.join("\n"),
    )
    .with_next(vec!["phase status --json".to_owned()]))
}

/// `phase skill uninstall`: removes the skill file for each target.
fn uninstall(args: &HarnessArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let root = repo_root(ctx)?;
    let mut lines = Vec::new();
    let mut data = Vec::new();
    for target in targets(args) {
        let changed = remove_skill(&root.join(target.file))?;
        lines.push(format!(
            "{}: {} ({})",
            target.display,
            if changed {
                "phase skill removed"
            } else {
                "no phase skill to remove"
            },
            target.file
        ));
        data.push(json!({
            "harness": target.flag,
            "file": target.file,
            "changed": changed,
            "installed": false,
        }));
    }
    Ok(Report::new(
        "skill uninstall",
        json!({ "harnesses": data }),
        lines.join("\n"),
    ))
}

/// Writes `content` to `path` unless the file already holds exactly those bytes.
///
/// A file that differs only in line endings (CRLF where LF is expected) is
/// written again. Returns whether the file was written. Parent directories are
/// created, and the write is atomic.
fn write_if_changed(path: &Path, content: &str) -> Result<bool, PhaseError> {
    let current = match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if current.as_deref() == Some(content.as_bytes()) {
        return Ok(false);
    }
    write_atomic_str(path, content)?;
    Ok(true)
}

/// Removes the skill file at `path`, then its directory when that is empty.
///
/// Returns whether a file was removed. A missing file is not an error.
fn remove_skill(path: &Path) -> Result<bool, PhaseError> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    if let Some(dir) = path.parent() {
        remove_dir_if_empty(dir)?;
    }
    Ok(true)
}

/// Removes `dir` only when it has no entries left.
fn remove_dir_if_empty(dir: &Path) -> Result<(), PhaseError> {
    let mut entries = fs::read_dir(dir)?;
    if entries.next().is_none() {
        fs::remove_dir(dir)?;
    }
    Ok(())
}
