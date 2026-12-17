<!-- dossier-format: 1 -->
# DEC-049 · Files a test unit writes are its outputs, not its inputs

- kind: decision
- status: approved
- created: 2026-12-17T07:55:00+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T07:55:00+01:00 by reyna
- valid-from: 2026-12-17T07:55:00+01:00
- tags: test-select,trace
- topic: testing
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: approved

## Decision

In traced selection, files a test unit writes are its outputs, not its inputs: a later change to such a file does not by itself select the unit.

## Reason

Logs, locks and caches a unit writes made every unit run again on every run (M28 live check). The owner asked Claude to decide the open questions and approved the choices in advance (2026-12-17).

## Rejected

Treating written files as inputs: no unit could ever be skipped on a real project.
