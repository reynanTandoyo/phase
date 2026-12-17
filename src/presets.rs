//! Built-in stack presets (DEC-004) and the edit-tool lists used by the guard
//! (DEC-005, DEC-009).
//!
//! DEC-020 sets the CODE rule: presets block test runners and builds but never
//! static checks such as `cargo check`, `cargo clippy` or `cargo fmt`. The
//! patterns match command text, so they guard against accidental test and build
//! runs; they do not sandbox the shell.

use regex::Regex;

use crate::error::PhaseError;

/// Edit tools of Claude Code that the guard blocks in LIVE_TEST.
pub const CLAUDE_CODE_EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// Edit tools of Antigravity that the guard blocks in LIVE_TEST.
pub const ANTIGRAVITY_EDIT_TOOLS: &[&str] = &["edit_file", "write_file"];

/// Paths that may still change during LIVE_TEST. An entry without a trailing
/// slash names one file; an entry with a trailing slash names a directory.
pub const LIVE_TEST_EDIT_ALLOWLIST: &[&str] = &["TODO.md", "TODO-archive.md", "DOSSIER/"];

/// Patterns that every preset blocks in CODE, whatever the stack.
const SHARED_BLOCKED_IN_CODE: &[&str] = &[
    r"\bdev\s+check(?:[\s;&|):]|$)",
    r"\bdev\s+build(?:[\s;&|):]|$)",
];

/// A stack whose default command patterns ship with phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackPreset {
    /// Python projects: pytest and packaging.
    Python,
    /// Rust projects: cargo test, nextest and build.
    Rust,
    /// Flutter projects: flutter test and build.
    Flutter,
    /// Node projects: npm test, vitest, jest and npm run build.
    Node,
}

impl StackPreset {
    /// Every built-in preset, in phase.toml order.
    pub const ALL: [Self; 4] = [Self::Python, Self::Rust, Self::Flutter, Self::Node];

    /// The name used in phase.toml, such as `rust`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Rust => "rust",
            Self::Flutter => "flutter",
            Self::Node => "node",
        }
    }

    /// The preset with this phase.toml name, if there is one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    /// Regexes that block this stack's test runners and builds during CODE,
    /// followed by the patterns shared by every preset. Static checks are never
    /// listed (DEC-020).
    pub fn blocked_in_code(self) -> Vec<&'static str> {
        self.stack_blocked_in_code()
            .iter()
            .chain(SHARED_BLOCKED_IN_CODE)
            .copied()
            .collect()
    }

    /// Regexes that block release and app builds during TEST. Test runners stay
    /// allowed there.
    pub fn blocked_in_test(self) -> &'static [&'static str] {
        match self {
            Self::Python => &[
                r"\bpython\s+-m\s+build(?:[\s;&|):]|$)",
                r"\buv\s+build(?:[\s;&|):]|$)",
                r"\bpyinstaller(?:[\s;&|):]|$)",
            ],
            Self::Rust => &[r"\bcargo\s+build\b.*(?:--release|\s-r)(?:[\s;&|):]|$)"],
            Self::Flutter => &[
                r"\bflutter\s+build\s+(?:apk|appbundle|ios|ipa|web|macos|windows|linux)(?:[\s;&|):]|$)",
                r"\bflutter\s+build\b.*--release(?:[\s;&|):]|$)",
            ],
            Self::Node => &[r"\bnpm\s+run\s+build(?:[\s;&|):]|$)"],
        }
    }

    /// The default `clean_cmd` of this stack (DEC-024), or `None` when the stack
    /// has no clean command. Rust keeps the release build so the LIVE_TEST
    /// binary survives.
    pub fn default_clean_cmd(self) -> Option<&'static str> {
        match self {
            Self::Rust => Some("cargo clean --profile dev"),
            Self::Flutter => Some("flutter clean"),
            Self::Python | Self::Node => None,
        }
    }

    /// The default `land_check_cmd` of this stack (DEC-037), or `None` when the
    /// stack has no land check. `phase land` runs it in the worktree after rebasing.
    pub fn default_land_check_cmd(self) -> Option<&'static str> {
        match self {
            Self::Rust => Some("cargo check --all-targets"),
            Self::Flutter => Some("flutter analyze"),
            Self::Python | Self::Node => None,
        }
    }

    /// Build-cache folders of this stack (DEC-024), relative to a checkout root.
    /// `phase status` sums their sizes across the repository and its linked
    /// worktrees.
    pub fn build_cache_dirs(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["target"],
            Self::Flutter => &["build", ".dart_tool"],
            Self::Python | Self::Node => &[],
        }
    }

    /// The CODE patterns compiled and ready to match a command.
    pub fn compile_blocked_in_code(self) -> Result<Vec<Regex>, PhaseError> {
        compile(self, &self.blocked_in_code())
    }

    /// The TEST patterns compiled and ready to match a command.
    pub fn compile_blocked_in_test(self) -> Result<Vec<Regex>, PhaseError> {
        compile(self, self.blocked_in_test())
    }

    /// The stack-specific CODE patterns, without the shared ones.
    fn stack_blocked_in_code(self) -> &'static [&'static str] {
        match self {
            Self::Python => &[r"\b(?:uv\s+run\s+)?pytest(?:[\s;&|):]|$)"],
            Self::Rust => &[
                r"\bcargo\s+test(?:[\s;&|):]|$)",
                r"\bcargo\s+nextest(?:[\s;&|):]|$)",
                r"\bcargo\s+build(?:[\s;&|):]|$)",
            ],
            Self::Flutter => &[
                r"\bflutter\s+test(?:[\s;&|):]|$)",
                r"\bflutter\s+build(?:[\s;&|):]|$)",
            ],
            Self::Node => &[
                r"\bnpm\s+(?:run\s+)?test(?:[\s;&|):]|$)",
                r"\b(?:vitest|jest)(?:[\s;&|):]|$)",
                r"\bnpm\s+run\s+build(?:[\s;&|):]|$)",
            ],
        }
    }
}

/// Compiles one `blocked_in_code` or `blocked_in_test` pattern. On Windows the
/// pattern ignores case, because cmd and PowerShell run `CARGO TEST` like
/// `cargo test` (DEC-052); elsewhere it is case-sensitive.
pub(crate) fn block_regex(pattern: &str) -> Result<Regex, regex::Error> {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(cfg!(windows))
        .build()
}

/// Compiles every pattern of `preset`. A failure means a built-in pattern is
/// wrong, so it is reported as a configuration error naming the pattern.
fn compile(preset: StackPreset, patterns: &[&str]) -> Result<Vec<Regex>, PhaseError> {
    patterns
        .iter()
        .map(|pattern| {
            block_regex(pattern).map_err(|err| {
                PhaseError::config_error(format!(
                    "built-in {} preset pattern `{pattern}` does not compile: {err}",
                    preset.name()
                ))
            })
        })
        .collect()
}
