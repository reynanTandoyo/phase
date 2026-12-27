//! Windows Detours-based process tracer (M25, T-202, DEC-045).
//!
//! Embeds `phase_trace_launch.exe`, `phase_trace64.dll` and (when the x86 MSVC
//! toolchain is present at build time) `phase_trace32.dll`, extracts them once
//! to `<phase_dir>/tracer/<sha256-prefix>/` via atomic writes, runs commands
//! through `runner::run_shell` wrapped in the launcher, and parses the per-PID
//! `.log` files into a [`TraceLog`]. A run of several Flutter test files can
//! also be split into one log per file ([`ParsedTrace::split`], DEC-078).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::atomic::write_atomic;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{self, RunOptions, RunOutcome};
use crate::select::trace::{SplitTrace, TraceLog, Tracer};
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

/// The program `flutter test` starts once per test file.
const FLUTTER_TESTER_EXE: &str = "flutter_tester.exe";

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

/// The test file a `flutter_tester.exe` runs (`T <pid> <uri>`), recorded by
/// the tracer DLL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TesterFile {
    /// Process ID of the tester.
    pub pid: u32,
    /// Percent-encoded `file:` URI of the test file.
    pub uri: String,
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
    /// Image path of a `C` process, when the process that started it could
    /// read it.
    pub child_images: BTreeMap<u32, String>,
    /// Process IDs (`J`) observed entering the launcher's Job object.
    pub job_pids: BTreeSet<u32>,
    /// Image path of a `J` process, when the launcher could read it.
    pub job_images: BTreeMap<u32, String>,
    /// Detours helper process IDs (`H`).
    pub helper_pids: BTreeSet<u32>,
    /// The part of `log` that each traced process (`P`) observed. A child that
    /// was not traced makes the log of the process that started it (`C`)
    /// untraceable. Processes that had the same ID share one log.
    pub process_logs: BTreeMap<u32, TraceLog>,
    /// The part of `log` that belongs to no traced process, such as the
    /// launcher's own reasons.
    pub unplaced: TraceLog,
    /// Test files (`T`) by the tester process that ran them.
    pub tester_files: Vec<TesterFile>,
    /// Process IDs that several processes of the run had, one after another.
    pub reused_pids: BTreeSet<u32>,
}

impl ParsedTrace {
    /// Applies `add` to the merged log and to the log of process `owner`
    /// (`None`: to the unplaced log).
    fn record(&mut self, owner: Option<u32>, add: impl Fn(&mut TraceLog)) {
        add(&mut self.log);
        add(match owner {
            Some(pid) => self.process_logs.entry(pid).or_default(),
            None => &mut self.unplaced,
        });
    }

    /// `<pid> (<image path>)` for a reason, or the ID alone when no line names
    /// the program or several programs had the ID.
    fn name_process(&self, pid: u32) -> String {
        let image = self
            .child_images
            .get(&pid)
            .or_else(|| self.job_images.get(&pid));
        match image {
            Some(image) if !self.reused_pids.contains(&pid) => format!("{pid} ({image})"),
            _ => pid.to_string(),
        }
    }

    /// Splits the run by Flutter test file (DEC-078): a file gets the logs of
    /// its tester process and of all processes below it, by the parent IDs of
    /// the `P` lines. Everything else is shared.
    ///
    /// The run is not split when a tester does not name its file, two testers
    /// ran the same file, or a process ID was reused, because a log could then
    /// go to the wrong file.
    pub fn split(&self) -> SplitTrace {
        let testers = match self.testers() {
            Ok(testers) => testers,
            Err(reason) => return SplitTrace::not_split(self.log.clone(), reason),
        };
        let parents: BTreeMap<u32, u32> = self
            .processes
            .iter()
            .map(|process| (process.pid, process.parent_pid))
            .collect();

        let mut split = SplitTrace {
            shared: self.unplaced.clone(),
            ..SplitTrace::default()
        };
        for (pid, log) in &self.process_logs {
            // A tester below another tester (a test that runs `flutter test`)
            // belongs to both files.
            let mut placed = false;
            let mut seen: BTreeSet<u32> = BTreeSet::new();
            let mut current = Some(*pid);
            while let Some(ancestor) = current
                && seen.insert(ancestor)
            {
                if let Some(path) = testers.get(&ancestor) {
                    split.files.entry(path.clone()).or_default().add(log);
                    placed = true;
                }
                current = parents.get(&ancestor).copied();
            }
            if !placed {
                split.shared.add(log);
            }
        }
        split
    }

