<!-- dossier-format: 1 -->
# FND-065 · A changed input of a build script leaves its Rust tests out

- kind: finding
- status: approved
- created: 2026-12-27T07:15:33+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T07:15:33+01:00 by reyna
- valid-from: 2026-12-27T07:15:33+01:00
- task: T-399
- topic: testing
- history: 2026-12-27T07:15:33+01:00 reyna via reyna - claude: created
- history: 2026-12-27T07:15:33+01:00 reyna via reyna - claude: approved

## Observation

A file that only a build script reads (rerun-if-changed) is no input of the Rust tests built with it. After a change of it phase selects nothing although the tests would now fail. Present in every version with tracing up to 1.13.0.

## Evidence

Sample project on 2026-12-27 with phase 1.13.0: gen.txt changed, 'Nothing to run: all 2 test units are unchanged', then --audit: MISSED rust:app:lib, MISSED rust:app:test:pure
