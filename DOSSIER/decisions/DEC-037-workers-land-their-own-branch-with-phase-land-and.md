<!-- dossier-format: 1 -->
# DEC-037 · Workers land their own branch with phase land and remove their own worktree with phase leave

- kind: decision
- status: approved
- created: 2026-12-16T12:30:47+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T12:30:47+01:00 by reyna
- valid-from: 2026-12-16T12:30:47+01:00
- standing: yes
- tags: land,worktrees,merge,orca,dispatch
- topic: state-machine,hooks
- code: src/cmd/land.rs, src/cmd/dispatch.rs, src/cmd/finish.rs, src/git.rs, src/config.rs
- history: 2026-12-16T12:30:47+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T12:30:47+01:00 reyna via reyna - claude opus 5.5 high: approved

## Decision

A dispatched worker ends its task with two phase commands. phase land <id> --note <result> runs in CODE only. It takes a land lock so lands never overlap, rebases the worker branch onto the target branch, and runs land_check_cmd in the worktree (preset default: cargo check --all-targets for Rust, flutter analyze for Flutter; none for others). It then fast-forwards the target branch in the main checkout, retrying the rebase when the target moved, and pushes the target branch when it has an upstream (a failed push is a warning). It records the landed commit in the dispatch record and the journal, and runs todo done with that commit under the worker's agent name with the deferred check. On a rebase conflict it aborts the rebase, changes nothing, and tells the worker to report it with todo stuck; the orchestrator resolves conflicts, then runs phase land and phase leave itself. After reporting to the orchestrator, the worker runs phase leave <id> as its last command. It removes the worktree and branch through orca worktree rm --delete-branch when Orca manages the worktree (Orca stops the caller), and otherwise with git worktree remove and git branch -d. When the folder is still in use, a detached phase leave --wait retries, phase dispatch removes it later, and phase finish remains the final sweep. The orchestrator no longer merges per task: it handles land conflicts and dispatches tasks as soon as their dependencies have landed.

## Reason

With 20 to 30 workers, the orchestrator merging, pushing and removing every worktree itself costs many tokens and makes it wait for whole waves. One phase command that rebases, checks, fast-forwards and pushes is safer than workers improvising git, and lets dependent tasks be dispatched as soon as their dependency lands. Orca can remove a worktree from a session inside it (it stops the caller after its checks); without Orca, phase's own git code does the work, as for dispatch (DEC-025) and finish (DEC-024).

## Rejected

The orchestrator merging every branch (before): token cost and waiting on whole waves. Workers running git rebase/merge/push themselves: error-prone for level-1 workers. Workers resolving land conflicts: a conflict usually involves another task's code, so the orchestrator resolves it. Updating the target branch ref without the main checkout: leaves the main checkout's files behind its branch.