    /// The test file of each tester process, or why the run cannot be split.
    fn testers(&self) -> Result<BTreeMap<u32, String>, String> {
        if let Some(pid) = self.reused_pids.first() {
            return Err(format!("process id {pid} was used by several processes"));
        }
        let mut testers: BTreeMap<u32, String> = BTreeMap::new();
        for TesterFile { pid, uri } in &self.tester_files {
            let path = file_uri_to_path(uri).ok_or_else(|| {
                format!("tester process {pid} names a test file that is not a file URI: {uri}")
            })?;
            if let Some((other, _)) = testers.iter().find(|(_, known)| same_path(known, &path)) {
                return Err(format!(
                    "tester processes {other} and {pid} ran the same test file {path}"
                ));
            }
            if testers.insert(*pid, path).is_some() {
                return Err(format!(
                    "tester process {pid} names more than one test file"
                ));
            }
        }
        for process in &self.processes {
            if is_flutter_tester(&process.exe) && !testers.contains_key(&process.pid) {
                return Err(format!(
                    "tester process {} does not name its test file",
                    process.pid
                ));
            }
        }
        Ok(testers)
    }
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

    /// Runs `command` under the launcher and parses the logs it leaves.
    fn run_parsed(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, ParsedTrace), PhaseError> {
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
        Ok((outcome, parsed))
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
        let (outcome, parsed) = self.run_parsed(command, options, log_dir)?;
        Ok((outcome, parsed.log))
    }

