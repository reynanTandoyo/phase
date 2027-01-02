<!-- dossier-format: 1 -->
# DEC-103 · The machine queue is sorted by an optional priority level from 0 to 5

- kind: decision
- status: approved
- created: 2027-01-02T16:35:06+01:00
- author: reyna
- via: reyna - claude
- approved: 2027-01-02T16:35:06+01:00 by reyna
- valid-from: 2027-01-02T16:35:06+01:00
- task: T-503
- standing: yes
- topic: concurrency,cli
- code: src/queue.rs
- history: 2027-01-02T16:35:06+01:00 reyna via reyna - claude: created
- history: 2027-01-02T16:35:06+01:00 reyna via reyna - claude: approved

## Decision

Each command that waits in the machine queue takes an optional priority level from 0 to 5. The default is 5. The line is sorted by this level, 0 first and 5 last; within the same level it stays first come, first served. Agents use a level only when it is necessary. A running command is never stopped for a more urgent one. This replaces the sentence 'Nobody overtakes' of DEC-083; everything else of DEC-083 stays.

## Reason

The owner decided it on 2027-01-02: urgent runs must be able to go first, and a level is more useful than a command that puts one project first. Single waits lasted up to 69 minutes.

## Rejected

A command such as phase queue first <project> (the first proposal): it knows only first or not first. Only the order of arrival (DEC-083): an urgent run waits behind everything.
