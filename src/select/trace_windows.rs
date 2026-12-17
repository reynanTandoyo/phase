//! Windows Detours-based process tracer (M25, T-202, DEC-045).
//!
//! Embeds `phase_trace_launch.exe`, `phase_trace64.dll` and (when the x86 MSVC
//! toolchain is present at build time) `phase_trace32.dll`, extracts them once
//! to `<phase_dir>/tracer/<sha256-prefix>/` via atomic writes, runs commands
//! through `runner::run_shell` wrapped in the launcher, and parses the per-PID
//! `.log` files into a [`TraceLog`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::atomic::write_atomic;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{self, RunOptions, RunOutcome};
use crate::select::trace::{TraceLog, Tracer};
use crate::state::PHASE_DIR_NAME;

#[cfg(has_trace_bins)]
const LAUNCH_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/phase_trace_launch.exe"));
#[cfg(has_trace_bins)]
const TRACE64_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/phase_trace64.dll"));
#[cfg(all(has_trace_bins, has_trace32))]
const TRACE32_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/phase_trace32.dll"));
#[cfg(not(all(has_trace_bins, has_trace32)))]
const TRACE32_DLL: &[u8] = &[];

/// Subdirectory under `<phase_dir>` where tracer binaries are unpacked.
const TRACER_DIR_NAME: &str = "tracer";

/// Extracted tracer binaries on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedBinaries {
    /// Directory containing the unpacked binaries.
    pub dir: PathBuf,
    /// Path to `phase_trace_launch.exe`.
    pub launcher: PathBuf,
    /// Path to `phase_trace64.dll`.
    pub dll64: PathBuf,
    /// Path to `phase_trace32.dll`, when built.
    pub dll32: Option<PathBuf>,
}

/// One process header (`P <pid> <ppid> <exe>`) recorded by the tracer DLL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracedProcess {
    /// Windows process ID.
    pub pid: u32,
    /// Parent process ID.
    pub parent_pid: u32,
    /// Full path to the process executable.
    pub exe: String,
}

/// Parsed contents of a tracer log directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedTrace {
    /// Aggregated file observations and untraceable markers.
    pub log: TraceLog,
    /// Process header lines (`P`) from all log files.
    pub processes: Vec<TracedProcess>,
    /// Process IDs that wrote an end marker (`E`) at DLL detach.
    pub ended: BTreeSet<u32>,
    /// Traced process IDs (`P`) without an end marker (`E`): processes that
    /// were killed, for example by `taskkill /f`. Kept for debugging only; the
    /// hook writes every line before it returns to its caller, so their logs
    /// are complete and the trace stays valid.
    pub ended_without_report: BTreeSet<u32>,
    /// Child process IDs (`C`) launched under the tracer.
    pub children: BTreeSet<u32>,
    /// Process IDs (`J`) observed entering the launcher's Job object.
    pub job_pids: BTreeSet<u32>,
    /// Image path of a `J` process, when the launcher could read it.
    pub job_images: BTreeMap<u32, String>,
    /// Detours helper process IDs (`H`).
    pub helper_pids: BTreeSet<u32>,
}

/// The Windows Detours tracer.
#[derive(Debug, Clone, Default)]
pub struct WindowsTracer {
    /// Explicit `<phase_dir>` to unpack binaries into; when `None`, resolved
    /// from the current git repository or the system temp directory.
    phase_dir: Option<PathBuf>,
}

impl WindowsTracer {
    /// Creates a Windows tracer using the default phase directory.
    pub fn new() -> Self {
        Self { phase_dir: None }
    }

    /// Creates a Windows tracer that unpacks its binaries under `phase_dir`.
    pub fn in_dir(phase_dir: impl Into<PathBuf>) -> Self {
        Self {
            phase_dir: Some(phase_dir.into()),
        }
    }

    /// Resolves the phase directory where tracer binaries are cached.
    fn resolve_phase_dir(&self) -> PathBuf {
        if let Some(dir) = &self.phase_dir {
            return dir.clone();
        }
        if let Ok(cwd) = std::env::current_dir()
            && let Ok(repo) = Repo::discover(&cwd)
        {
            return repo.common_dir().join(PHASE_DIR_NAME);
        }
        std::env::temp_dir().join(PHASE_DIR_NAME)
    }

