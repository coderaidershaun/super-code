# Changelog

## 0.5.0 - 2026-12-24

- Separate Clean, Review and Deliver in the nine-stage workflow. Watch, master status and recovery use recorded review and preparation results. A failed preparation shows the error and a retry command. Older records with no recorded error show pending delivery.
- Give the agent table more room with a single workflow row. Show recent assistant reports and tool activity, link retried planning failures to their replacements and show how many runs reported cost. `watch --once` includes live excerpts. Treat that output as private.
- Require ergonomics, code simplicity, commenting and independent review by default. `run --concern ergonomics,commenting` supplies the three configured rules in one inspection. Each required outcome needs a completed run and evidence. A new accepted change requires a new final review.
- Check required skills and run limits before work starts. Explain Rust and Zig module headings when a file lacks `//!`. Existing concern lists inherit the standard requirements for the titles they contain. Set `clean.required` to choose the project's required list.
- Validate first jobs against uncommitted starter files when necessary. Keep unrelated files out of the result branch. Results that need local inputs allow only local merge or keep. Recheck current files before merging. Allow two jobs started before the first commit to merge in sequence, including edits and deletions of starter files.
- Refresh unedited 0.4.0 agent entries with `init`. Keep customized entries and project configuration. SQLite and PostgreSQL use the existing schemas.

## 0.4.0 - 2026-12-24

- Show active work consistently in Watch, master status and recovery. An agent exiting after acceptance shows `wrapping_up` and keeps its slot until exit. The live dot and counts follow active work in the current view. Press `a` to find open agents, locked jobs and their parents.
- Distinguish pausing, stopping, orphaned processes and locked folders. Keep other jobs and halts visible when one folder cannot be read. Show missing or changed validation instead of stale counts. Scripts reading `watch --once` can use `recorded_status` for the underlying process state when it differs from `status`.
- Consult a helper with `run --helper --tier standard` from a master or code-lead. Run independent consultations concurrently without creating a new job. Keep the original scope on resume. Standalone edits require `--write --cwd DIR` and an exclusive workspace. The master default remains three concurrent jobs.
- Keep failed prompt checks, changed validation files and command launch faults local to the affected job. Use `check restore` to recover the confirmed bytes while saving any edits. A running packet owner can request `check repair` for a failed command under automatic confirmation. A fresh reviewer must approve the evidence. The CLI reruns the effective command during acceptance, verification and delivery.
- Request independent review of resolved legacy validation and prompt check halts with `halt clear --reason WHY --evidence PROOF`. Preserve other halts, explicit approvals, requirements and retry limits.
- Refresh unedited 0.3.0 agent entries with `init`. SQLite and PostgreSQL keep their 0.3.0 schemas.

## 0.3.0 - 2026-12-24

- Coordinate several code-leads with `/super-master`. Watch a master, pause it and recover its jobs from a fresh session. Recover a standalone job with `/super-code resume N`.
- Run up to three jobs per master by default. Extra assignments stay queued. Only the interactive master can record an explicitly approved higher count with `master limit M COUNT --user-approved`. The setting applies to that master alone.
- Keep one agent row across linked turns in `super-code watch`. Inspect each turn with `sessions` and each interruption with `downtime JOB`, including the reason, timestamps and duration. A recorded agent can report a blocking project database outage with `pause database`.
- Resume interrupted workers in the original checkout with `run --resume RUN`. Preserve partial edits, usage, messages and retry rounds. Use the native session when available and link a fresh context when the old one is full, expired or missing.
- Recover interrupted validation, repair, cleanup and conflict resolution from saved work. Reject duplicate continuations and overlapping writers. Recheck changes made by Git hooks and recover completed commits without repeating paid decisions.
- Keep the final transcript consistent with the run record and confirm packets together. Preserve local recovery information during store outages. Stop launches until the original store returns and the project halt is resolved.
- Send and reply to direct messages between recorded agents across providers. Discover other code-leads with `sessions --peers`. Inspect the interactive inbox with `inbox --lead JOB`.
- Preserve pending changes to a plan across retries and require a fresh review before approval. Record a run's result with its terminal status, handle lost PostgreSQL replies and keep a draining checkout visible in watch.
- Set every route at initialization with `--codex`, `--claude` or `--agy`. New projects use all three by default. Existing jobs keep their selected config.
- Track recorded agents, continuations, unread messages and provider-reported native session IDs. Include the interactive lead with `sessions --include-lead`.
- Check the combined result after resolving conflicts. Preserve staged files and unrelated stashes during local delivery. Save unsubmitted cleanup edits and undelivered resolutions in patches.
- Refresh unedited prior entries automatically. Upgrade SQLite to schema 21 and PostgreSQL to schema 17 in place. Back up the store and upgrade clients together.

## 0.2.0 - 2026-12-12

- Explore an eight-stage job offline with `super-code watch --demo`. From a clone, run `cargo run --quiet -- watch --demo`.
- Filter the watch list with `/`, show live work with `a`, preview agents with Space and expand summaries with Tab. Esc returns to your previous selection. Wide terminals show the list and summary side by side.
- Use `sessions`, `message` and `inbox` to find agents in a job, send them notes across vendors and check read receipts.
- Select the `codex-agy` profile to delegate work to Codex and Antigravity. Jobs retain the selected profile across commands and worktrees. Commit routes can use the `git-commit` skill from super-skills 0.6.0.
- Review a verified result in isolation before choosing whether to keep it, open a pull request or merge it. Existing projects can enable the delivery prompt with `apply: ask` in `.super-code/config-orchestration.yaml`.
- Recheck delegated prompts and reviewed packet settings before starting work. Detect native delegation and guard against concurrent attempts to resume the same vendor session.
- Read SQLite and PostgreSQL records consistently. Concurrent first opens now agree on a project ID even when multiple threads create the project settings at once.

## 0.1.0 - 2026-12-09

- First crates.io release of the CLI for mapping a codebase, running coding agents, checking their work and recording jobs in SQLite or PostgreSQL.