    fn run_split(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let (outcome, parsed) = self.run_parsed(command, options, log_dir)?;
        Ok((outcome, parsed.split()))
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
    // `C` lines minus `P` lines of each process ID. Above zero, a child was
    // lost, also when a traced process got its ID later: a shell script starts
    // hundreds of short processes, and Windows uses their IDs again.
    let mut untraced_starts: BTreeMap<u32, i64> = BTreeMap::new();
    // Child process -> the process whose log has its `C` line.
    let mut starters: BTreeMap<u32, Option<u32>> = BTreeMap::new();

    for file in files {
        let bytes = fs::read(&file)?;
        let content = String::from_utf8_lossy(&bytes);
        // The process whose lines follow; none in the launcher's log.
        let mut owner: Option<u32> = None;
        for raw_line in content.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("P ") {
                if let Some(proc_info) = parse_process_line(rest) {
                    if !traced_pids.insert(proc_info.pid) {
                        parsed.reused_pids.insert(proc_info.pid);
                    }
                    *untraced_starts.entry(proc_info.pid).or_default() -= 1;
                    owner = Some(proc_info.pid);
                    parsed.record(owner, |log| {
                        if !proc_info.exe.is_empty() {
                            log.opened.insert(proc_info.exe.clone());
                        }
                    });
                    parsed.processes.push(proc_info);
                }
            } else if let Some(rest) = line.strip_prefix("T ") {
                if let Some((pid, uri)) = rest.split_once(' ')
                    && let Ok(pid) = pid.parse::<u32>()
                {
                    parsed.tester_files.push(TesterFile {
                        pid,
                        uri: uri.to_string(),
                    });
                }
            } else if let Some(rest) = line.strip_prefix("E ") {
                if let Ok(pid) = rest.trim().parse::<u32>() {
                    parsed.ended.insert(pid);
                }
            } else if let Some(rest) = line.strip_prefix("J ") {
                if let Some((pid, image)) = parse_pid_and_image(rest) {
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
                if let Some((pid, image)) = parse_pid_and_image(rest) {
                    parsed.children.insert(pid);
                    *untraced_starts.entry(pid).or_default() += 1;
                    if let Some(image) = image {
                        parsed.child_images.insert(pid, image);
                    }
                    // Every start writes one `C` line, so a second one is a
                    // new process, even when the first one was never traced.
                    if starters.insert(pid, owner).is_some() {
                        parsed.reused_pids.insert(pid);
                    }
                }
            } else if let Some(rest) = line.strip_prefix("O ") {
                if !rest.is_empty() {
                    parsed.record(owner, |log| {
                        log.opened.insert(rest.to_string());
                    });
                }
            } else if let Some(rest) = line.strip_prefix("W ") {
                if !rest.is_empty() {
                    parsed.record(owner, |log| {
                        log.written.insert(rest.to_string());
                    });
                }
            } else if let Some(rest) = line.strip_prefix("A ") {
                if !rest.is_empty() {
                    parsed.record(owner, |log| {
                        log.absent.insert(rest.to_string());
                    });
                }
            } else if let Some(rest) = line.strip_prefix("L ") {
                if !rest.is_empty() {
                    parsed.record(owner, |log| {
                        log.listed.insert(rest.to_string());
                    });
                }
            } else if let Some(rest) = line.strip_prefix("U ")
                && !rest.is_empty()
            {
                // The text after `U ` is the reason --explain and --dry-run print,
                // so the hook puts the API and the raw name in it (T-230).
                parsed.record(owner, |log| log.mark_untraceable(rest));
            }
        }
    }
    parsed
        .reused_pids
        .extend(parsed.helper_pids.intersection(&traced_pids));

    // Why each process without a log of its own makes the trace incomplete.
    let mut untraced: Vec<(u32, String)> = untraced_starts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(pid, _)| {
            let child = parsed.name_process(*pid);
            (*pid, format!("child {child} was not traced"))
        })
        .collect();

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
            let process = parsed.name_process(*job_pid);
            untraced.push((
                *job_pid,
                format!("process {process} was started outside the traced path"),
            ));
        }
    }
    for (pid, reason) in untraced {
        let starter = starters.get(&pid).copied().flatten();
        parsed.record(starter, |log| log.mark_untraceable(reason.as_str()));
    }

    if traced_pids.is_empty() && parsed.log.untraceable.is_none() {
        parsed.record(None, |log| {
            log.mark_untraceable("no traced process wrote a log");
        });
    }

    Ok(parsed)
}

/// Parses the rest of a `J <pid> [<image path>]` or `C <pid> [<image path>]`
/// line.
fn parse_pid_and_image(rest: &str) -> Option<(u32, Option<String>)> {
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

/// True when `exe` is the path of a `flutter_tester.exe`.
fn is_flutter_tester(exe: &str) -> bool {
    exe.rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(FLUTTER_TESTER_EXE))
}

/// The absolute path a `file:` URI names: `file:///C:/a%20b.dart` is
/// `C:\a b.dart`, `file://server/share/a.dart` is `\\server\share\a.dart`.
/// `None` for anything else.
fn file_uri_to_path(uri: &str) -> Option<String> {
    let path = percent_decode(uri.strip_prefix("file://")?)?.replace('/', "\\");
    match path.strip_prefix('\\') {
        Some(local) => {
            let (drive, rest) = local.split_once(':')?;
            let is_drive = drive.len() == 1 && drive.bytes().all(|b| b.is_ascii_alphabetic());
            (is_drive && rest.starts_with('\\'))
                .then(|| format!("{}:{rest}", drive.to_ascii_uppercase()))
        }
        None => path.contains('\\').then(|| format!("\\\\{path}")),
    }
}

/// Replaces every `%XX`; `None` when one is malformed or the result is not
/// UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    let hex = |byte: u8| char::from(byte).to_digit(16);
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let value = hex(bytes.next()?)? * 16 + hex(bytes.next()?)?;
            decoded.push(u8::try_from(value).ok()?);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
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
