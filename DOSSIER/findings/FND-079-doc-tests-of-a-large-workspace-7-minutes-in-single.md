<!-- dossier-format: 1 -->
# FND-079 · Doc tests of a large workspace: 7 minutes in single calls, 1.6 in one

- kind: finding
- status: approved
- created: 2026-12-29T19:08:42+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-29T19:08:42+01:00 by reyna
- valid-from: 2026-12-29T19:08:42+01:00
- task: T-475
- topic: testing
- history: 2026-12-29T19:08:42+01:00 reyna via reyna - claude: created
- history: 2026-12-29T19:08:42+01:00 reyna via reyna - claude: approved

## Observation

In a workspace of 39 packages the doc units cost far more than expected, because phase starts cargo once per package. After a change in the crate that 27 packages use: 436 s in 37 calls, 95 s in one cargo test --workspace --doc. With only the workspace build warm (first run after an update or a cleaned cache): 1317 s against 80 s. With nothing changed: 99 s. All 37 packages together hold 3 doc tests. Choosing doc units only for packages that use the changed code (T-485) saves about 17 s after that change and at most about 38 s after a change that no other package uses, and nothing more once all run in one call. Starting test programs during the build (first idea of T-474) saves at best 82 s: build 110 s, tests 106 s, 47 programs, 6 at once.

## Evidence

One run on 2026-12-29 in a local clone, alone in the queue, plain cargo without the tracer, same options as phase. One link error (1104) before the one-call step: its 95 s hold work that belongs to the build, so the real time is lower; the case of the unused crate holds leftover builds and is an upper limit.
