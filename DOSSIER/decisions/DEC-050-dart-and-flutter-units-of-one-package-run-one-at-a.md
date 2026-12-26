<!-- dossier-format: 1 -->
# DEC-050 · Dart and Flutter units of one package run one at a time

- kind: decision
- status: superseded
- created: 2026-12-17T07:55:00+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T07:55:00+01:00 by reyna
- valid-from: 2026-12-17T07:55:00+01:00
- tags: test-select,dart,flutter
- topic: testing,concurrency
- valid-until: 2026-12-26T21:12:01+01:00
- superseded-by: DEC-078
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: approved
- history: 2026-12-26T21:12:01+01:00 reyna via reyna - claude: superseded — by DEC-078

## Decision

Dart and Flutter test units of one package keep running one at a time; units of different packages and other stacks still run in parallel.

## Reason

Parallel flutter test runs in one package share its build folder and broke 55 tests in the MusicDownloader live check; only the first full traced run is slow (about 32 minutes), later runs rerun only what changed. The owner asked Claude to decide the open questions and approved the choices in advance (2026-12-17).

## Rejected

One flutter test run per package: faster first run, but any change reruns all of the package's tests and the trace cannot tell the test files apart.
