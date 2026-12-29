<!-- dossier-format: 1 -->
# DIG-039 · M61: doc tests of a workspace in one cargo call, 2.4.2

- kind: digest
- status: approved
- created: 2026-12-29T19:48:51+01:00
- author: reyna
- via: reyna - claude
- milestone: T-474
- tasks: T-474, T-475, T-485, T-481, T-486, T-487
- approved: 2026-12-29T19:48:51+01:00 by reyna
- valid-from: 2026-12-29T19:48:51+01:00
- history: 2026-12-29T19:48:51+01:00 reyna via reyna - claude: created
- history: 2026-12-29T19:48:51+01:00 reyna via reyna - claude: approved

## Summary

Released as 2.4.2 on 2026-12-29.
- The milestone began as a measurement (FND-079) in a clone of a workspace with 39 packages. Only one of three ideas was worth it: one call for all doc tests, 95 s instead of 436 s after a change in a shared crate.
- Dropped by the measurement: starting tests during the build (at best 82 s) and choosing doc units by used package (at most 38 s).
- src/select/rust_doc_call.rs gives a result only when the whole output fits together; else the units run one by one (DEC-100).
- The review found one gap: a source file borrowed from another package with #[path] counted for the wrong package. The empty blocks that cargo prints for each library show it (T-487).
- The measurement ran alone in the queue for 47 minutes and kept another project from repeating a test of one second. That became GitHub #87 and M63.
- TEST was green on its first run (332 units, 15.5 min).
