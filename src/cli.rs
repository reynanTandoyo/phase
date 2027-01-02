//! The whole `phase` command line, defined with clap derive.
//!
//! This module only describes the surface: names, flags and their types.
//! Behaviour lives in `src/cmd/`. Clap's built-in `help` subcommand is
//! disabled because `phase help [topic]...` prints the orchestrator and worker
//! playbooks or the help of a command; `--help` on any command still works.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use clap_complete::aot::Shell;

/// Enforces the CODE -> TEST -> BUILD -> LIVE_TEST -> DONE delivery cycle.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(
    name = "phase",
    bin_name = "phase",
    version,
    disable_help_subcommand = true,
    propagate_version = true
)]
pub struct Cli {
    /// Print one JSON envelope instead of the human report.
    #[arg(long, global = true)]
    pub json: bool,

    /// Repository directory to operate on.
    #[arg(long, global = true, value_name = "PATH", default_value = ".")]
    pub dir: PathBuf,

    #[command(subcommand)]
    pub command: Command,
}

/// Every `phase` subcommand.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Create a phase.toml for this repository.
    Init(InitArgs),
    /// Show the phase, stamps, gate blockers and in-scope tasks.
    Status(StatusArgs),
    /// Start a delivery cycle and freeze its scope.
    Start(StartArgs),
    /// Run the configured test, build, live-check, probe or clean command.
    Run(RunArgs),
    /// Run only the tests whose inputs changed since they last passed.
    #[command(name = "test-changed")]
    TestChanged(TestChangedArgs),
    /// Record or accept the pre-cycle test failures at the cycle's start commit.
    Baseline(BaselineArgs),
    /// Move to the next phase when its gates pass.
    Advance(AdvanceArgs),
    /// Return to CODE and clear the stamps.
    Back(BackArgs),
    /// After DONE: remove merged worktrees started by phase dispatch, and clean if over max_build_cache_gb.
    ///
    /// Removes merged, clean worktrees started by `phase dispatch`, then measures the build
    /// cache fresh, `target/phase-land-check` included. At or below `max_build_cache_gb` the cache
    /// and the land check cache are kept. Above it, the land check cache is removed first when it
    /// alone is larger than half of the limit; then `clean_cmd` (or the preset default) runs while
    /// the cache is still above the limit; then the land check cache is removed when that was not
    /// enough. When `max_build_cache_gb` is 0 or no preset defines a build-cache folder, the land
    /// check cache is removed and `clean_cmd` runs every time.
    Finish(FinishArgs),
    /// Worker: rebase, check, merge and push the task branch, then finish the task (DEC-037).
    Land(LandArgs),
    /// Worker: remove the task worktree and branch after phase land (DEC-037).
    Leave(LeaveArgs),
    /// Move an in-scope task that is blocked out of the cycle.
    Defer(DeferArgs),
    /// Adopt a hand-closed in-scope task so it passes the dispatch-record gate.
    Adopt(AdoptArgs),
    /// Start the worker for a task with the model and effort its level requires.
    Dispatch(DispatchArgs),
    /// Print the model and effort for a task.
    Model(ModelArgs),
    /// Force the phase (needs --reason or a terminal).
    Set(SetArgs),
    /// Pause enforcement (needs --reason or a terminal).
    Off(OffArgs),
    /// Repair the state and journal (needs --reason or a terminal).
    Repair(RepairArgs),
    /// Accept or compare phase.toml changes.
    Config(ConfigArgs),
    /// Hook entry point: read a tool call on stdin and allow or deny it.
    Guard(GuardArgs),
    /// Install, remove or check the agent hooks.
    Hooks(HooksArgs),
    /// Install or remove the phase skill.
    Skill(SkillArgs),
    /// Install or check the phase block in AGENTS.md.
    Agents(AgentsArgs),
    /// Show the audit journal.
    Log(LogArgs),
    /// Show the record of all cycles: what was done and how long it took.
    History(HistoryArgs),
    /// Show what runs and what waits in the machine-wide queue.
    Queue(QueueArgs),
    /// Print a playbook (`orchestrator` or `worker`), the test rules (`tests`) or the help of a command.
    Help(HelpArgs),
    /// Print a shell completion script.
    Completions(CompletionsArgs),
    /// Print the phase version.
    Version(VersionArgs),
}

