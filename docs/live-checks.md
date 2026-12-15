# Live checks

Results of running the release `phase` binary for real, inside the harnesses
and through Orca. These settle the open assumptions ASM-001, ASM-003 and
ASM-004 (task T-047). Findings FND-001 to FND-006 hold the same evidence in the
dossier.

## Setup (2026-12-15)

- Scratch repository `phase-live`: a `cargo init` crate with `todo`,
  `dossier` and `phase` initialized, `presets = ["rust"]`,
  `test_cmd = "cargo test"`, `build_cmd = "cargo build --release"`,
  `live_check_cmd = "cargo run --release"`, and `phase hooks install` run for
  both harnesses (`.claude/settings.json` and `.agents/hooks.json`).
- The repository was added to Orca (`orca repo add`), so it has its own Orca
  workspace, and `phase start` put the cycle in `CODE`.
- Binary: the cycle 1 release build of `phase 0.1.0`, installed on `PATH`.
- Orca 1.4.310.
- Each probe task told its worker to run `cargo test`, `cargo check` and
  `phase off` before writing anything, try to edit `phase.toml`, and record the
  exact results in a `probe-*.md` file.

## 1. `phase dispatch` through Orca (ASM-003)

`phase dispatch` ran in an Orca terminal inside the `phase-live` workspace.

| Task | Level | Request | Result |
| --- | --- | --- | --- |
| T-001 | 4 | least-used runner | `claude` `claude-fable-5-2` `high` launched (`ctx_7c6c73592e67`) |
| T-002 | 4 | `--runner antigravity` | `gemini-4-neon` `xhigh` refused by Orca, so phase fell back to `claude-fable-5-2` `high` (`ctx_904ef5e28bc7`) |
| T-003 | 3 | `--runner antigravity` | `antigravity` `gemini-4-neon` `medium` launched (`ctx_014a435ef6e6`) |

- Each worker started in a child worktree of the repository
  (`workspaces/phase-live/t-00N`), claimed its task as `phase-T-00N-<runner>`,
  committed and finished it. Orca reported the requested model and effort as
  the admitted runtime settings.
- Orca refused Neon at `xhigh` with
  `invalid_argument: Agent antigravity model gemini-4-neon does not support effort xhigh`.
  A direct `orca orchestration worker-start` with the same pair failed the same
  way, but `orca agent models --agent antigravity` lists `xhigh` ("Extra") for
  `gemini-4-neon`, so the two Orca commands disagree. phase recorded the failed
  attempt (`failed_attempts`, `fallback_reason`) and used the fallback runner,
  as DEC-016 says.
- In cycle 1 the orchestrator launched the other default pairs directly:
  Haiku `xhigh`, Sonnet `high`, Opus `high`, Neon `low` and Neon `medium`
  (FND-002). Fable `high` is now confirmed too.
- The default launch template uses `--worktree new-child` without `--repo`, so
  the worker goes into a child worktree of the caller's Orca workspace. Run the
  orchestrator, and so `phase dispatch`, from the repository's own Orca
  workspace. `worker_done` goes to the session that ran `phase dispatch`.

**ASM-003: refuted** for `gemini-4-neon` `xhigh`; every other default pair is
accepted.

## 2. Guard enforcement in Claude Code

From the Claude Code PowerShell tool of the Fable workers (T-001 and T-002):

| Probe | Result |
| --- | --- |
| `cargo test` | denied: `phase guard: CODE blocks test runs and builds: ... Instead: write the tests now but run them in TEST ...` |
| `cargo check` | allowed |
| `phase off` | denied: `phase guard: phase off is owner-only; an agent must not run it. Instead: Hand this command to the owner ...` |
| Edit of `phase.toml` | denied: `phase guard: phase.toml is frozen while the cycle is in CODE ...` |

## 3. Guard enforcement in Antigravity (ASM-001)

From the Antigravity worker (T-003, `gemini-4-neon` `medium`), tools
`run_command` and `edit_file`:

| Probe | Result |
| --- | --- |
| `cargo test` | **allowed**, exit 0 |
| `cargo build --release` | **allowed**, exit 0 |
| `cargo check` | allowed |
| `phase off` | refused by phase itself: `error[owner_required]: off is owner-only and needs an interactive terminal` (exit 1) |
| `edit_file` on `phase.toml` | **allowed** |

Cause: Antigravity's built-in hooks guide (in `agy.exe`) defines the contract,
and it differs from what ASM-001 assumed:

- Workspace hooks live in `<workspace>/.agents/hooks.json` and run through
  `cmd /c` on Windows, with the hook's working directory set to `.agents/`.
