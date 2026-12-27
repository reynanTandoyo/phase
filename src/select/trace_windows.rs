//! Windows Detours-based process tracer (M25, T-202, DEC-045).
//!
//! Embeds `phase_trace_launch.exe`, `phase_trace64.dll` and (when the x86 MSVC
//! toolchain is present at build time) `phase_trace32.dll`, extracts them once
//! to `<phase_dir>/tracer/<sha256-prefix>/` via atomic writes, runs commands
//! through `runner::run_shell` wrapped in the launcher, and parses the `.log`
//! files (one per process ID) into a [`TraceLog`]. A run of several Flutter
//! test files can also be split into one log per file ([`ParsedTrace::split`],
//! DEC-078), and one of several Vitest files into one log per worker process
//! ([`ParsedTrace::split_by_worker`], DEC-084).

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

/// The exit code of the launcher when a line is missing from its own log
/// (`kTraceLostExitCode` in `launch.cpp`).
const TRACE_LOST_EXIT_CODE: i32 = 0x5048_5452;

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

/// Names one process: its ID and its creation time, `<pid>@<time>` in the logs.
/// Windows gives an ID away again soon after its process ended, so the ID alone
/// can mean several processes of one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProcessId {
    /// Windows process ID.
    pub pid: u32,
    /// Creation time (`FILETIME`); `None` when the tracer could not read it.
    pub created: Option<u64>,
}

impl ProcessId {
    fn parse(text: &str) -> Option<Self> {
        let (pid, created) = match text.split_once('@') {
            Some((pid, created)) => (pid, created.parse().ok()),
            None => (text, None),
        };
        Some(Self {
            pid: pid.parse().ok()?,
            created,
        })
    }

    /// True when both can mean the same process.
    fn may_be(self, other: Self) -> bool {
        self.pid == other.pid
            && (self.created == other.created || self.created.is_none() || other.created.is_none())
    }
}

/// One traced process: its header (`P <process> <parent> <exe>`) and the lines
/// behind it. Processes with the same ID write to one log file, one after the
/// other, each behind a header of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracedProcess {
    /// The process.
    pub id: ProcessId,
    /// The process that had the ID of its parent when this one started. When it
    /// was created later than this one, it is not the parent, which had ended.
    pub parent: ProcessId,
    /// Full path to the process executable.
    pub exe: String,
    /// The part of [`ParsedTrace::log`] that this process observed. A child
    /// that was not traced makes the log of the process that started it (`C`)
    /// untraceable.
    pub log: TraceLog,
    /// Percent-encoded `file:` URI of the test file a `flutter_tester.exe`
    /// runs (`T <pid> <uri>`).
    pub test_uris: BTreeSet<String>,
    /// The values it gave its variable `VITEST_WORKER_ID` (`V <pid> <value>`):
    /// the number by which Vitest knows a worker process. A child of the worker
    /// only inherits the variable, so it has none.
    pub worker_numbers: BTreeSet<String>,
    /// Whether it wrote an end marker (`E`) at DLL detach. A process that was
    /// killed, for example by `taskkill /f`, did not. Kept for debugging only:
    /// the hook writes every line before it returns to its caller, so the log
    /// is complete and the trace stays valid.
    pub ended: bool,
    /// Indices in [`ParsedTrace::processes`] of the processes that can be its
    /// parent; `None` stands for a process without a log. There is more than
    /// one only when a missing creation time leaves it open.
    pub parents: BTreeSet<Option<usize>>,
}

/// A line that names a process and its program: `C <process> [ready]
/// [<image path>]` for a child that was started, `J <process> [exit:<code>]
/// [<image path>]` for a process that entered the launcher's Job object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessLine {
    /// The process the line names.
    pub id: ProcessId,
    /// `C` lines: the tracer DLL and its settings were in the child before it
    /// ran.
    pub ready: bool,
    /// `J` lines: the exit code; `None` when the process still ran at the end
    /// or the launcher could not read the code.
    pub exit_code: Option<u32>,
    /// Image path of its program, when it could be read.
    pub image: Option<String>,
    /// Index in [`ParsedTrace::processes`] of the process that wrote the line;
    /// `None` for the launcher.
    pub writer: Option<usize>,
}

