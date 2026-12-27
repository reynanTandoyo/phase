<!-- dossier-format: 1 -->
# DIG-033 · M56: Rust tests with the features of the workspace, 2.2.0

- kind: digest
- status: approved
- created: 2026-12-27T16:19:28+01:00
- author: reyna
- via: reyna - claude
- milestone: T-414
- tasks: T-414, T-415, T-416, T-417, T-418, T-419, T-420, T-421, T-422, T-423, T-424
- approved: 2026-12-27T16:19:28+01:00 by reyna
- valid-from: 2026-12-27T16:19:28+01:00
- history: 2026-12-27T16:19:28+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:19:28+01:00 reyna via reyna - claude: approved

## Summary

Released and installed as 2.2.0 on 2026-12-27; GitHub #67, #68 and #69 are closed.
- #67: phase asks cargo tree which features the workspace turns on for each package and passes them with --features to each cargo test call, so it runs the same tests as cargo test --workspace. The report names them. When cargo does not tell them, phase warns.
- A task check for a single package is not counted as covered when phase built that package with features of the workspace.
- #68: opening an existing folder with write rights is no write. Marks carry the version of the clash rules, so old marks for this reason go away by themselves.
- #69: the device path of a volume, opened without access to its data, is no input.
- cargo is asked about one package alone only when it has a local dev-dependency, because each question takes about a second in a large workspace.
- TEST ran 301 of 301 units in 8.2 minutes. The live check compares with a real cargo test --workspace and passed in 2.1 minutes.
- Preview in a large project: 10 packages named, 1 unit marked instead of 853.
- Next: M57 (T-425) for #70 and #71.
