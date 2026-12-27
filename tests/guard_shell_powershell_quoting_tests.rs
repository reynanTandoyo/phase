//! Integration tests for `guard::shell::command_starts` (T-054): the texts

#[path = "support/guard_shell.rs"]
mod support;

use phase::guard::shell::{Dialect, command_starts, command_starts_in};
use support::*;

// ---- PowerShell quoting (T-071, DEC-029) ----

/// The command starts of `command` read as PowerShell, which must be splittable.
fn ps_starts(command: &str) -> Vec<String> {
    command_starts_in(command, Dialect::PowerShell)
        .unwrap_or_else(|| panic!("`{command}` should split as PowerShell"))
}

fn assert_ps_starts(command: &str, expected: &[&str]) {
    assert_eq!(
        ps_starts(command),
        expected,
        "PowerShell command: `{command}`"
    );
}

#[test]
fn command_starts_reads_posix_quoting() {
    for command in [
        "echo \"`cargo test`\"",
        "cd x && cargo test",
        "echo 'it''s'",
    ] {
        assert_eq!(
            command_starts(command),
            command_starts_in(command, Dialect::Posix),
            "command: `{command}`"
        );
    }
}

#[test]
fn a_posix_backtick_pair_is_still_a_substitution() {
    assert_starts("echo `cargo test`", &["cargo test", "echo `cargo test`"]);
    assert_starts(
        "todo add --summary \"run `uv run pytest` later\"",
        &[
            "uv run pytest",
            "pytest",
            "todo add --summary \"run `uv run pytest` later\"",
        ],
    );
}

#[test]
fn a_powershell_backtick_escapes_the_next_character_outside_quotes() {
    assert_ps_starts("echo `cargo test`", &["echo `cargo test`"]);
    assert_ps_starts("echo `;cargo test", &["echo `;cargo test"]);
    assert_ps_starts("echo a`|cargo test", &["echo a`|cargo test"]);
    assert_eq!(command_starts("echo `;cargo test"), None);
}

#[test]
fn a_powershell_backtick_escapes_inside_double_quotes() {
    assert_ps_starts(
        "todo add --summary \"run `uv run pytest` later\"",
        &["todo add --summary \"run `uv run pytest` later\""],
    );
    assert_ps_starts(
        "todo add --summary \"first`nsecond\" --verify \"uv run pytest -q\"",
        &["todo add --summary \"first`nsecond\" --verify \"uv run pytest -q\""],
    );
    assert_ps_starts("\"a`\"b\" c", &["a\"b c"]);
}

#[test]
fn a_powershell_backtick_before_a_line_break_continues_the_line() {
    assert_ps_starts("echo x `\ncargo test", &["echo x `\ncargo test"]);
    assert_ps_starts("echo x `\r\ncargo test", &["echo x `\r\ncargo test"]);
    assert_ps_starts("echo x`\ny\ncargo test", &["echo x`\ny", "cargo test"]);
}

#[test]
fn a_powershell_backslash_is_an_ordinary_character() {
    assert_ps_starts(
        "\"C:\\tools\\cargo.exe\" test",
        &["C:\\tools\\cargo.exe test", "cargo test"],
    );
    assert_ps_starts("echo \"a\\\"; cargo test", &["echo \"a\\\"", "cargo test"]);
}

#[test]
fn powershell_single_quotes_are_literal_with_a_doubled_quote() {
    assert_ps_starts("'cargo''s' test", &["cargo's test"]);
    assert_ps_starts("echo '$(cargo test)'", &["echo '$(cargo test)'"]);
    assert_ps_starts("echo 'a `'; cargo test", &["echo 'a `'", "cargo test"]);
    assert_eq!(
        command_starts_in("echo 'it''s; cargo test", Dialect::PowerShell),
        None
    );
}

#[test]
fn powershell_double_quotes_take_a_doubled_quote() {
    assert_ps_starts("\"a\"\"b\" c", &["a\"b c"]);
    assert_ps_starts(
        "echo \"say \"\"cargo test\"\"\"",
        &["echo \"say \"\"cargo test\"\"\""],
    );
}

