<!-- dossier-format: 1 -->
# DEC-097 · phase run test starts no task checks while test_cmd is red

- kind: decision
- status: approved
- created: 2026-12-29T10:50:57+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-29T10:50:57+01:00 by reyna
- valid-from: 2026-12-29T10:50:57+01:00
- task: T-462
- topic: concurrency
- history: 2026-12-29T10:50:57+01:00 reyna via reyna - claude: created
- history: 2026-12-29T10:50:57+01:00 reyna via reyna - claude: approved

## Decision

phase run test starts no task checks while test_cmd is red

## Reason

After failed tests 27 task checks ran for 11 of 58 minutes, built the same crate again and could only fail; the next run repeats them anyway (GitHub #75). The owner agreed on 2026-12-29. This refines DEC-071 and DEC-056: all pending checks stay pending, no task is given back, and one report no longer lists failing tests and failing checks together. Checks count as covered also when a step passed only alone.

## Rejected

Running the checks that the tests did not cover anyway: they could show one more error in the same run, but cost minutes in every red run.
