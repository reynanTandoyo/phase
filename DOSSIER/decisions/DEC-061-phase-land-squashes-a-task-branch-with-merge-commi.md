<!-- dossier-format: 1 -->
# DEC-061 · phase land squashes a task branch with merge commits onto the merge base before rebasing

- kind: decision
- status: approved
- created: 2026-12-18T21:11:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T21:11:58+01:00 by reyna
- valid-from: 2026-12-18T21:11:58+01:00
- task: T-250
- topic: architecture
- revisit-if: workers need their separate commits kept on the target, or todo checks a commit range instead of one commit
- code: src/cmd/land.rs, src/git.rs
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: approved

## Decision

When the task branch has a merge commit in <target>..HEAD, phase land first replaces the branch with one commit holding HEAD's tree on top of merge-base(HEAD, target), with the task's own commit subjects as its message, then rebases as before. Branches without merge commits land unchanged.

## Reason

GitHub #23: a worker resolved a land conflict by merging the target into its branch; a commit-by-commit rebase drops the merge and the conflict comes back. HEAD's tree already holds the resolution, so one commit with that tree on top of merge-base(HEAD, target) keeps it, and the later rebase replays only the task's own changes. One commit also suits todo done --commit, which checks the commit against its first parent.

## Rejected

git rebase --rebase-merges (replays the merge and can hit the conflict again); fast-forwarding the target to the merge commit (todo's scope check would see every target change since the branch point as the task's files); only a refusal hint (the worker still has to squash by hand).