impl Command {
    /// The command name used in the JSON envelope, for example `status` or
    /// `hooks install`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Init(_) => "init",
            Self::Status(_) => "status",
            Self::Start(_) => "start",
            Self::Run(args) => match &args.target {
                RunTarget::Test(_) => "run test",
                RunTarget::Build => "run build",
                RunTarget::LiveCheck => "run live-check",
                RunTarget::Probe(_) => "run probe",
                RunTarget::Clean => "run clean",
            },
            Self::TestChanged(_) => "test-changed",
            Self::Baseline(args) => match args.action {
                None => "baseline",
                Some(BaselineAction::Accept(_)) => "baseline accept",
            },
            Self::Advance(_) => "advance",
            Self::Back(_) => "back",
            Self::Finish(_) => "finish",
            Self::Land(_) => "land",
            Self::Leave(_) => "leave",
            Self::Defer(_) => "defer",
            Self::Adopt(_) => "adopt",
            Self::Dispatch(_) => "dispatch",
            Self::Model(_) => "model",
            Self::Set(_) => "set",
            Self::Off(_) => "off",
            Self::Repair(_) => "repair",
            Self::Config(args) => match args.action {
                ConfigAction::Accept(_) => "config accept",
                ConfigAction::Diff(_) => "config diff",
            },
            Self::Guard(_) => "guard",
            Self::Hooks(args) => match args.action {
                HooksAction::Install(_) => "hooks install",
                HooksAction::Uninstall(_) => "hooks uninstall",
                HooksAction::Status(_) => "hooks status",
            },
            Self::Skill(args) => match args.action {
                SkillAction::Install(_) => "skill install",
                SkillAction::Uninstall(_) => "skill uninstall",
            },
            Self::Agents(args) => match args.action {
                AgentsAction::Install(_) => "agents install",
                AgentsAction::Check(_) => "agents check",
            },
            Self::Log(_) => "log",
            Self::History(_) => "history",
            Self::Queue(args) => match args.action {
                None => "queue",
                Some(QueueAction::FreeScreen(_)) => "queue free-screen",
            },
            Self::Help(_) => "help",
            Self::Completions(_) => "completions",
            Self::Version(_) => "version",
        }
    }
}

/// Arguments of `phase init`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct InitArgs {
    /// Overwrite an existing phase.toml.
    #[arg(long)]
    pub force: bool,
}

/// Arguments of `phase status`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Args)]
pub struct StatusArgs {
    /// Measure the build-cache folders again instead of reusing a measurement
    /// younger than 10 minutes.
    #[arg(long)]
    pub refresh_cache: bool,
    /// Also run the custom gate commands (unmerged_cmd, open_tasks_cmd); without
    /// it phase status lists them as not run (DEC-032).
    #[arg(long)]
    pub gates: bool,
    /// List the task IDs of the pending deferred checks, with the commands that
    /// clear the ones from earlier tasks; without it phase status shows counts.
    #[arg(long)]
    pub deferred: bool,
    /// Show the full report in DONE and OFF, and list the files that made
    /// stale stamps stale.
    #[arg(long)]
    pub full: bool,
}

/// Arguments of `phase start`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct StartArgs {
    /// Only these task IDs are in scope for the cycle (repeat or separate with commas).
    #[arg(long, value_name = "ID", value_delimiter = ',')]
    pub only: Vec<String>,

    /// These task IDs are left out of the cycle (repeat or separate with commas).
    #[arg(long, value_name = "ID", value_delimiter = ',')]
    pub exclude: Vec<String>,
}

/// Arguments of `phase run`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct RunArgs {
    /// What to run.
    #[command(subcommand)]
    pub target: RunTarget,

    /// Exit with code 3 at once when another run holds the lane on this PC,
    /// instead of waiting for its turn (`clean` never waits).
    #[arg(long, global = true)]
    pub no_wait: bool,

    /// Place in the line of this PC: 0 goes first, 5 last (default 5); the same
    /// level goes by arrival. Use it only when necessary.
    #[arg(
        long,
        global = true,
        value_name = "0-5",
        value_parser = clap::value_parser!(u8).range(0..=5)
    )]
    pub priority: Option<u8>,
}

