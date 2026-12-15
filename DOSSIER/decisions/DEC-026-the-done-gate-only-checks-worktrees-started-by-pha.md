<!-- dossier-format: 1 -->
# DEC-026 · The DONE gate only checks worktrees started by phase dispatch

- kind: decision
- status: approved
- created: 2026-12-15T09:19:32+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T09:19:32+01:00 by reyna
- valid-from: 2026-12-15T09:19:32+01:00
- topic: state-machine
- history: 2026-12-15T09:19:32+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T09:19:32+01:00 reyna via reyna - claude opus 5.5: approved

## Decision

The built-in unmerged-worktree gate refuses DONE only for linked worktrees recorded in a dispatch record whose branch is not merged into target_branch. Other linked worktrees (made by hand or by unrelated tools) are listed as a note and never block. unmerged_cmd still replaces the built-in check.

## Reason

An owner's unrelated worktree should not stop a cycle from finishing; phase only answers for the worktrees it started.

## Rejected

Checking every linked worktree (today): unrelated work blocks DONE.