    /// Extracts the embedded tracer binaries once into
    /// `<phase_dir>/tracer/<sha256-prefix>/`.
    pub fn ensure_extracted(&self) -> Result<ExtractedBinaries, PhaseError> {
        #[cfg(not(has_trace_bins))]
        {
            Err(PhaseError::command_failed(
                "Windows tracer binaries were not built for this target",
            ))
        }
        #[cfg(has_trace_bins)]
        {
            let dir = self
                .resolve_phase_dir()
                .join(TRACER_DIR_NAME)
                .join(bundle_hash_prefix());
            fs::create_dir_all(&dir)?;

            let launcher = dir.join("phase_trace_launch.exe");
            let dll64 = dir.join("phase_trace64.dll");
            extract_once(&launcher, LAUNCH_EXE)?;
            extract_once(&dll64, TRACE64_DLL)?;

            let dll32 = if TRACE32_DLL.is_empty() {
                None
            } else {
                let path = dir.join("phase_trace32.dll");
                extract_once(&path, TRACE32_DLL)?;
                Some(path)
            };

            Ok(ExtractedBinaries {
                dir,
                launcher,
                dll64,
                dll32,
            })
        }
    }
}

impl Tracer for WindowsTracer {
    fn check(&self) -> Result<(), String> {
        self.ensure_extracted()
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    fn run(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        let bins = self.ensure_extracted()?;
        fs::create_dir_all(log_dir)?;

        let dll32_arg = bins
            .dll32
            .as_ref()
            .map_or_else(|| "-".to_string(), |path| path.display().to_string());
        // The command goes to the launcher in a file: on the launcher's own
        // command line it would be parsed by the cmd that starts the launcher
        // and again by the cmd the launcher starts, which breaks quoted pipes
        // and redirections. The file sits next to the log folder, not in it.
        let command_file = log_dir.with_extension("cmd.txt");
        fs::write(&command_file, command.as_bytes())?;
        let wrapped = format!(
            "\"{}\" \"{}\" \"{}\" \"{}\" --command-file \"{}\"",
            bins.launcher.display(),
            bins.dll64.display(),
            dll32_arg,
            log_dir.display(),
            command_file.display(),
        );

        let outcome = runner::run_shell(&wrapped, options);
        let _ = fs::remove_file(&command_file);
        let outcome = outcome?;
        let parsed = parse_log_dir(log_dir)?;
        Ok((outcome, parsed.log))
    }
}

/// First 16 hex characters of the SHA-256 over the embedded tracer binaries.
#[cfg(has_trace_bins)]
fn bundle_hash_prefix() -> String {
    let mut hasher = Sha256::new();
    hasher.update(LAUNCH_EXE);
    hasher.update(TRACE64_DLL);
    hasher.update(TRACE32_DLL);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Writes `bytes` to `path` atomically if it does not already exist with the
/// expected length.
#[cfg(has_trace_bins)]
fn extract_once(path: &Path, bytes: &[u8]) -> Result<(), PhaseError> {
    if already_extracted(path, bytes.len()) {
        return Ok(());
    }
    match write_atomic(path, bytes) {
        Ok(()) => Ok(()),
        Err(_) if already_extracted(path, bytes.len()) => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(has_trace_bins)]
fn already_extracted(path: &Path, expected_len: usize) -> bool {
    fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.len() == u64::try_from(expected_len).unwrap_or(0))
}

/// Parses every `.log` file in `log_dir` into a [`ParsedTrace`].
pub fn parse_log_dir(log_dir: &Path) -> Result<ParsedTrace, PhaseError> {
    let mut files: Vec<PathBuf> = Vec::new();
    if log_dir.is_dir() {
        for entry in fs::read_dir(log_dir)? {
            let path = entry?.path();
            let is_log = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("log"));
            if is_log && path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();

    let mut parsed = ParsedTrace::default();
    let mut traced_pids: BTreeSet<u32> = BTreeSet::new();

    for file in files {
        let bytes = fs::read(&file)?;
        let content = String::from_utf8_lossy(&bytes);
        for raw_line in content.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("P ") {
                if let Some(proc_info) = parse_process_line(rest) {
                    traced_pids.insert(proc_info.pid);
                    if !proc_info.exe.is_empty() {
                        parsed.log.opened.insert(proc_info.exe.clone());
                    }
                    parsed.processes.push(proc_info);
                }
            } else if let Some(rest) = line.strip_prefix("E ") {
                if let Ok(pid) = rest.trim().parse::<u32>() {
                    parsed.ended.insert(pid);
                }
            } else if let Some(rest) = line.strip_prefix("J ") {
                if let Some((pid, image)) = parse_job_line(rest) {
                    parsed.job_pids.insert(pid);
                    if let Some(image) = image {
                        parsed.job_images.insert(pid, image);
                    }
                }
            } else if let Some(rest) = line.strip_prefix("H ") {
                if let Ok(pid) = rest.trim().parse::<u32>() {
                    parsed.helper_pids.insert(pid);
                }
            } else if let Some(rest) = line.strip_prefix("C ") {
                if let Ok(pid) = rest.trim().parse::<u32>() {
                    parsed.children.insert(pid);
                }
            } else if let Some(rest) = line.strip_prefix("O ") {
                if !rest.is_empty() {
                    parsed.log.opened.insert(rest.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("W ") {
                if !rest.is_empty() {
                    parsed.log.written.insert(rest.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("A ") {
                if !rest.is_empty() {
                    parsed.log.absent.insert(rest.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("L ") {
                if !rest.is_empty() {
                    parsed.log.listed.insert(rest.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("U ")
                && !rest.is_empty()
            {
                // The text after `U ` is the reason --explain and --dry-run print,
                // so the hook puts the API and the raw name in it (T-230).
                parsed.log.mark_untraceable(rest);
            }
        }
    }

    for child_pid in &parsed.children {
        if !traced_pids.contains(child_pid) {
            parsed
                .log
                .mark_untraceable(format!("child {child_pid} was not traced"));
        }
    }

    // A process without an `E` line was killed: its log is still complete,
    // because the hook writes each line before it returns to its caller. A
    // failed write deletes the whole log instead, which leaves a `J` line
    // without a `P` line and is caught below.
    parsed.ended_without_report = traced_pids
        .iter()
        .filter(|pid| !parsed.ended.contains(pid))
        .copied()
        .collect();

    let conhost = system_conhost_path();
    for job_pid in &parsed.job_pids {
        if !traced_pids.contains(job_pid) && !parsed.helper_pids.contains(job_pid) {
            // The conhost.exe Windows starts for a console child created with
            // CREATE_NO_WINDOW joins the job but never loads the tracer DLL.
            let is_conhost = match (parsed.job_images.get(job_pid), conhost.as_deref()) {
                (Some(image), Some(conhost)) => same_path(image, conhost),
                _ => false,
            };
            if is_conhost {
                continue;
            }
            parsed.log.mark_untraceable(format!(
                "process {job_pid} was started outside the traced path"
            ));
        }
    }

    if traced_pids.is_empty() && parsed.log.untraceable.is_none() {
        parsed.log.mark_untraceable("no traced process wrote a log");
    }

    Ok(parsed)
}

/// Parses the rest of a `J <pid> [<image path>]` line.
fn parse_job_line(rest: &str) -> Option<(u32, Option<String>)> {
    let rest = rest.trim();
    let (pid_text, image) = match rest.split_once(char::is_whitespace) {
        Some((pid_text, image)) => (pid_text, image.trim()),
        None => (rest, ""),
    };
    let pid = pid_text.parse::<u32>().ok()?;
    let image = (!image.is_empty()).then(|| image.to_string());
    Some((pid, image))
}

/// `%SystemRoot%\System32\conhost.exe`, when `SystemRoot` is known.
fn system_conhost_path() -> Option<String> {
    let root = std::env::var("SystemRoot")
        .or_else(|_| std::env::var("windir"))
        .ok()?;
    let root = root.trim_end_matches(['\\', '/']);
    if root.is_empty() {
        return None;
    }
    Some(format!("{root}\\System32\\conhost.exe"))
}

/// Case-insensitive path comparison that treats `/` and `\` alike.
fn same_path(left: &str, right: &str) -> bool {
    let normalize = |path: &str| path.replace('/', "\\").to_lowercase();
    normalize(left) == normalize(right)
}

fn parse_process_line(rest: &str) -> Option<TracedProcess> {
    let mut parts = rest.splitn(3, ' ');
    let pid = parts.next()?.parse::<u32>().ok()?;
    let parent_pid = parts.next()?.parse::<u32>().ok()?;
    let exe = parts.next()?.to_string();
    Some(TracedProcess {
        pid,
        parent_pid,
        exe,
    })
}