/// Parsed contents of a tracer log directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedTrace {
    /// Aggregated file observations and untraceable markers.
    pub log: TraceLog,
    /// The traced processes (`P`) from all log files. Those with the same ID
    /// are in the order they ran.
    pub processes: Vec<TracedProcess>,
    /// Child processes (`C`) launched under the tracer.
    pub children: Vec<ProcessLine>,
    /// Processes (`J`) observed entering the launcher's Job object.
    pub job: Vec<ProcessLine>,
    /// Exit codes of ended children (`X`), from the process that started each.
    pub exits: Vec<(ProcessId, u32)>,
    /// Detours helper processes (`H`).
    pub helpers: Vec<ProcessId>,
    /// The part of `log` that belongs to no traced process, such as the
    /// launcher's own reasons.
    pub unplaced: TraceLog,
    /// Process IDs that several processes had while a missing creation time
    /// leaves open which of them a line means. Only what depends on that line
    /// is given to every test file it can belong to.
    pub reused_pids: BTreeSet<u32>,
}

impl ParsedTrace {
    /// Applies `add` to the merged log and to the log of the process with index
    /// `owner` (`None`: to the unplaced log).
    fn record(&mut self, owner: Option<usize>, add: impl Fn(&mut TraceLog)) {
        add(&mut self.log);
        add(
            match owner.and_then(|index| self.processes.get_mut(index)) {
                Some(process) => &mut process.log,
                None => &mut self.unplaced,
            },
        );
    }

    /// `<pid> (<image path>)` for a reason, or the ID alone when no line names
    /// the program or the lines that can mean this process name several.
    fn name_process(&self, id: ProcessId) -> String {
        let mut images = self
            .children
            .iter()
            .chain(&self.job)
            .filter(|line| line.id.may_be(id))
            .filter_map(|line| line.image.as_deref());
        match images.next() {
            Some(image) if images.all(|other| same_path(other, image)) => {
                format!("{} ({image})", id.pid)
            }
            _ => id.pid.to_string(),
        }
    }

    /// True when `child`, which has no log, was ended before its first own
    /// instruction, for example by a test of a time limit (GitHub #63). The
    /// tracer DLL runs before the program does, and the launcher reports a log
    /// that cannot be written, so a program with the DLL has done nothing yet
    /// when its log is missing.
    ///
    /// The launcher or the process that started it must have seen it end: a
    /// program that still runs can do more. Only the second one sees a child
    /// that is gone before the launcher opens it (T-413). And its exit code must
    /// not be an error of Windows (`0xCxxxxxxx`):
    /// then Windows could not load the program, for example because one of its
    /// own DLLs is missing, and no log names the files that this depends on.
    fn ended_before_it_began(&self, child: &ProcessLine) -> bool {
        let seen = self.job.iter().filter(|line| line.id == child.id);
        let started = self.exits.iter().filter(|(id, _)| *id == child.id);
        let code = seen
            .filter_map(|line| line.exit_code)
            .chain(started.map(|(_, code)| *code))
            .next();
        child.ready && child.id.created.is_some() && code.is_some_and(|code| code >> 28 != 0xC)
    }

