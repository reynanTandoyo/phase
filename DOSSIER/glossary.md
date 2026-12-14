<!-- dossier-format: 1 -->
# Glossary of PHS

## JSON

- meaning: JavaScript Object Notation: machine-readable output envelope and hook stdin/stdout wire format
- history: 2026-12-15T00:05:25+01:00 reyna via reyna - gemini 4 neon high: added

## SHA

- meaning: Git commit object hash (40-hex SHA-1) used to bind TEST and BUILD pass stamps to an exact revision
- history: 2026-12-15T00:05:25+01:00 reyna via reyna - gemini 4 neon high: added

## CLI

- meaning: Command-line interface executable (phase.exe)
- history: 2026-12-15T00:05:25+01:00 reyna via reyna - gemini 4 neon high: added

## TOML

- meaning: Tom's Obvious Minimal Language: format of the repository phase.toml configuration file
- history: 2026-12-15T00:05:25+01:00 reyna via reyna - gemini 4 neon high: added

## CODE

- meaning: Delivery phase 1 (steps 1-2): finish in-scope tasks code-only and merge all branches into the target branch; tests and builds are blocked
- history: 2026-12-15T00:14:17+01:00 reyna via reyna - claude opus 5.5: added

## TEST

- meaning: Delivery phase 2 (steps 3-4): run unit tests and fix-and-retest until green; a pass is stamped with the HEAD SHA
- history: 2026-12-15T00:14:17+01:00 reyna via reyna - claude opus 5.5: added

## BUILD

- meaning: Delivery phase 3 (step 5): build only with a test stamp on the current HEAD; a failed build bounces back to CODE
- history: 2026-12-15T00:14:17+01:00 reyna via reyna - claude opus 5.5: added

## LIVE

- meaning: As in LIVE_TEST, delivery phase 4 (step 6): run live tests without editing source code, filing bugs in the task tracker
- history: 2026-12-15T00:14:17+01:00 reyna via reyna - claude opus 5.5: added

## DONE

- meaning: Final delivery phase: the cycle is complete and the guard is inactive
- history: 2026-12-15T00:14:17+01:00 reyna via reyna - claude opus 5.5: added

## HEAD

- meaning: The git commit currently checked out; test and build stamps bind to its SHA
- history: 2026-12-15T00:14:17+01:00 reyna via reyna - claude opus 5.5: added

## LLM

- meaning: Large language model: the model behind an AI coding agent
- history: 2026-12-15T00:39:19+01:00 reyna via reyna - claude opus 5.5: added

## OS

- meaning: Operating system: Windows, Linux or macOS
- history: 2026-12-15T00:39:19+01:00 reyna via reyna - claude opus 5.5: added

## AI

- meaning: Artificial intelligence: here, AI coding agents such as Claude Code and Antigravity
- history: 2026-12-15T00:39:19+01:00 reyna via reyna - claude opus 5.5: added

## AGENTS

- meaning: As in AGENTS.md: the repository file with rules for AI agents; phase, todo and dossier each manage a block in it
- history: 2026-12-15T00:39:19+01:00 reyna via reyna - claude opus 5.5: added

## ID

- meaning: Identifier, such as a todo task ID (T-012) or a dossier entry ID (DEC-012)
- history: 2026-12-15T00:39:19+01:00 reyna via reyna - claude opus 5.5: added

## TODO

- meaning: As in TODO.md: the task list managed by the todo tool
- history: 2026-12-15T00:39:19+01:00 reyna via reyna - claude opus 5.5: added

## TTY

- meaning: An interactive terminal (console) on stdin; owner-only phase commands require one, agent shell tools have none
- history: 2026-12-15T00:39:19+01:00 reyna via reyna - claude opus 5.5: added

