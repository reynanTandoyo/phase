<!-- dossier-format: 1 -->
# DIG-009 · Digest of T-237: [M30] M29 follow-ups: vendored crates, case-blind guard, test_select keys under tracing

- kind: digest
- status: approved
- created: 2026-12-17T08:16:27+01:00
- author: reyna
- via: reyna - claude
- milestone: T-237
- tasks: T-237, T-235, T-236, T-238
- approved: 2026-12-17T08:16:31+01:00 by reyna
- valid-from: 2026-12-17T08:16:31+01:00
- history: 2026-12-17T08:16:27+01:00 reyna via reyna - claude: created
- history: 2026-12-17T08:16:31+01:00 reyna via reyna - claude: approved

## Summary

Decided: DEC-051, a crate in a workspace's exclude list without its own [workspace] is no test project; DEC-052, block patterns ignore case on Windows while allowed_in_code stays exact; DEC-053, [test_select] global and ignore also apply to traced selection (only the owner's entries, not the built-in *.md ignore), separate shapes only untraced inputs. Also recorded: DEC-049 written files are outputs, DEC-050 Dart/Flutter units of one package run one at a time.
Found: FND-045 (case-sensitive guard patterns) and FND-046 (excluded vendored crates selected) are fixed.
Fixed in review: a traced pass was recorded without the owner's ignore entries when global was empty, so such a unit would never be skipped.
Live check: Zephium selects 2058 units, all from its own crates (2188 with vendored copies before); a scratch Python repo skips on an ignored fixture change, runs on a global file change and on a read file change; CARGO TEST, Cargo Build --Release and PYTEST are blocked in CODE.
