//! Integration tests for `guard::shell::command_starts` (T-054): the texts
//! where a command starts in a shell command line, which the phase rules match
//! test and build patterns against.

use phase::guard::shell::{Dialect, command_starts, command_starts_in};

/// The command starts of `command`, which must be splittable.
fn starts(command: &str) -> Vec<String> {
    command_starts(command).unwrap_or_else(|| panic!("`{command}` should split"))
}

fn assert_starts(command: &str, expected: &[&str]) {
    assert_eq!(starts(command), expected, "command: `{command}`");
}

// ---- segments ----

#[test]
fn a_single_command_is_one_start() {
    assert_starts("cargo test", &["cargo test"]);
    assert_starts("  cargo test --all  ", &["cargo test --all"]);
}

#[test]
fn segments_end_at_unquoted_separators() {
    assert_starts("cd x && cargo test", &["cd x", "cargo test"]);
    assert_starts(
        "a; b | c || d && e & f\ng(h)",
        &["a", "b", "c", "d", "e", "f", "g", "h"],
    );
    assert_starts("ls | cargo test", &["ls", "cargo test"]);
    assert_starts("cargo fmt\r\ncargo check", &["cargo fmt", "cargo check"]);
}

#[test]
fn subshells_and_groups_start_commands() {
    assert_starts("(cargo test)", &["cargo test"]);
    assert_starts(
        "(cd x; cargo test) && echo ok",
        &["cd x", "cargo test", "echo ok"],
    );
    assert_starts("{ cargo test; }", &["cargo test"]);
}

#[test]
fn an_empty_text_has_no_starts() {
    assert_starts("", &[]);
    assert_starts("   ", &[]);
    assert_starts(";;", &[]);
}

#[test]
fn redirections_do_not_split_or_start_a_command() {
    assert_starts(
        "cargo check 2>&1 | tee check.log",
        &["cargo check 2>&1", "tee check.log"],
    );
    assert_starts("cargo check &> check.log", &["cargo check &> check.log"]);
    assert_starts("> out.txt cargo test", &["cargo test"]);
}

#[test]
fn comments_are_not_commands() {
    assert_starts("echo done # cargo test later", &["echo done"]);
    assert_starts("# cargo test\ncargo check", &["cargo check"]);
}

#[test]
fn shell_keywords_are_skipped() {
    assert_starts(
        "if cargo test; then echo ok; fi",
        &["cargo test", "echo ok", "fi"],
    );
    assert_starts(
        "while true; do cargo test; done",
        &["true", "cargo test", "done"],
    );
    assert_starts("! cargo test", &["cargo test"]);
}

// ---- assignments and wrappers ----

#[test]
fn leading_assignments_are_skipped() {
    assert_starts("FOO=1 cargo test", &["cargo test"]);
    assert_starts("FOO=1 BAR=\"a b\" cargo test", &["cargo test"]);
    assert_starts("echo FOO=1", &["echo FOO=1"]);
}

#[test]
fn wrappers_are_skipped() {
    for command in [
        "sudo cargo test",
        "sudo -u root cargo test",
        "time cargo test",
        "time -p cargo test",
        "env cargo test",
        "env -i FOO=1 cargo test",
        "nohup cargo test",
        "command cargo test",
        "exec cargo test",
        "nice -n 10 cargo test",
        "timeout 60 cargo test",
        "call cargo test",
        "start cargo test",
        "start /b /wait cargo test",
        "start \"title\" /min cargo test",
        "sudo env FOO=1 time cargo test",
    ] {
        assert_starts(command, &["cargo test"]);
    }
}

#[test]
fn runner_prefixes_give_the_whole_command_and_the_program() {
    assert_starts("python -m pytest -q", &["python -m pytest -q", "pytest -q"]);
    assert_starts("uv run pytest", &["uv run pytest", "pytest"]);
    assert_starts("npx jest --watch", &["npx jest --watch", "jest --watch"]);
    assert_starts("python script.py", &["python script.py"]);
}

#[test]
fn quoted_and_path_qualified_programs_are_also_given_by_file_name() {
    assert_starts("\"cargo\" test", &["cargo test"]);
    assert_starts(
        "/usr/bin/cargo test",
        &["/usr/bin/cargo test", "cargo test"],
    );
    assert_starts(
        "\"C:\\tools\\cargo.exe\" test",
        &["C:\\tools\\cargo.exe test", "cargo test"],
    );
    assert_starts("cargo.exe test", &["cargo.exe test", "cargo test"]);
}

// ---- nested shells ----

#[test]
fn bash_c_scripts_are_split() {
    assert_starts(
        "bash -c 'cargo test && echo ok'",
        &["bash -c 'cargo test && echo ok'", "cargo test", "echo ok"],
    );
    assert_starts(
        "sh -lc \"cd x && cargo test\"",
        &["sh -lc \"cd x && cargo test\"", "cd x", "cargo test"],
    );
    assert_starts(
        "bash -o pipefail -c 'cargo test'",
        &["bash -o pipefail -c 'cargo test'", "cargo test"],
    );
    assert_starts("bash script.sh", &["bash script.sh"]);
}

