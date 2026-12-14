//! Typed errors for every `phase` command.
//!
//! Each `PhaseError` variant carries a human message, an optional hint and
//! fix commands (so the JSON envelope can show them), a machine-readable
//! code, and the exit code from DEC-006.

use std::error::Error;
use std::fmt;
use std::io;

/// Exit code for success.
pub const EXIT_OK: i32 = 0;
/// Exit code when a gate refused or a rule blocked the change.
pub const EXIT_REFUSED: i32 = 1;
/// Exit code for invalid arguments, invalid configuration or missing prerequisites.
pub const EXIT_USAGE: i32 = 2;
/// Exit code when the lock or lease is busy; running the same command again may work.
pub const EXIT_LOCK_BUSY: i32 = 3;

/// The message and guidance shared by every variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    /// What went wrong, in one sentence.
    pub message: String,
    /// One line on how to resolve the problem, when a way is known.
    pub hint: Option<String>,
    /// Exact commands that fix the problem, in the order to run them.
    pub fixes: Vec<String>,
}

impl Details {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            hint: None,
            fixes: Vec::new(),
        }
    }
}

/// Every failure a `phase` command can report.
#[derive(Debug)]
pub enum PhaseError {
    /// A gate refused the transition, such as a stale stamp or an open task. Exit 1.
    GateRefused { details: Details },
    /// A guard rule blocked a shell command or file edit for the current phase. Exit 1.
    GuardBlocked { details: Details },
    /// Command-line arguments are invalid. Exit 2.
    InvalidArgs { details: Details },
    /// `phase.toml` or another configuration file is malformed or invalid. Exit 2.
    ConfigError { details: Details },
    /// A required tool such as `todo`, `dossier` or `orca` is missing. Exit 2.
    PrereqMissing { details: Details },
    /// The action needs an interactive owner terminal; the hint is the command the owner runs. Exit 1.
    OwnerRequired { details: Details },
    /// The journal or state no longer verifies against its hash chain. Exit 1.
    IntegrityError { details: Details },
    /// The lock or lease is held by someone else. Exit 3.
    LockBusy { details: Details },
    /// A git command failed or the repository is in an unexpected state. Exit 1.
    GitError { details: Details },
    /// An external command such as `todo` or a test runner failed. Exit 1.
    CommandFailed { details: Details },
    /// A file or stream operation failed. Exit 1.
    Io { details: Details, source: io::Error },
}

impl PhaseError {
    /// A gate refused the transition (exit 1).
    pub fn gate_refused(message: impl Into<String>) -> Self {
        Self::GateRefused {
            details: Details::new(message),
        }
    }

    /// A guard rule blocked the action (exit 1).
    pub fn guard_blocked(message: impl Into<String>) -> Self {
        Self::GuardBlocked {
            details: Details::new(message),
        }
    }

    /// Command-line arguments are invalid (exit 2).
    pub fn invalid_args(message: impl Into<String>) -> Self {
        Self::InvalidArgs {
            details: Details::new(message),
        }
    }

    /// Configuration is malformed or invalid (exit 2).
    pub fn config_error(message: impl Into<String>) -> Self {
        Self::ConfigError {
            details: Details::new(message),
        }
    }

    /// A required tool is missing (exit 2).
    pub fn prereq_missing(message: impl Into<String>) -> Self {
        Self::PrereqMissing {
            details: Details::new(message),
        }
    }

    /// The action needs an owner at an interactive terminal (exit 1).
    pub fn owner_required(message: impl Into<String>) -> Self {
        Self::OwnerRequired {
            details: Details::new(message),
        }
    }

    /// The journal or state failed verification (exit 1).
    pub fn integrity_error(message: impl Into<String>) -> Self {
        Self::IntegrityError {
            details: Details::new(message),
        }
    }

    /// The lock or lease is busy (exit 3).
    pub fn lock_busy(message: impl Into<String>) -> Self {
        Self::LockBusy {
            details: Details::new(message),
        }
    }

    /// A git command failed (exit 1).
    pub fn git_error(message: impl Into<String>) -> Self {
        Self::GitError {
            details: Details::new(message),
        }
    }

    /// An external command failed (exit 1).
    pub fn command_failed(message: impl Into<String>) -> Self {
        Self::CommandFailed {
            details: Details::new(message),
        }
    }

