//! PreToolUse guard engine: payload parsing (T-020), per-phase rules (T-021),
//! protection rules (T-038) and command starts of shell text (T-054).

pub mod parse;
pub mod protect;
pub mod rules;
pub mod shell;
pub mod whole_suite;