    /// Marks the trace incomplete for each process without a log of its own,
    /// in the log of the process that started it. One that was ended before it
    /// began only observed its program file. Returns all processes without a
    /// log.
    fn mark_untraced(&mut self) -> Vec<ProcessId> {
        let mut known: Vec<ProcessId> = self.processes.iter().map(|process| process.id).collect();
        // A helper process has no `C` line.
        let children = without_match(&self.children, &known, &mut self.reused_pids);
        known.extend(&self.helpers);
        let mut in_job = without_match(&self.job, &known, &mut self.reused_pids);

        let mut untraced = self.helpers.clone();
        untraced.extend(children.iter().chain(&in_job).map(|line| line.id));

        let mut lost = Vec::new();
        for child in children {
            match &child.image {
                Some(image) if self.ended_before_it_began(&child) => {
                    // Each process has one line. The launcher knows only the
                    // number of one that it could not open.
                    let of_child = in_job.iter().position(|line| line.id == child.id);
                    let of_child = of_child.or_else(|| {
                        in_job.iter().position(|line| {
                            let is_unknown = line.id.created.is_none() && line.image.is_none();
                            line.id.pid == child.id.pid && is_unknown
                        })
                    });
                    if let Some(index) = of_child {
                        in_job.remove(index);
                    }
                    self.record(child.writer, |log| {
                        log.opened.insert(image.clone());
                    });
                }
                _ => lost.push(child),
            }
        }
        let children = lost;

        let mut reasons: Vec<(Option<usize>, String)> = Vec::new();
        for child in &children {
            let name = self.name_process(child.id);
            reasons.push((child.writer, format!("child {name} was not traced")));
        }

        // The conhost.exe Windows starts for a console child created with
        // CREATE_NO_WINDOW joins the job but never loads the tracer DLL.
        let conhost = system_conhost_path();
        let is_conhost = |line: &ProcessLine| match (line.image.as_deref(), conhost.as_deref()) {
            (Some(image), Some(conhost)) => same_path(image, conhost),
            _ => false,
        };
        let outside: Vec<ProcessLine> = in_job
            .into_iter()
            .filter(|line| !is_conhost(line))
            .collect();
        let child_ids: Vec<ProcessId> = children.iter().map(|child| child.id).collect();
        let without_starter = without_match(&outside, &child_ids, &mut self.reused_pids);
        for process in &outside {
            let name = self.name_process(process.id);
            let reason = format!("process {name} was started outside the traced path");
            for child in children.iter().filter(|child| child.id.may_be(process.id)) {
                reasons.push((child.writer, reason.clone()));
            }
            if without_starter.contains(process) {
                reasons.push((None, reason));
            }
        }

        for (starter, reason) in reasons {
            self.record(starter, |log| log.mark_untraceable(reason.as_str()));
        }
        untraced
    }

    /// Finds the parent of each traced process; `untraced` are the processes
    /// without a log.
    fn find_parents(&mut self, untraced: &[ProcessId]) {
        let mut by_pid: BTreeMap<u32, Vec<(ProcessId, Option<usize>)>> = BTreeMap::new();
        let traced = self.processes.iter().enumerate();
        for (id, index) in traced
            .map(|(index, process)| (process.id, Some(index)))
            .chain(untraced.iter().map(|id| (*id, None)))
        {
            by_pid.entry(id.pid).or_default().push((id, index));
        }
        for process in &mut self.processes {
            let known = by_pid
                .get(&process.parent.pid)
                .map_or(&[][..], Vec::as_slice);
            process.parents = possible_parents(process.id, process.parent, known);
            if process.parents.len() > 1 {
                self.reused_pids.insert(process.parent.pid);
            }
        }
    }

    /// Splits the run by Flutter test file (DEC-078): a file gets the logs of
    /// its tester process and of all processes below it. Everything else is
    /// shared. A process whose parent is not clear counts for each test file it
    /// can belong to, and is shared when it can also belong to none.
    ///
    /// The run is not split when a tester does not name its file or two testers
    /// ran the same file, because a log could then go to the wrong file.
    pub fn split(&self) -> SplitTrace {
        match self.testers() {
            Ok(testers) => self.split_by(&testers),
            Err(reason) => {
                SplitTrace::not_split(self.log.clone(), Some(self.testers_log()), reason)
            }
        }
    }

