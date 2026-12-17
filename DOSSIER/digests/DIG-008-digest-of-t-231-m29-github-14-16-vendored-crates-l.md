<!-- dossier-format: 1 -->
# DIG-008 · Digest of T-231: [M29] GitHub #14-#16: vendored crates, land lock holder, generators in CODE

- kind: digest
- status: approved
- created: 2026-12-17T07:45:50+01:00
- author: reyna
- via: reyna - claude
- milestone: T-231
- tasks: T-231, T-232, T-233, T-234
- approved: 2026-12-17T07:56:29+01:00 by reyna
- valid-from: 2026-12-17T07:56:29+01:00
- history: 2026-12-17T07:45:50+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:56:29+01:00 reyna via reyna - claude: approved

## Summary

Decided: DEC-048, phase.toml allowed_in_code lists exact commands that may run in CODE although blocked_in_code matches; only equality after trimming counts, and adding an entry is a loosening the owner accepts.
Found: FND-044, phase test-changed stopped on a crate inside a workspace that is neither a member nor excluded (Zephium vendor/async-imap); such a crate is now skipped when its cargo metadata call fails, other failures stay errors.
Found: FND-045, the preset block patterns are case-sensitive, so CARGO TEST passes the CODE guard on Windows (T-235, open).
Found: FND-046, crates in a workspace's exclude list are still selected as projects of their own; in Zephium about 150 vendored units (T-236, open, needs the owner's choice).
Done: every lock writes a holder file (pid, command, folder, start time); a waiting or timed-out land and every LockBusy error name the holder, or say the recorded holder no longer runs.
Live check: on Zephium the new build selects 2188 units where 0.6.0 failed; the guard allows only the exact allowed_in_code command in Bash and PowerShell.
Not hand-checked: the land wait line end to end; covered by tests/lock_atomic_tests.rs.
