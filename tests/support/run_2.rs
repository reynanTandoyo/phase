//! Shared helpers of the `run_*` tests.

#![allow(dead_code)]

use super::support1::*;
use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::RunUsage;
use phase::state::Baseline;
use std::fs;
use std::path::Path;

// ------------------------------------------------------------ baseline failures (T-174)

pub fn make_baseline(sha: &str, failed_steps: &[&str], accepted_at: Option<&str>) -> Baseline {
    Baseline {
        sha: sha.to_owned(),
        at: "2026-01-01T00:00:00Z".to_owned(),
        failed_steps: failed_steps.iter().map(|s| (*s).to_owned()).collect(),
        step_count: 3,
        duration_ms: 100,
        accepted_at: accepted_at.map(str::to_owned),
    }
}

// ------------------------------------------------------------ test stages (DEC-064)

impl TestRepo {
    /// Writes an accepted config with `test_cmd` and one `[[test_stages]]`
    /// table per `(name, cmd)`, in order. The commands are TOML literal strings.
    pub fn write_accepted_config_with_stages(&self, test_cmd: &str, stages: &[(&str, &str)]) {
        let mut toml = format!(
            "test_cmd = '{test_cmd}'\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\n"
        );
        for (name, cmd) in stages {
            toml.push_str(&format!(
                "\n[[test_stages]]\nname = \"{name}\"\ncmd = '{cmd}'\n"
            ));
        }
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// The trimmed, non-empty lines of a file in the repo root, or none when it is missing.
    pub fn file_lines(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.repo.root().join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect()
    }
}

/// Appends `line` to the file `path`.
pub fn append_line(path: &Path, line: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    std::io::Write::write_all(&mut file, format!("{line}\n").as_bytes()).unwrap();
}

pub fn run_test_args() -> RunArgs {
    RunArgs {
        target: RunTarget::Test(RunTestArgs::default()),
        no_wait: false,
        priority: None,
    }
}

pub fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_owned()).collect()
}

/// The `run_test` details of the newest journal entry.
pub fn last_run_details(env: &TestRepo) -> serde_json::Value {
    let journal = env.store.read_journal().unwrap();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "run_test");
    last.details.clone()
}

pub fn last_journal_entry(env: &TestRepo, action: &str) -> serde_json::Value {
    let journal = fs::read_to_string(env.store.journal_path()).unwrap();
    journal
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .rfind(|entry| entry["action"] == action)
        .unwrap_or_else(|| panic!("no journal entry with action `{action}`"))
}

pub fn usage(cpu_ms: Option<u64>, peak_memory_bytes: Option<u64>) -> RunUsage {
    RunUsage {
        cpu_ms,
        peak_memory_bytes,
    }
}

impl TestRepo {
    pub fn write_marks(&self, name: &str, lines: &[String]) {
        fs::write(self.repo.root().join(".git").join(name), lines.concat()).unwrap();
    }

    pub fn accept_test_cmd(&self, test_cmd: &str, rest: &str) {
        let toml = format!("test_cmd = {test_cmd:?}\nlive_check_cmd = \"exit 0\"\n{rest}");
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// No file of a finished run stays behind.
    pub fn assert_no_selection_file(&self) {
        let run_dir = self.store.phase_dir().join("run");
        let left: Vec<_> = fs::read_dir(run_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("test-selection"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