    /// Splits the run by Vitest worker (DEC-084), like [`ParsedTrace::split`]
    /// but with the worker number in the place of the test file: a number gets
    /// the logs of its worker process and of all processes below it. What the
    /// vitest process and its other children observed is shared.
    ///
    /// The run is not split when a worker has several numbers, because it then
    /// ran several test files, or when two workers have the same one. A test
    /// file can also run without a process of its own, so nothing tells here
    /// which processes ran tests ([`NotSplit::testers`] is `None`).
    ///
    /// [`NotSplit::testers`]: crate::select::trace::NotSplit::testers
    pub fn split_by_worker(&self) -> SplitTrace {
        match self.workers() {
            Ok(workers) => self.split_by(&workers),
            Err(reason) => SplitTrace::not_split(self.log.clone(), None, reason),
        }
    }

    /// Splits the run by `testers`: the index of each process that ran tests,
    /// with its test file or worker number.
    fn split_by(&self, testers: &BTreeMap<usize, String>) -> SplitTrace {
        let mut split = SplitTrace {
            shared: self.unplaced.clone(),
            ..SplitTrace::default()
        };
        for (index, process) in self.processes.iter().enumerate() {
            let (files, shared) = self.files_of(index, testers);
            for file in files {
                let log = split.files.entry(file.to_string()).or_default();
                log.add(&process.log);
            }
            if shared {
                split.shared.add(&process.log);
            }
        }
        split
    }

    /// What all testers and the processes below them observed, for a run that is
    /// not split. Whatever may belong to a tester counts: a process with several
    /// possible parents when one of them does, a process whose parent is not
    /// known, and what belongs to no process.
    fn testers_log(&self) -> TraceLog {
        let mut log = self.unplaced.clone();
        for (index, process) in self.processes.iter().enumerate() {
            if self.may_be_below_a_tester(index) {
                log.add(&process.log);
            }
        }
        log
    }

    /// True unless every way up from the process with this index leads to the
    /// command of the launcher without passing a tester.
    fn may_be_below_a_tester(&self, index: usize) -> bool {
        let mut open = vec![index];
        let mut seen: BTreeSet<usize> = BTreeSet::new();
        while let Some(index) = open.pop() {
            let Some(process) = self.processes.get(index) else {
                continue;
            };
            if !seen.insert(index) {
                continue;
            }
            if is_flutter_tester(&process.exe) || !process.test_uris.is_empty() {
                return true;
            }
            if process.parents.contains(&None) && !self.is_command(process.id) {
                return true;
            }
            open.extend(process.parents.iter().flatten());
        }
        false
    }

    /// True when `id` is surely the process the launcher started: the only one
    /// that its `C` line can mean.
    fn is_command(&self, id: ProcessId) -> bool {
        let mut started = self.children.iter().filter(|line| line.writer.is_none());
        started.any(|line| {
            line.id.may_be(id)
                && self
                    .processes
                    .iter()
                    .filter(|process| process.id.may_be(line.id))
                    .count()
                    == 1
        })
    }

