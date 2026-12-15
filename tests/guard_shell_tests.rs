//! Integration tests for `guard::shell::command_starts` (T-054): the texts
//! where a command starts in a shell command line, which the phase rules match
//! test and build patterns against.

use phase::guard::shell::command_starts;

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
