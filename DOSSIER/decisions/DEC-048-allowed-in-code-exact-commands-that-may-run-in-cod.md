<!-- dossier-format: 1 -->
# DEC-048 · allowed_in_code: exact commands that may run in CODE despite blocked_in_code

- kind: decision
- status: approved
- created: 2026-12-17T06:45:48+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T06:45:48+01:00 by reyna
- valid-from: 2026-12-17T06:45:48+01:00
- tags: guard,code,config
- topic: config,hooks
- history: 2026-12-17T06:45:48+01:00 reyna via reyna - claude: created
- history: 2026-12-17T06:45:48+01:00 reyna via reyna - claude: approved

## Decision

Commands listed in a new phase.toml key allowed_in_code may run in CODE although they match blocked_in_code. A command is allowed only when it equals an entry exactly (after trimming outer whitespace), as one command without shell operators. Adding an entry is a loosening change that needs the owner's phase config accept; removing one is stricter. Meant for generators that run through a test target, such as cargo test -p zephium-desktop --locked export_typescript_bindings.

## Reason

A task that changes the source of a generated file must regenerate it in the same task; the CODE block on test runs made workers defer the task and force it done (GitHub #16). The owner chose the allow list (2026-12-17).

## Rejected

A 'generate in TEST' task marker that phase runs at the start of TEST: more moving parts, and the generated file stays wrong until TEST.