#[test]
fn powershell_subexpressions_are_split() {
    assert_ps_starts(
        "echo \"$(cargo test)\"",
        &["cargo test", "echo \"$(cargo test)\""],
    );
    assert_ps_starts("echo $(cargo test)", &["cargo test", "echo $(cargo test)"]);
    assert_eq!(
        command_starts_in("echo \"$(cargo test\"", Dialect::PowerShell),
        None
    );
}

#[test]
fn a_literal_powershell_here_string_is_never_a_command_start() {
    assert_ps_starts(
        "@'\nuv run pytest tests/test_x.py -q\n$(cargo test)\n'@ | todo add --from -",
        &["todo add --from -"],
    );
    assert_ps_starts(
        "@'  \r\nit's \"quoted\" `n\r\n'@ | todo add --from -",
        &["todo add --from -"],
    );
    assert_ps_starts("@'\n x\n '@ still inside\n'@\ncargo test", &["cargo test"]);
}

#[test]
fn an_expanding_powershell_here_string_splits_only_its_subexpressions() {
    assert_ps_starts(
        "@\"\nuv run pytest \"quoted\"\n$(cargo test)\n\"@ | todo add --from -",
        &["cargo test", "todo add --from -"],
    );
}

#[test]
fn an_unterminated_powershell_here_string_cannot_be_split() {
    assert_eq!(
        command_starts_in("@'\ncargo test\n", Dialect::PowerShell),
        None
    );
    assert_eq!(
        command_starts_in("@\"\ncargo test", Dialect::PowerShell),
        None
    );
}

#[test]
fn powershell_comments_are_not_commands() {
    assert_ps_starts("echo done # cargo test later", &["echo done"]);
    assert_ps_starts("# cargo test\ncargo check", &["cargo check"]);
    assert_ps_starts("<# cargo test\nmore #> cargo check", &["cargo check"]);
    assert_eq!(
        command_starts_in("<# cargo test", Dialect::PowerShell),
        None
    );
}

#[test]
fn powershell_has_no_here_documents() {
    assert_ps_starts("echo x <<EOF\ncargo test", &["echo x <<EOF", "cargo test"]);
    assert_eq!(command_starts("echo x <<EOF\ncargo test"), None);
}

#[test]
fn the_powershell_call_operator_starts_its_program() {
    assert_ps_starts(
        "& \"C:\\tools\\cargo.exe\" test",
        &["C:\\tools\\cargo.exe test", "cargo test"],
    );
    assert_ps_starts("& uv run pytest", &["uv run pytest", "pytest"]);
    assert_ps_starts(
        "cargo check 2>&1 | tee x.log",
        &["cargo check 2>&1", "tee x.log"],
    );
}

#[test]
fn powershell_separators_match_posix() {
    assert_ps_starts(
        "a; b | c || d && e\ng(h)",
        &["a", "b", "c", "d", "e", "g", "h"],
    );
    assert_ps_starts("if ($x) { cargo test }", &["$x", "cargo test"]);
}

#[test]
fn nested_scripts_are_split_in_their_own_dialect() {
    assert_ps_starts(
        "bash -c 'echo `cargo test`'",
        &[
            "bash -c 'echo `cargo test`'",
            "cargo test",
            "echo `cargo test`",
        ],
    );
    assert_ps_starts(
        "cmd /c 'echo `cargo test`'",
        &[
            "cmd /c 'echo `cargo test`'",
            "cargo test",
            "echo `cargo test`",
        ],
    );
    assert_starts(
        "pwsh -Command 'echo \"run `cargo test` now\"'",
        &[
            "pwsh -Command 'echo \"run `cargo test` now\"'",
            "echo \"run `cargo test` now\"",
        ],
    );
    assert_starts(
        "pwsh -Command \"cd x; uv run pytest\"",
        &[
            "pwsh -Command \"cd x; uv run pytest\"",
            "cd x",
            "uv run pytest",
            "pytest",
        ],
    );
}