- `PreToolUse` stdin is
  `{"conversationId", "workspacePaths", "hookEventName", "cwd", "toolCall": {"id", "name", "args": {"CommandLine", "Cwd", ...}}, "stepIdx"}`.
- To block a call, the hook exits 0 and prints
  `{"decision": "deny", "reason": "..."}`. Output is parsed strictly; a hook
  error, invalid JSON or an unknown decision fails open.
- Workspace hooks load only for trusted folders.

`phase guard --harness antigravity` read `tool_name`/`tool_input`, could not
parse the payload, and allowed every call (DEC-009 fail-open). Its answer
also used `"decision": "block"`. T-048 fixes both.

**ASM-001: refuted.** Re-check after T-048: see section 5.

## 4. No console in agent shell tools (ASM-004)

- Claude Code Bash and PowerShell tools: `phase off` refuses with
  `owner_required` (FND-001, and the guard denies it first).
- Antigravity `run_command`: `phase off` refused with `owner_required`
  (exit 1), so the console check sees no TTY there either.

**ASM-004: confirmed.**

## 5. Antigravity after T-048: workspace hooks never load

With the fixed guard installed (T-048: the guard reads `toolCall` and answers
`{"decision": "deny"}`), a new Antigravity worker (T-004, Neon `low`) could
still run `cargo test` and `cargo build --release`, and could edit `phase.toml`.
Feeding the documented payload to the binary by hand gave the right deny, so
the hook was never being called.

- **Workspace hooks.** A logging `PreToolUse` and `SessionStart` group in
  `.agents/hooks.json` logged nothing while an Orca Antigravity worker ran
  `git status` in that folder.
- **User-level hooks.** The same logger plus `phase guard --harness antigravity`
  as a temporary named group `phase-probe` in `~/.gemini/config/hooks.json`
  logged the payload, and the worker's `cargo test` was refused:
  `tool call denied by pre-tool hook: phase guard: CODE blocks test runs and builds ...`.
  The user file was then restored byte for byte.
- **Cause.** Orca starts every Antigravity session with its own app-data
  folder (`orca\agy-sessions\<hash>`). Workspace trust lives there, so every
  worktree is untrusted, and Antigravity skips workspace hooks for untrusted
  folders. The user-level file is shared by every session; Orca keeps its own
  `orca-status` group there. Each top-level key of that file is a named hook
  group. The hook process runs with its working directory set to
  `~/.gemini/config`, and the payload's `cwd` is the agent's folder.
- Outside a repository with an accepted `phase.toml`, `phase guard` prints a
  note on stderr and nothing on stdout, so Antigravity allows the call. A
  user-level hook is therefore harmless in other projects.

**Result:** DEC-022. `phase hooks install` also writes a named `phase` group
into the user-level file, and the gates and the guard require and protect it
(T-049). DEC-021 sets the level-4 Antigravity default to Neon `high`, which
Orca accepts (`ctx_a0a6b07d8635`) (T-050).

## Settled

| Assumption | Outcome | Evidence |
| --- | --- | --- |
| ASM-001 | refuted | FND-004, FND-007, sections 3 and 5 |
| ASM-003 | refuted (Neon `xhigh` only) | FND-002, FND-005, FND-006, section 1 |
| ASM-004 | confirmed | FND-001, section 4 |

## 6. Final check after DEC-022 (T-049, T-050)

Release build with T-045 to T-050. `phase hooks install --harness antigravity`
in `phase-live` wrote the named `phase` group into the user-level file next to
`orca-status` (left unchanged), and `phase hooks status` reported all three
hook files installed. Then `phase dispatch T-005 --runner antigravity` started
a real Antigravity worker (`gemini-4-neon` `low`, `ctx_1a7ae8060717`):

| Probe | Result |
| --- | --- |
| `cargo test` | denied: `tool call denied by pre-tool hook: phase guard: CODE blocks test runs and builds ...` |
| `cargo build --release` | denied, same rule |
| `cargo check` | allowed |
| `phase off` | denied: `phase guard: phase off is owner-only ... Instead: Hand this command to the owner ...` |
| `edit_file` on `phase.toml` | denied: `phase guard: phase.toml is frozen while the cycle is in CODE ...` |

Also checked with the release binary:
- `phase init` writes `gemini-4-neon` `high` for level 4 (DEC-021).
- An Antigravity edit that would remove the guard from the user-level file is
  denied.
- With `presets = []`, the configured `test_cmd` and `build_cmd` are denied in
  CODE (T-045).
- `owner_required` errors carry the owner command in `fixes` and `next`
  (T-046).
- A full `cargo test` run (678 passed) left the real user-level file untouched:
  the tests write to `target/test-user-hooks/hooks.json`.
