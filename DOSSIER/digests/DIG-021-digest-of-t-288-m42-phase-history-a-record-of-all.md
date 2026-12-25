<!-- dossier-format: 1 -->
# DIG-021 · Digest of T-288: [M42] phase history: a record of all cycles that an agent can read

- kind: digest
- status: approved
- created: 2026-12-25T13:07:24+01:00
- author: reyna
- via: reyna - claude
- milestone: T-288
- tasks: T-288, T-289, T-290, T-291, T-292
- approved: 2026-12-25T13:07:24+01:00 by reyna
- valid-from: 2026-12-25T13:07:24+01:00
- history: 2026-12-25T13:07:24+01:00 reyna via reyna - claude: created
- history: 2026-12-25T13:07:24+01:00 reyna via reyna - claude: approved

## Summary

phase 1.4.0 adds phase history (DEC-072): the record of all cycles of one project, made for an LLM to read. It is computed from the journal on every call, so all earlier cycles are included; there is no second record, no file in the repository and no HTML.

phase history lists the totals and the newest cycles in about 7,800 characters at most; --limit N and --all show more; phase history last, a cycle ID, or a task or milestone ID shows everything about the cycles it names; --json gives the same with numbers and null for unknown.

What an older phase did not record is unknown, never 0. For example, waiting time is known since 1.0.0.

A failed test, build or live check now keeps the last 30 lines of its output (at most 3,000 characters) in the journal. Before, a run whose script reports no steps was stored only with its exit code. The output can hold private data; the journal stays in the git common dir and is never pushed.

Checked with the release binary against a separate calculation from the raw journals of phase, Zephium, todo, dossier and MusicDownloader: 60 cycles, 226 runs, 442 tasks, no difference.

Corrected in review: the README example written by the worker was invented; it is now real output.