/// Arguments of `phase test-changed`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct TestChangedArgs {
    /// Select every test unit, changed or not.
    #[arg(long)]
    pub all: bool,

    /// Print the selection and run nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Print every unit whose inputs contain PATH and why; runs nothing.
    #[arg(long, value_name = "PATH", num_args = 1..)]
    pub explain: Vec<String>,

    /// Run every unit traced and report each failure the selection would
    /// have skipped as MISSED.
    #[arg(long, conflicts_with_all = ["dry_run", "explain", "all"])]
    pub audit: bool,

    /// Exit with code 3 at once when another run holds the lane on this PC,
    /// instead of waiting for its turn.
    #[arg(long)]
    pub no_wait: bool,

    /// Place in the line of this PC: 0 goes first, 5 last (default 5); the same
    /// level goes by arrival. Use it only when necessary.
    #[arg(
        long,
        value_name = "0-5",
        value_parser = clap::value_parser!(u8).range(0..=5)
    )]
    pub priority: Option<u8>,
}

/// Arguments of `phase run test`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct RunTestArgs {
    /// Wait until no other compute run is active and let no other one start
    /// while this test runs.
    #[arg(long)]
    pub alone: bool,

    /// Run every test unit instead of only the changed ones (needs --reason
    /// or a terminal in a cycle; free in DONE or OFF).
    #[arg(long)]
    pub all: bool,

    /// Why this runs without the owner at a terminal; recorded and shown.
    #[arg(long, value_name = "WHY")]
    pub reason: Option<String>,
}

/// Arguments of `phase run probe` (DEC-076).
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct RunProbeArgs {
    /// What this short measurement checks or measures.
    #[arg(long)]
    pub reason: String,

    /// The command to run (passed after `--`).
    #[arg(required = true, last = true, num_args = 1.., value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// The command `phase run` executes.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum RunTarget {
    /// Run test_cmd and stamp HEAD on success.
    Test(RunTestArgs),
    /// Run build_cmd and stamp HEAD on success.
    Build,
    /// Run live_check_cmd and record the outcome.
    LiveCheck,
    /// Run one short measurement in CODE or TEST with a time limit and no stamp (DEC-076).
    Probe(RunProbeArgs),
    /// Run clean_cmd (or preset default) in DONE or OFF, whatever the build-cache size is.
    ///
    /// Always runs `clean_cmd` regardless of `max_build_cache_gb` or current build-cache size,
    /// unlike `phase finish`. When `clean_cmd` is unset, uses the preset default (`rust`:
    /// `cargo clean --profile dev`, keeping the release build; `flutter`: `flutter clean`;
    /// `python` and `node` have no default). Only allowed in DONE or OFF.
    Clean,
}

/// Arguments of `phase baseline`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct BaselineArgs {
    /// What to do with the baseline (omit to record).
    #[command(subcommand)]
    pub action: Option<BaselineAction>,

    /// Exit with code 3 at once when another run holds the lane on this PC,
    /// instead of waiting for its turn.
    #[arg(long)]
    pub no_wait: bool,

    /// Place in the line of this PC: 0 goes first, 5 last (default 5); the same
    /// level goes by arrival. Use it only when necessary.
    #[arg(
        long,
        value_name = "0-5",
        value_parser = clap::value_parser!(u8).range(0..=5)
    )]
    pub priority: Option<u8>,
}

/// The `phase baseline` subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum BaselineAction {
    /// Accept the recorded baseline (needs --reason or a terminal).
    Accept(BaselineAcceptArgs),
}

/// Arguments of `phase baseline accept`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct BaselineAcceptArgs {
    /// Why this runs without the owner at a terminal; recorded and shown.
    #[arg(long, value_name = "WHY")]
    pub reason: Option<String>,
}

/// Arguments of `phase advance`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct AdvanceArgs {
    /// Exit with code 3 at once when another project has the screen on this PC,
    /// instead of waiting for its turn (only BUILD -> LIVE_TEST waits).
    #[arg(long)]
    pub no_wait: bool,

    /// Place in the line of this PC: 0 goes first, 5 last (default 5); the same
    /// level goes by arrival. Use it only when necessary.
    #[arg(
        long,
        value_name = "0-5",
        value_parser = clap::value_parser!(u8).range(0..=5)
    )]
    pub priority: Option<u8>,
}

/// Arguments of `phase back`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct BackArgs {
    /// Why the cycle goes back to CODE.
    #[arg(long)]
    pub reason: Option<String>,
}