#[test]
fn cmd_c_scripts_are_split() {
    assert_starts(
        "cmd /c \"cargo test\"",
        &["cmd /c \"cargo test\"", "cargo test"],
    );
    assert_starts(
        "cmd.exe /s /c \"cargo build\"",
        &[
            "cmd.exe /s /c \"cargo build\"",
            "cmd /s /c \"cargo build\"",
            "cargo build",
        ],
    );
    assert_starts("cmd /K cargo test", &["cmd /K cargo test", "cargo test"]);
}

#[test]
fn powershell_command_scripts_are_split() {
    assert_starts(
        "pwsh -Command \"cargo test\"",
        &["pwsh -Command \"cargo test\"", "cargo test"],
    );
    assert_starts(
        "pwsh -NoProfile -ExecutionPolicy Bypass -c \"cd x; cargo test\"",
        &[
            "pwsh -NoProfile -ExecutionPolicy Bypass -c \"cd x; cargo test\"",
            "cd x",
            "cargo test",
        ],
    );
    assert_starts(
        "powershell.exe -c cargo test",
        &[
            "powershell.exe -c cargo test",
            "powershell -c cargo test",
            "cargo test",
        ],
    );
    assert_starts("pwsh -File build.ps1", &["pwsh -File build.ps1"]);
}

#[test]
fn an_encoded_powershell_command_cannot_be_split() {
    assert_eq!(command_starts("pwsh -EncodedCommand ZQBjAGgAbwA="), None);
    assert_eq!(command_starts("powershell -enc ZQBjAGgAbwA="), None);
    assert_eq!(command_starts("pwsh -ec ZQBjAGgAbwA="), None);
}

#[test]
fn shells_nest() {
    let found = starts("bash -c \"cmd /c 'cargo test'\"");
    assert!(found.contains(&"cargo test".to_string()), "{found:?}");
}

// ---- substitutions and quotes ----

#[test]
fn substitutions_in_double_quotes_and_unquoted_are_split() {
    assert_starts(
        "echo \"$(cargo test)\"",
        &["cargo test", "echo \"$(cargo test)\""],
    );
    assert_starts("echo $(cargo test)", &["cargo test", "echo $(cargo test)"]);
    assert_starts(
        "echo \"`cargo test`\"",
        &["cargo test", "echo \"`cargo test`\""],
    );
    assert_starts(
        "echo \"$(cd x && cargo test)\"",
        &["cd x", "cargo test", "echo \"$(cd x && cargo test)\""],
    );
    assert_starts("echo $((1 + 2))", &["1 + 2", "echo $((1 + 2))"]);
}

#[test]
fn single_quotes_stay_literal() {
    assert_starts("echo 'cargo test'", &["echo 'cargo test'"]);
    assert_starts("echo '$(cargo test)'", &["echo '$(cargo test)'"]);
    assert_starts("echo '`cargo test`'", &["echo '`cargo test`'"]);
    assert_starts("echo 'a; cargo test | b'", &["echo 'a; cargo test | b'"]);
}

#[test]
fn quoted_arguments_of_other_programs_are_not_command_starts() {
    assert_starts(
        "todo add \"Fix it\" --verify \"cargo test --test x\"",
        &["todo add \"Fix it\" --verify \"cargo test --test x\""],
    );
    assert_starts(
        "git commit -m \"needs cargo test; later\"",
        &["git commit -m \"needs cargo test; later\""],
    );
    assert_starts(
        "grep -n \"cargo test\" README.md",
        &["grep -n \"cargo test\" README.md"],
    );
    assert_starts("echo a\\;cargo test", &["echo a\\;cargo test"]);
}

// ---- here-documents ----

#[test]
fn quoted_here_document_bodies_are_skipped() {
    let command = "git commit -m \"$(cat <<'EOF'\nT-054: guard\n\ncargo test runs in TEST; don't run it now\nEOF\n)\"";
    let found = starts(command);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0], "cat <<'EOF'");
    assert!(found[1].starts_with("git commit -m"), "{found:?}");
}

#[test]
fn unquoted_here_document_bodies_split_their_substitutions() {
    assert_starts(
        "cat <<EOF\nhello\n$(cargo test)\nEOF\necho done",
        &["cat <<EOF", "cargo test", "echo done"],
    );
}

#[test]
fn an_unterminated_here_document_cannot_be_split() {
    assert_eq!(command_starts("cat <<EOF\ncargo test"), None);
    assert_eq!(command_starts("cat <<EOF"), None);
}

// ---- unbalanced text ----

#[test]
fn unbalanced_quotes_cannot_be_split() {
    assert_eq!(command_starts("echo \"cargo test"), None);
    assert_eq!(command_starts("echo 'cargo test"), None);
    assert_eq!(command_starts("echo `cargo test"), None);
    assert_eq!(command_starts("bash -c \"echo 'x\""), None);
}

#[test]
fn unbalanced_parentheses_cannot_be_split() {
    assert_eq!(command_starts("(cargo test"), None);
    assert_eq!(command_starts("cargo test)"), None);
    assert_eq!(command_starts("echo $(cargo test"), None);
    assert_eq!(command_starts("echo \"$(cargo test\""), None);
}

#[test]
fn too_deep_nesting_cannot_be_split() {
    let deep = format!("{}cargo test{}", "$(".repeat(20), ")".repeat(20));
    assert_eq!(command_starts(&deep), None);
    let shallow = format!("{}cargo test{}", "$(".repeat(3), ")".repeat(3));
    assert!(starts(&shallow).contains(&"cargo test".to_string()));
}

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