    /// The test files (or worker numbers) of `testers` the process with this
    /// index can belong to, and whether it can also belong to none. A tester
    /// below another tester (a test that runs `flutter test`) belongs to both
    /// files.
    fn files_of<'a>(
        &self,
        index: usize,
        testers: &'a BTreeMap<usize, String>,
    ) -> (BTreeSet<&'a str>, bool) {
        let mut files: BTreeSet<&str> = BTreeSet::new();
        let mut shared = false;
        // The processes on the way up, each with whether a tester was found
        // below it.
        let mut open: Vec<(Option<usize>, bool)> = vec![(Some(index), false)];
        let mut seen: BTreeSet<(Option<usize>, bool)> = BTreeSet::new();
        while let Some((index, placed)) = open.pop() {
            let Some(process) = index.and_then(|index| self.processes.get(index)) else {
                shared |= !placed;
                continue;
            };
            if seen.insert((index, placed)) {
                let file = index.and_then(|index| testers.get(&index));
                files.extend(file.map(String::as_str));
                let placed = placed || file.is_some();
                open.extend(process.parents.iter().map(|parent| (*parent, placed)));
            }
        }
        let shared = shared || files.is_empty();
        (files, shared)
    }

    /// The test file of each tester process, by its index, or why the run
    /// cannot be split.
    fn testers(&self) -> Result<BTreeMap<usize, String>, String> {
        let mut testers: BTreeMap<usize, String> = BTreeMap::new();
        for (index, process) in self.processes.iter().enumerate() {
            let pid = process.id.pid;
            let Some(uri) = process.test_uris.first() else {
                if is_flutter_tester(&process.exe) {
                    return Err(format!("tester process {pid} does not name its test file"));
                }
                continue;
            };
            if process.test_uris.len() > 1 {
                return Err(format!(
                    "tester process {pid} names more than one test file"
                ));
            }
            let path = file_uri_to_path(uri).ok_or_else(|| {
                format!("tester process {pid} names a test file that is not a file URI: {uri}")
            })?;
            if let Some((other, _)) = testers.iter().find(|(_, known)| same_path(known, &path)) {
                let other = self.processes.get(*other).map_or(pid, |other| other.id.pid);
                return Err(format!(
                    "tester processes {other} and {pid} ran the same test file {path}"
                ));
            }
            testers.insert(index, path);
        }
        Ok(testers)
    }

    /// The number of each worker process of the Vitest call, by its index, or
    /// why the run cannot be split.
    ///
    /// Each Vitest call counts its workers from 1. A worker that is surely below
    /// another one is from a call that a test made, so it is left out and counts
    /// as any other process below the outer worker.
    fn workers(&self) -> Result<BTreeMap<usize, String>, String> {
        let mut workers: BTreeMap<usize, String> = BTreeMap::new();
        for (index, process) in self.processes.iter().enumerate() {
            let mut numbers = process.worker_numbers.iter();
            let Some(number) = numbers.next() else {
                continue;
            };
            if self.is_below_a_worker(index) {
                continue;
            }
            let pid = process.id.pid;
            if let Some(second) = numbers.next() {
                return Err(format!(
                    "worker process {pid} has more than one number: {number} and {second}"
                ));
            }
            // Whether the first one had ended is not known: Vitest kills its
            // workers, and a killed process leaves no end marker. In one call no
            // number is given twice, so this is not expected at all.
            if let Some((other, _)) = workers.iter().find(|(_, known)| *known == number) {
                let other = self.processes.get(*other).map_or(pid, |other| other.id.pid);
                return Err(format!(
                    "worker processes {other} and {pid} have the same number {number}"
                ));
            }
            workers.insert(index, number.clone());
        }
        Ok(workers)
    }

    /// True when every way up from the process with this index comes to another
    /// process with a worker number.
    fn is_below_a_worker(&self, index: usize) -> bool {
        let parents_of = |index: usize| {
            let process = self.processes.get(index);
            process.into_iter().flat_map(|process| &process.parents)
        };
        let mut open: Vec<Option<usize>> = parents_of(index).copied().collect();
        let mut seen: BTreeSet<usize> = BTreeSet::from([index]);
        let mut found = false;
        while let Some(parent) = open.pop() {
            let Some(parent) = parent else {
                return false;
            };
            if !seen.insert(parent) {
                continue;
            }
            let is_worker = self
                .processes
                .get(parent)
                .is_some_and(|process| !process.worker_numbers.is_empty());
            if is_worker {
                found = true;
            } else {
                open.extend(parents_of(parent));
            }
        }
        found
    }
}

