//! Shared helpers of the `guard_shell_*` tests.

#![allow(dead_code)]

use phase::guard::shell::command_starts;

/// The command starts of `command`, which must be splittable.
pub fn starts(command: &str) -> Vec<String> {
    command_starts(command).unwrap_or_else(|| panic!("`{command}` should split"))
}

pub fn assert_starts(command: &str, expected: &[&str]) {
    assert_eq!(starts(command), expected, "command: `{command}`");
}
