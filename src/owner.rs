//! Owner-only gate for the commands that loosen rules or bypass enforcement
//! (DEC-015, ASM-004): `phase off`, `phase set --force`, `phase repair`,
//! `phase config accept` for a loosening change, `phase baseline accept` (T-173),
//! `phase hooks uninstall` and `phase queue free-screen` (DEC-074).
//!
//! Agent shell tools run without a console on stdin, so requiring a real
//! terminal on both stdin and stderr is what separates the owner from an agent.

use std::io::{self, BufRead, IsTerminal, Write};

use crate::error::PhaseError;

/// Lets the owner through only at an interactive terminal.
///
/// `action` names the operation (for example `off`) and `owner_command` is the
/// exact command line the owner runs in their own terminal. When stdin and
/// stderr are both terminals, the action is printed on stderr and the owner
/// must type `yes-<action>`; any other input refuses. Otherwise the refusal is
/// an `OwnerRequired` error whose hint and fix are `owner_command`, so an agent
/// can pass it on to the owner and the JSON `next` names it.
pub fn require_owner(action: &str, owner_command: &str) -> Result<(), PhaseError> {
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Err(owner_required(
            format!(
                "{action} is owner-only and needs an interactive terminal; an agent or piped shell cannot confirm it"
            ),
            owner_command,
        ));
    }

    {
        let mut prompt = io::stderr().lock();
        writeln!(prompt, "phase: {action} is owner-only.")?;
        write!(prompt, "Type {} to continue: ", confirmation_word(action))?;
        prompt.flush()?;
    }

    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    if confirmed(action, &answer) {
        Ok(())
    } else {
        Err(owner_required(
            format!("{action} was not confirmed"),
            owner_command,
        ))
    }
}

/// The refusal for an owner-only action: exit 1, with the owner's command as the
/// hint and as the one fix (the same pattern as `phase config accept` in accepted.rs).
fn owner_required(message: String, owner_command: &str) -> PhaseError {
    PhaseError::owner_required(message)
        .with_hint(owner_command)
        .with_fix(owner_command)
}

/// The word the owner types to confirm `action`, such as `yes-off`.
fn confirmation_word(action: &str) -> String {
    format!("yes-{action}")
}

/// True when `answer` is the confirmation word for `action`. Surrounding
/// whitespace and the line ending are ignored; otherwise the match is exact.
fn confirmed(action: &str, answer: &str) -> bool {
    answer.trim() == confirmation_word(action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::EXIT_REFUSED;

    #[test]
    fn confirmation_word_is_yes_dash_action() {
        assert_eq!(confirmation_word("off"), "yes-off");
        assert_eq!(confirmation_word("repair"), "yes-repair");
    }

    #[test]
    fn the_exact_word_confirms_with_or_without_line_ending() {
        assert!(confirmed("off", "yes-off"));
        assert!(confirmed("off", "yes-off\n"));
        assert!(confirmed("off", "yes-off\r\n"));
        assert!(confirmed("off", "  yes-off  "));
    }

    #[test]
    fn any_other_input_refuses() {
        assert!(!confirmed("off", ""));
        assert!(!confirmed("off", "\n"));
        assert!(!confirmed("off", "yes"));
        assert!(!confirmed("off", "y"));
        assert!(!confirmed("off", "no"));
        assert!(!confirmed("off", "YES-OFF"));
        assert!(!confirmed("off", "yes-offx"));
        assert!(!confirmed("off", "yes-off yes-off"));
        assert!(!confirmed("off", "yes-repair"));
        assert!(!confirmed("off", "off"));
    }

    #[test]
    fn confirmation_word_belongs_to_one_action() {
        assert!(!confirmed("repair", "yes-off"));
        assert!(confirmed("repair", "yes-repair"));
    }

    #[test]
    fn refusal_is_owner_required_with_the_owner_command_as_hint_and_fix() {
        let error = owner_required("off is owner-only".to_string(), "phase off");
        assert_eq!(error.code(), "owner_required");
        assert_eq!(error.exit_code(), EXIT_REFUSED);
        assert_eq!(error.hint(), Some("phase off"));
        assert_eq!(error.fixes(), ["phase off"]);
    }
}