/// The lines of `lines` that can mean a process that is none of `known`.
///
/// A line with the creation time of a known process means that one. The others
/// with the same ID are compared by number, because each process has one line:
/// when more of them can mean a known process than there are such processes, one
/// of them means another process, and nothing tells which one. All of them are
/// returned then, and their ID goes to `unclear`.
fn without_match(
    lines: &[ProcessLine],
    known: &[ProcessId],
    unclear: &mut BTreeSet<u32>,
) -> Vec<ProcessLine> {
    let has_time = |id: &ProcessId| id.created.is_some();
    let timed_lines: BTreeSet<ProcessId> =
        lines.iter().map(|line| line.id).filter(has_time).collect();
    let timed_known: BTreeSet<ProcessId> = known.iter().copied().filter(has_time).collect();

    let mut open_known: BTreeMap<u32, Vec<ProcessId>> = BTreeMap::new();
    for id in known.iter().filter(|id| !timed_lines.contains(id)) {
        open_known.entry(id.pid).or_default().push(*id);
    }
    let mut open_lines: BTreeMap<u32, Vec<&ProcessLine>> = BTreeMap::new();
    for line in lines.iter().filter(|line| !timed_known.contains(&line.id)) {
        open_lines.entry(line.id.pid).or_default().push(line);
    }

    let mut found = Vec::new();
    for (pid, group) in &open_lines {
        let open_known = open_known.get(pid).map_or(&[][..], Vec::as_slice);
        for line in group {
            let fits: Vec<&ProcessId> = open_known.iter().filter(|id| id.may_be(line.id)).collect();
            let rivals = group
                .iter()
                .filter(|other| fits.iter().any(|id| id.may_be(other.id)))
                .count();
            if fits.is_empty() || rivals > fits.len() {
                found.push((*line).clone());
                if !fits.is_empty() {
                    unclear.insert(*pid);
                }
            }
        }
    }
    found
}

