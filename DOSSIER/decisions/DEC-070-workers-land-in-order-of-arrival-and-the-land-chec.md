<!-- dossier-format: 1 -->
# DEC-070 · Workers land in order of arrival, and the land check runs before the land lock

- kind: decision
- status: approved
- created: 2026-12-25T09:16:06+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-25T09:16:06+01:00 by reyna
- valid-from: 2026-12-25T09:16:06+01:00
- task: T-274
- standing: yes
- tags: land,lock,queue
- topic: concurrency
- code: src/cmd/land.rs
- history: 2026-12-25T09:16:06+01:00 reyna via reyna - claude: created
- history: 2026-12-25T09:16:06+01:00 reyna via reyna - claude: approved

## Decision

phase land serves waiting workers of one repository in order of arrival and waits as long as the holder is alive, without a time limit. The land check runs before the worker joins the line; under the land lock it runs again only when the target branch moved in files the check depends on. The built-in check is skipped when the task branch changed no file it depends on; an owner-configured land_check_cmd always runs on the branch itself. Every landed commit has passed the check, or differs from a commit that passed only in files the check does not depend on. phase status shows who lands and who waits. The rest of DEC-037 and DEC-063 stays.

## Reason

With five workers landing together, one waited more than 15 minutes while later ones landed, and three more tasks could not start (GitHub #28). The lock was retried at random moments, gave up after 600 s, and was held during a check of 1 to 3 minutes. The owner started M39 on 2026-12-25.

## Rejected

Only a longer time limit: a worker could still be overtaken again and again. Checking only before the lock: two changes that pass alone can break together. The machine-wide queue for lands: lands of different repositories do not disturb each other.
