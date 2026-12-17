<!-- dossier-format: 1 -->
# DEC-053 · [test_select] global and ignore also apply to traced selection

- kind: decision
- status: approved
- created: 2026-12-17T07:55:00+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T07:55:00+01:00 by reyna
- valid-from: 2026-12-17T07:55:00+01:00
- tags: test-select,config
- topic: testing,config
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: approved

## Decision

The [test_select] keys also apply to traced selection: a change to a file matching global selects every unit of the project; a path matching ignore never selects a unit (its observations do not count), and no project is discovered in a folder matching ignore. separate keeps shaping only the untraced inputs, because a trace records what a unit really reads.

## Reason

With the tracer on, global, ignore and separate had no effect, so settings the owner wrote were silently dropped. global only adds runs; ignore is the owner's explicit choice, frozen per cycle, and adding to it is a loosening the owner accepts. The owner asked Claude to decide the open questions and approved the choices in advance (2026-12-17).

## Rejected

Removing the keys: breaks existing phase.toml files and loses the owner's ways to force or skip tests.
