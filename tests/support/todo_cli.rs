//! Shared helpers of the `todo_cli_*` tests.

#![allow(dead_code)]

use phase::todo_cli::TodoCli;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

/// What the fake `todo` prints on stdout and stderr, and the code it exits with.
#[derive(Clone)]
pub struct Reply {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

impl Reply {
    pub fn new(stdout: &str, stderr: &str, exit_code: i32) -> Self {
        Self {
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            exit_code,
        }
    }
}

pub struct FakeTodo {
    pub _dir: TempDir,
    pub script: PathBuf,
    /// Where the script writes the arguments of each call.
    pub args_log: PathBuf,
}

impl FakeTodo {
    pub fn new(stdout: &str, stderr: &str, exit_code: i32) -> Self {
        let reply = Reply::new(stdout, stderr, exit_code);
        Self::by_fields(reply.clone(), reply)
    }

    /// A fake whose reply depends on its arguments: `with_fields` when the
    /// call carries `--fields`, `plain` otherwise.
    pub fn by_fields(with_fields: Reply, plain: Reply) -> Self {
        let dir = TempDir::new().expect("create temp dir");
        let args_log = dir.path().join("args.txt");
        let write = |name: &str, body: &str| {
            let path = dir.path().join(name);
            fs::write(&path, body).expect("write fixture");
            path
        };
        let with_out = write("with_stdout.txt", &with_fields.stdout);
        let with_err = write("with_stderr.txt", &with_fields.stderr);
        let plain_out = write("plain_stdout.txt", &plain.stdout);
        let plain_err = write("plain_stderr.txt", &plain.stderr);

        #[cfg(windows)]
        let script = {
            let path = dir.path().join("fake_todo.cmd");
            let content = format!(
                "@echo off\r\necho %*> \"{}\"\r\necho %* | findstr /C:\"--fields\" >nul\r\nif errorlevel 1 goto plain\r\ntype \"{}\"\r\ntype \"{}\" 1>&2\r\nexit /b {}\r\n:plain\r\ntype \"{}\"\r\ntype \"{}\" 1>&2\r\nexit /b {}\r\n",
                args_log.display(),
                with_out.display(),
                with_err.display(),
                with_fields.exit_code,
                plain_out.display(),
                plain_err.display(),
                plain.exit_code
            );
            fs::write(&path, content).expect("write fake_todo.cmd");
            path
        };

        #[cfg(unix)]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join("fake_todo.sh");
            let content = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"{}\"\ncase \"$*\" in\n*--fields*)\ncat \"{}\"\ncat \"{}\" >&2\nexit {}\n;;\nesac\ncat \"{}\"\ncat \"{}\" >&2\nexit {}\n",
                args_log.display(),
                with_out.display(),
                with_err.display(),
                with_fields.exit_code,
                plain_out.display(),
                plain_err.display(),
                plain.exit_code
            );
            fs::write(&path, content).expect("write fake_todo.sh");
            let mut perms = fs::metadata(&path).expect("metadata").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).expect("chmod +x");
            path
        };

        Self {
            _dir: dir,
            script,
            args_log,
        }
    }

    pub fn cli(&self) -> TodoCli {
        TodoCli::new(&self.script)
    }

    /// The arguments of the fake's last call, as one line.
    pub fn last_args(&self) -> String {
        fs::read_to_string(&self.args_log)
            .expect("the fake todo records its arguments")
            .trim()
            .to_owned()
    }
}

pub const SHOW_DONE_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-003","title":"Implement typed PhaseError exit codes (0/1/2/3) and minimal lib/main entrypoints","section":"Tasks","archived":false,"status":"done","owner":"phase-T-003-claude","claimed":null,"stale":false,"priority":"P1","difficulty":"1","type":"feature","area":"cli","goal":null,"milestone":"T-001","milestones":[{"id":"T-001","title":"[M1] Project bootstrap","status":"open"}],"children":[],"depends":["T-002"],"notes":[{"date":"2026-12-15","agent":"antigravity","text":"added","line":65},{"date":"2026-12-15","agent":"phase-T-003-claude","text":"done — Added PhaseError with 11 typed variants.","line":66}],"extra_unknown_field":true},"warnings":[]}"#;

pub const SHOW_CLAIMED_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-033","title":"Implement the todo CLI adapter","section":"Tasks","status":"claimed","owner":"phase-T-033-antigravity","difficulty":"2","type":"feature","milestone":"T-014","notes":[{"date":"2026-12-15","agent":"claude-opus-5.5","text":"added","line":559}]},"warnings":[]}"#;

pub const VERIFY_WAVE_PASS_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-001","T-002"],"failed":[],"given_back":[]},"warnings":[]}"#;

pub const VERIFY_WAVE_FAIL_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-001"],"failed":[{"task":"T-002","exit_code":1,"last_line":"test foo failed","timed_out":false,"log":".todo/logs/T-002.log"}],"given_back":["T-002"]},"warnings":[]}"#;

pub const VERIFY_WAVE_OTHER_ERROR_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":false,"error":{"code":"NO_FILE","message":"TODO.md not found"},"warnings":[]}"#;

/// `todo verify --retry-given-back` (todo 1.5.0): T-002 is made done again,
/// T-003 still fails and is given back.
pub const VERIFY_RETRY_MIXED_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-002"],"failed":[{"task":"T-003","exit_code":1,"last_line":"test bar failed","timed_out":false,"log":".todo/logs/T-003.log"}],"given_back":["T-003"]},"warnings":[]}"#;
