<!-- dossier-format: 1 -->
# DIG-018 · Digest of T-274: [M39] GitHub #28: workers land in order of arrival and hold the land lock only briefly

- kind: digest
- status: approved
- created: 2026-12-25T09:53:14+01:00
- author: reyna
- via: reyna - claude
- milestone: T-274
- tasks: T-274, T-275, T-276
- approved: 2026-12-25T09:53:14+01:00 by reyna
- valid-from: 2026-12-25T09:53:14+01:00
- history: 2026-12-25T09:53:14+01:00 reyna via reyna - claude: created
- history: 2026-12-25T09:53:14+01:00 reyna via reyna - claude: approved

## Summary

phase 1.2.0 fixes GitHub #28 (DEC-070): phase land serves the waiting workers of one repository in order of arrival and waits as long as the holder is alive. The 600 s limit is gone. land.lock stays the held lock, so an older phase still excludes this one. phase status shows a Land: line.

The land check runs before the worker joins the line. Under the lock it runs again only when the target branch moved in files the check depends on. The built-in Rust check is skipped when the task changed nothing it depends on; an owner-configured land_check_cmd always runs on the branch. The land journal entry and the JSON say what was run, skipped or repeated, and why.

Found in review before the release (FND-051): the first skip rule missed files that a package reads from outside its folder, such as include_str!("../../README.md"). Such a change now runs the check. When the manifests cannot be understood, the check runs.

Checked live with the release binary and five workers at once: the change of a document landed in 2.5 s without a check while the others were checking, three code changes landed in order of arrival, and deleting a README that the code includes was refused.

Limits: a second check under the lock is still needed when another worker changed Rust code meanwhile, but it reuses the compiled files. When the repository root itself is a Cargo package, every file outside clean_ignore counts as code, so there only clean_ignore files skip the check.
