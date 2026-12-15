//! Command-line entry point. The library parses, runs and prints through
//! `src/output.rs` (JSON on stdout with `--json`, human errors on stderr), so
//! this only maps the result to the DEC-006 exit code and prints nothing.

use std::process::ExitCode;

use phase::error::PhaseError;

fn main() -> ExitCode {
    match phase::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => ExitCode::from(exit_status(&error)),
    }
}

/// Process exit status for an error. The mapped codes are 1, 2 or 3, so the
/// fallback is never used.
fn exit_status(error: &PhaseError) -> u8 {
    u8::try_from(error.exit_code()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_exit_status_is_the_mapped_code() {
        assert_eq!(exit_status(&PhaseError::guard_blocked("x")), 1);
        assert_eq!(exit_status(&PhaseError::invalid_args("x")), 2);
        assert_eq!(exit_status(&PhaseError::lock_busy("x")), 3);
    }
}