/// Arguments of `phase finish` (DEC-077).
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct FinishArgs {
    /// List what would be removed, kept and whether the build cache would be cleaned, and change nothing.
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments of `phase land` (DEC-037).
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct LandArgs {
    /// The task ID whose branch to land.
    #[arg(value_name = "TASK")]
    pub task: String,

    /// The result to record in the task's done note.
    #[arg(long)]
    pub note: Option<String>,

    /// Run only the land check in the task worktree on its current state, without rebasing or landing.
    #[arg(long)]
    pub check: bool,

    /// Finish a landing that the orchestrator took over: COMMIT is already on the target branch.
    ///
    /// Checks that COMMIT holds every change of the task branch, moves the task branch to
    /// COMMIT, records the land and runs todo done when the task is not done yet.
    /// Merges and pushes nothing and runs no land check.
    #[arg(long, value_name = "COMMIT", conflicts_with = "check")]
    pub already_landed: Option<String>,
}

/// Arguments of `phase leave` (DEC-037).
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct LeaveArgs {
    /// The task ID whose worktree and branch to remove.
    #[arg(value_name = "TASK")]
    pub task: String,

    /// Keep retrying until the worktree folder is free (used by a detached leave).
    #[arg(long, hide = true)]
    pub wait: bool,
}

/// Arguments of `phase defer`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct DeferArgs {
    /// The task ID to defer.
    pub id: String,

    /// Why the task is deferred.
    #[arg(long)]
    pub reason: String,
}

/// Arguments of `phase adopt` (DEC-062).
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AdoptArgs {
    /// The task ID to adopt.
    pub id: String,

    /// Why no worker was needed.
    #[arg(long)]
    pub reason: String,
}

/// The worker runners `phase dispatch` can launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Runner {
    /// Claude Code.
    Claude,
    /// Antigravity.
    Antigravity,
}

/// Arguments of `phase dispatch`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct DispatchArgs {
    /// The task ID to start a worker for.
    pub id: String,

    /// Use this runner instead of the least-used one, if the task's level allows it.
    #[arg(long, value_enum)]
    pub runner: Option<Runner>,

    /// Dispatch again although the earlier worker of this task has not landed
    /// it: use only after that worker stopped or gave the task back.
    #[arg(long)]
    pub again: bool,
}

/// Arguments of `phase model`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ModelArgs {
    /// The task ID to look up.
    pub id: String,
}

/// The five delivery phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PhaseName {
    /// Write code and tests.
    Code,
    /// Run the tests.
    Test,
    /// Build the project.
    Build,
    /// Check the running project.
    #[value(name = "live-test", alias = "live_test")]
    LiveTest,
    /// The cycle is finished.
    Done,
}

/// Arguments of `phase set`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SetArgs {
    /// The phase to switch to.
    #[arg(value_enum, ignore_case = true)]
    pub phase: PhaseName,

    /// Override the gates.
    #[arg(long)]
    pub force: bool,

    /// Why the phase is forced.
    #[arg(long)]
    pub reason: Option<String>,
}

/// Arguments of `phase off`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct OffArgs {
    /// Why this runs without the owner at a terminal; recorded and shown.
    #[arg(long, value_name = "WHY")]
    pub reason: Option<String>,
}

/// Arguments of `phase repair`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct RepairArgs {
    /// Why this runs without the owner at a terminal; recorded and shown.
    #[arg(long, value_name = "WHY")]
    pub reason: Option<String>,
}

/// Arguments of `phase config`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ConfigArgs {
    /// What to do with phase.toml.
    #[command(subcommand)]
    pub action: ConfigAction,
}

/// The `phase config` subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ConfigAction {
    /// Accept the working phase.toml (needs --reason or a terminal).
    Accept(ConfigAcceptArgs),
    /// Show how phase.toml differs from the accepted copy.
    Diff(ConfigDiffArgs),
}

/// Arguments of `phase config accept`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ConfigAcceptArgs {
    /// Why this runs without the owner at a terminal; recorded and shown.
    #[arg(long, value_name = "WHY")]
    pub reason: Option<String>,
}

/// Arguments of `phase config diff`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ConfigDiffArgs {}

/// Arguments of `phase guard`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct GuardArgs {
    /// The harness that calls the hook, which decides the shape of a denial.
    #[arg(long, value_enum, default_value = "claude")]
    pub harness: GuardHarness,
}