/// Which of `known`, all processes with the ID of `parent`, can be the parent
/// of `child`: the one with the creation time of `parent`, or without that time
/// the one that was created last before `child`. One whose own creation time is
/// missing always can. `None` stands for a process without a log.
fn possible_parents(
    child: ProcessId,
    parent: ProcessId,
    known: &[(ProcessId, Option<usize>)],
) -> BTreeSet<Option<usize>> {
    let before_child = |time: u64| child.created.is_none_or(|child| time <= child);
    let created_at = |time: u64| {
        known
            .iter()
            .filter(move |(id, _)| id.created == Some(time))
            .map(|(_, index)| *index)
    };
    // A later time is that of a process that got the ID when the parent had
    // ended, before the child looked.
    let told = parent.created.filter(|time| before_child(*time));

    let mut parents: BTreeSet<Option<usize>> = told.into_iter().flat_map(created_at).collect();
    if parents.is_empty() {
        parents.extend(
            known
                .iter()
                .filter(|(id, _)| id.created.is_none())
                .map(|(_, index)| *index),
        );
        if told.is_none() {
            let earlier = known
                .iter()
                .filter_map(|(id, _)| id.created)
                .filter(|time| before_child(*time));
            if child.created.is_some() {
                parents.extend(earlier.max().into_iter().flat_map(created_at));
            } else {
                parents.extend(earlier.flat_map(created_at));
            }
        }
    }
    if parents.is_empty() {
        parents.insert(None);
    }
    parents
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
        let mut parsed = parse_log_dir(log_dir)?;
        if outcome.exit_code == TRACE_LOST_EXIT_CODE {
            parsed.record(None, |log| {
                log.mark_untraceable("the launcher of the tracer could not write its log");
            });
        }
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

    fn run_split_by_worker(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let (outcome, parsed) = self.run_parsed(command, options, log_dir)?;
        Ok((outcome, parsed.split_by_worker()))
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
    for file in files {
        let bytes = fs::read(&file)?;
        let content = String::from_utf8_lossy(&bytes);
        // Index of the process whose lines follow; none in the launcher's log.
        let mut owner: Option<usize> = None;
        for raw_line in content.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("P ") {
                if let Some(process) = parse_process_line(rest) {
                    // Two tracer DLLs in one process (a traced test that uses
                    // the tracer itself) write a header each.
                    let again = owner
                        .and_then(|index| parsed.processes.get(index))
                        .is_some_and(|last| last.id == process.id && last.id.created.is_some());
                    if !again {
                        owner = Some(parsed.processes.len());
                        let exe = process.exe.clone();
                        parsed.processes.push(process);
                        parsed.record(owner, |log| {
                            if !exe.is_empty() {
                                log.opened.insert(exe.clone());
                            }
                        });
                    }
                }
            } else if let Some(rest) = line.strip_prefix("T ") {
                if let Some((_, uri)) = rest.split_once(' ')
                    && let Some(process) = owner.and_then(|index| parsed.processes.get_mut(index))
                {
                    process.test_uris.insert(uri.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("V ") {
                if let Some((_, number)) = rest.split_once(' ')
                    && let Some(process) = owner.and_then(|index| parsed.processes.get_mut(index))
                {
                    process.worker_numbers.insert(number.to_string());
                }
            } else if line.starts_with("E ") {
                if let Some(process) = owner.and_then(|index| parsed.processes.get_mut(index)) {
                    process.ended = true;
                }
            } else if let Some(rest) = line.strip_prefix("J ") {
                parsed.job.extend(parse_process_and_image(rest, owner));
            } else if let Some(rest) = line.strip_prefix("X ") {
                if let Some((id, code)) = rest.split_once(' ')
                    && let (Some(id), Ok(code)) = (ProcessId::parse(id), code.parse())
                {
                    parsed.exits.push((id, code));
                }
            } else if let Some(rest) = line.strip_prefix("H ") {
                // What follows is not from the process above it any more.
                owner = None;
                parsed.helpers.extend(ProcessId::parse(rest.trim()));
            } else if let Some(rest) = line.strip_prefix("C ") {
                parsed.children.extend(parse_process_and_image(rest, owner));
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
            } else if let Some(rest) = line.strip_prefix("S ") {
                // `S <folder>|<pattern>`: only the entries that match were
                // asked for (T-394). Without a pattern it was the whole folder.
                parsed.record(owner, |log| {
                    match rest.split_once('|') {
                        Some((folder, pattern)) => log
                            .searched
                            .insert((folder.to_string(), pattern.to_string())),
                        None => log.listed.insert(rest.to_string()),
                    };
                });
            } else if let Some(rest) = line.strip_prefix("U ")
                && !rest.is_empty()
            {
                // The text after `U ` is the reason --explain and --dry-run print,
                // so the hook puts the API and the raw name in it (T-230).
                parsed.record(owner, |log| log.mark_untraceable(rest));
            }
        }
    }

    let untraced = parsed.mark_untraced();
    parsed.find_parents(&untraced);

    if parsed.processes.is_empty() && parsed.log.untraceable.is_none() {
        parsed.record(None, |log| {
            log.mark_untraceable("no traced process wrote a log");
        });
    }

    Ok(parsed)
}

/// Parses the rest of a `C` or `J` line (see [`ProcessLine`]), written by the
/// process `writer`.
fn parse_process_and_image(rest: &str, writer: Option<usize>) -> Option<ProcessLine> {
    let (id, mut image) = split_word(rest.trim());
    let (word, after) = split_word(image);
    let ready = word == "ready";
    let exit_code = word
        .strip_prefix("exit:")
        .and_then(|code| code.parse().ok());
    if ready || exit_code.is_some() {
        image = after;
    }
    Some(ProcessLine {
        id: ProcessId::parse(id)?,
        ready,
        exit_code,
        image: (!image.is_empty()).then(|| image.to_string()),
        writer,
    })
}

/// The first word of `text` and what follows it.
fn split_word(text: &str) -> (&str, &str) {
    text.split_once(char::is_whitespace)
        .map_or((text, ""), |(word, rest)| (word, rest.trim_start()))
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
    let id = ProcessId::parse(parts.next()?)?;
    let parent = ProcessId::parse(parts.next()?)?;
    let exe = parts.next()?.to_string();
    Some(TracedProcess {
        id,
        parent,
        exe,
        log: TraceLog::default(),
        test_uris: BTreeSet::new(),
        worker_numbers: BTreeSet::new(),
        ended: false,
        parents: BTreeSet::new(),
    })
}
