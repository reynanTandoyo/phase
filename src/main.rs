//! Command-line entry point: runs the library and turns any error into a
//! readable report on stderr plus the DEC-006 exit code.

use std::io::{self, Write};
use std::process::ExitCode;

use phase::error::PhaseError;

fn main() -> ExitCode {
    match phase::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // A failed stderr write (for example a closed pipe) leaves nowhere to report it.
            let _ = io::stderr().write_all(render_error(&error).as_bytes());
            ExitCode::from(exit_status(&error))
        }
    }
}

/// Human-readable report: the error, then its hint and fix commands.
fn render_error(error: &PhaseError) -> String {
    let mut lines = vec![format!("error[{}]: {error}", error.code())];
    if let Some(hint) = error.hint() {
        lines.push(format!("  hint: {hint}"));
    }
    lines.extend(error.fixes().iter().map(|fix| format!("  fix: {fix}")));
    let mut report = lines.join("\n");
    report.push('\n');
    report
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
    fn render_error_lists_hint_and_fixes_in_order() {
        let error = PhaseError::gate_refused("main is ahead of the phase branch")
            .with_hint("merge main first")
            .with_fix("git merge main")
            .with_fix("phase run test");
        assert_eq!(
            render_error(&error),
            "error[gate_refused]: main is ahead of the phase branch\n  hint: merge main first\n  fix: git merge main\n  fix: phase run test\n"
        );
    }

    #[test]
    fn render_error_without_hint_is_one_line() {
        assert_eq!(
            render_error(&PhaseError::lock_busy("held by another agent")),
            "error[lock_busy]: held by another agent\n"
        );
    }

    #[test]
    fn error_exit_status_is_the_mapped_code() {
        assert_eq!(exit_status(&PhaseError::guard_blocked("x")), 1);
        assert_eq!(exit_status(&PhaseError::invalid_args("x")), 2);
        assert_eq!(exit_status(&PhaseError::lock_busy("x")), 3);
    }
}