/// The agent harnesses that call `phase guard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum GuardHarness {
    /// Claude Code.
    Claude,
    /// Antigravity.
    Antigravity,
}

/// The agent harnesses the installers can target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Harness {
    /// Claude Code.
    Claude,
    /// Antigravity.
    Antigravity,
    /// Both harnesses.
    All,
}

/// The `--harness` flag shared by the hooks and skill actions.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct HarnessArgs {
    /// Which harness to act on.
    #[arg(long, value_enum, default_value = "all")]
    pub harness: Harness,
}

/// Arguments of `phase hooks uninstall`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct HooksUninstallArgs {
    /// Which harness to act on.
    #[arg(long, value_enum, default_value = "all")]
    pub harness: Harness,

    /// Why this runs without the owner at a terminal; recorded and shown.
    #[arg(long, value_name = "WHY")]
    pub reason: Option<String>,
}

/// Arguments of `phase hooks`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct HooksArgs {
    /// What to do with the hooks.
    #[command(subcommand)]
    pub action: HooksAction,
}

/// The `phase hooks` subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum HooksAction {
    /// Add the phase hooks to the harness config.
    Install(HarnessArgs),
    /// Remove the phase hooks (needs --reason or a terminal).
    Uninstall(HooksUninstallArgs),
    /// Report whether the phase hooks are installed.
    Status(HarnessArgs),
}

/// Arguments of `phase skill`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SkillArgs {
    /// What to do with the skill.
    #[command(subcommand)]
    pub action: SkillAction,
}

/// The `phase skill` subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum SkillAction {
    /// Write the phase skill into the harness skill directory.
    Install(HarnessArgs),
    /// Remove the phase skill.
    Uninstall(HarnessArgs),
}

/// Arguments of `phase agents`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AgentsArgs {
    /// What to do with AGENTS.md.
    #[command(subcommand)]
    pub action: AgentsAction,
}

/// The `phase agents` subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum AgentsAction {
    /// Write or update the phase block in AGENTS.md.
    Install(AgentsInstallArgs),
    /// Report whether the phase block in AGENTS.md is current.
    Check(AgentsCheckArgs),
}

/// Arguments of `phase agents install`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AgentsInstallArgs {}

/// Arguments of `phase agents check`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AgentsCheckArgs {}

/// Arguments of `phase log`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct LogArgs {
    /// Show at most this many of the newest entries (or cycles with --cycles).
    #[arg(long, value_name = "N", default_value_t = 20)]
    pub limit: usize,

    /// List recent cycles with their time per phase, total and run counts.
    #[arg(long)]
    pub cycles: bool,
}

/// Arguments of `phase history`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct HistoryArgs {
    /// Everything about one cycle: `last`, a cycle ID, or a task or milestone
    /// ID (every cycle that worked on it). Omit to list the cycles.
    #[arg(value_name = "WHICH", conflicts_with_all = ["limit", "all"])]
    pub which: Option<String>,

    /// List at most this many of the newest cycles (default 10).
    #[arg(long, value_name = "N", conflicts_with = "all")]
    pub limit: Option<usize>,

    /// List every cycle.
    #[arg(long)]
    pub all: bool,
}

/// Arguments of `phase queue`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Args)]
pub struct QueueArgs {
    /// What to do with the queue (omit to show it).
    #[command(subcommand)]
    pub action: Option<QueueAction>,
}

/// The `phase queue` subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum QueueAction {
    /// Free the screen, whatever project has it (needs --reason or a terminal).
    FreeScreen(FreeScreenArgs),
}

/// Arguments of `phase queue free-screen`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct FreeScreenArgs {
    /// Why this runs without the owner at a terminal; recorded and shown.
    #[arg(long, value_name = "WHY")]
    pub reason: Option<String>,
}

/// Arguments of `phase help`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct HelpArgs {
    /// The playbook (`orchestrator` or `worker`), `tests` for the test rules,
    /// or the command to explain, such as `status` or `run test`; omit to list
    /// them all.
    #[arg(value_name = "TOPIC")]
    pub topic: Vec<String>,
}

/// Arguments of `phase completions`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct CompletionsArgs {
    /// The shell to generate completions for.
    #[arg(value_enum)]
    pub shell: Shell,
}

/// Arguments of `phase version`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct VersionArgs {}
