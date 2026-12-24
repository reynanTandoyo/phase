<!-- dossier-format: 1 -->
# DIG-015 · M36: worker models per level built into phase.exe

- kind: digest
- status: approved
- created: 2026-12-24T15:38:20+01:00
- author: reyna
- via: reyna - claude
- milestone: T-261
- tasks: T-261, T-260
- approved: 2026-12-24T15:38:26+01:00 by reyna
- valid-from: 2026-12-24T15:38:26+01:00
- history: 2026-12-24T15:38:20+01:00 reyna via reyna - claude: created
- history: 2026-12-24T15:38:26+01:00 reyna via reyna - claude: approved

## Summary

The worker models for levels 1 to 4 are built into phase.exe (src/levels.rs), so installing a new phase changes them in every project (DEC-067). Before, each phase.toml held its own copy.

A level set in phase.toml still overrides the built-in list and needs the owner's accept. The unchanged defaults an older phase init wrote are ignored, so the five existing projects needed no edit. A running cycle keeps the models it started with. phase status lists the models per level.

Orca 1.4.321 still refuses gemini-4-neon with effort xhigh; the model name gemini-4-neon-xhigh without an effort flag runs at xhigh, checked with a real worker.

To change a model: edit src/levels.rs, README.md and src/assets/orchestrator.md (a test compares them), then release and install.