    /// Adds a hint that explains how to resolve the error.
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.details_mut().hint = Some(hint.into());
        self
    }

    /// Appends one exact command that fixes the error.
    #[must_use]
    pub fn with_fix(mut self, fix: impl Into<String>) -> Self {
        self.details_mut().fixes.push(fix.into());
        self
    }

    /// The stable, machine-readable code for this error, in snake_case.
    pub fn code(&self) -> &'static str {
        match self {
            Self::GateRefused { .. } => "gate_refused",
            Self::GuardBlocked { .. } => "guard_blocked",
            Self::InvalidArgs { .. } => "invalid_args",
            Self::ConfigError { .. } => "config_error",
            Self::PrereqMissing { .. } => "prereq_missing",
            Self::OwnerRequired { .. } => "owner_required",
            Self::IntegrityError { .. } => "integrity_error",
            Self::LockBusy { .. } => "lock_busy",
            Self::GitError { .. } => "git_error",
            Self::CommandFailed { .. } => "command_failed",
            Self::Io { .. } => "io_error",
        }
    }

    /// The process exit code for this error, following DEC-006.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::InvalidArgs { .. } | Self::ConfigError { .. } | Self::PrereqMissing { .. } => {
                EXIT_USAGE
            }
            Self::LockBusy { .. } => EXIT_LOCK_BUSY,
            Self::GateRefused { .. }
            | Self::GuardBlocked { .. }
            | Self::OwnerRequired { .. }
            | Self::IntegrityError { .. }
            | Self::GitError { .. }
            | Self::CommandFailed { .. }
            | Self::Io { .. } => EXIT_REFUSED,
        }
    }

    /// The hint, if one was given.
    pub fn hint(&self) -> Option<&str> {
        self.details().hint.as_deref()
    }

    /// The fix commands in the order to run them; empty when there are none.
    pub fn fixes(&self) -> &[String] {
        &self.details().fixes
    }

    fn details(&self) -> &Details {
        match self {
            Self::GateRefused { details }
            | Self::GuardBlocked { details }
            | Self::InvalidArgs { details }
            | Self::ConfigError { details }
            | Self::PrereqMissing { details }
            | Self::OwnerRequired { details }
            | Self::IntegrityError { details }
            | Self::LockBusy { details }
            | Self::GitError { details }
            | Self::CommandFailed { details }
            | Self::Io { details, .. } => details,
        }
    }

    fn details_mut(&mut self) -> &mut Details {
        match self {
            Self::GateRefused { details }
            | Self::GuardBlocked { details }
            | Self::InvalidArgs { details }
            | Self::ConfigError { details }
            | Self::PrereqMissing { details }
            | Self::OwnerRequired { details }
            | Self::IntegrityError { details }
            | Self::LockBusy { details }
            | Self::GitError { details }
            | Self::CommandFailed { details }
            | Self::Io { details, .. } => details,
        }
    }
}

impl fmt::Display for PhaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.details().message)
    }
}

impl Error for PhaseError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<io::Error> for PhaseError {
    fn from(source: io::Error) -> Self {
        Self::Io {
            details: Details::new(source.to_string()),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// One error per variant, with its expected code and exit code.
    fn every_variant() -> Vec<(PhaseError, &'static str, i32)> {
        vec![
            (
                PhaseError::gate_refused("gate"),
                "gate_refused",
                EXIT_REFUSED,
            ),
            (
                PhaseError::guard_blocked("guard"),
                "guard_blocked",
                EXIT_REFUSED,
            ),
            (PhaseError::invalid_args("args"), "invalid_args", EXIT_USAGE),
            (
                PhaseError::config_error("config"),
                "config_error",
                EXIT_USAGE,
            ),
            (
                PhaseError::prereq_missing("prereq"),
                "prereq_missing",
                EXIT_USAGE,
            ),
            (
                PhaseError::owner_required("owner"),
                "owner_required",
                EXIT_REFUSED,
            ),
            (
                PhaseError::integrity_error("integrity"),
                "integrity_error",
                EXIT_REFUSED,
            ),
            (PhaseError::lock_busy("lock"), "lock_busy", EXIT_LOCK_BUSY),
            (PhaseError::git_error("git"), "git_error", EXIT_REFUSED),
            (
                PhaseError::command_failed("command"),
                "command_failed",
                EXIT_REFUSED,
            ),
            (io::Error::other("disk").into(), "io_error", EXIT_REFUSED),
        ]
    }

    #[test]
    fn exit_code_maps_each_variant_per_dec_006() {
        for (error, _, exit) in every_variant() {
            assert_eq!(error.exit_code(), exit, "wrong exit code for {error}");
        }
    }

    #[test]
    fn exit_codes_are_only_zero_to_three() {
        assert_eq!(EXIT_OK, 0);
        for (error, _, _) in every_variant() {
            assert!((1..=3).contains(&error.exit_code()), "{error}");
        }
    }

    #[test]
    fn codes_are_snake_case_and_unique() {
        let mut seen = BTreeSet::new();
        for (error, code, _) in every_variant() {
            assert_eq!(error.code(), code);
            assert!(
                code.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{code} is not snake_case"
            );
            assert!(seen.insert(code), "duplicate code {code}");
        }
        assert_eq!(seen.len(), 11);
    }

    #[test]
    fn hint_and_fixes_are_empty_by_default() {
        let error = PhaseError::lock_busy("held by another agent");
        assert_eq!(error.hint(), None);
        assert!(error.fixes().is_empty());
    }

    #[test]
    fn hint_and_fixes_keep_their_order() {
        let error = PhaseError::gate_refused("stamp is stale")
            .with_hint("run the tests again")
            .with_fix("phase run test")
            .with_fix("phase status");
        assert_eq!(error.hint(), Some("run the tests again"));
        assert_eq!(error.fixes().len(), 2);
        assert_eq!(error.fixes()[0], "phase run test");
        assert_eq!(error.fixes()[1], "phase status");
    }

    #[test]
    fn display_is_the_message_only() {
        let error = PhaseError::config_error("phase.toml line 3: bad regex").with_hint("fix it");
        assert_eq!(error.to_string(), "phase.toml line 3: bad regex");
    }

    #[test]
    fn io_error_converts_and_keeps_its_source() {
        let error: PhaseError = io::Error::new(io::ErrorKind::NotFound, "missing file").into();
        assert_eq!(error.code(), "io_error");
        assert_eq!(error.exit_code(), EXIT_REFUSED);
        assert_eq!(error.to_string(), "missing file");
        let source = error.source().map(ToString::to_string);
        assert_eq!(source.as_deref(), Some("missing file"));
    }

    #[test]
    fn only_io_errors_have_a_source() {
        for (error, code, _) in every_variant() {
            assert_eq!(error.source().is_some(), code == "io_error", "{code}");
        }
    }
}
