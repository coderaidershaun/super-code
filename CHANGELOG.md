# Changelog

## Unreleased

- Coordinate several code-leads with `/super-master`. Watch a master, pause it and recover its jobs from a fresh session. Recover a standalone job with `/super-code resume N`.
- Send and reply to direct messages between recorded agents across providers. Discover other code-leads with `sessions --peers`. Inspect the interactive inbox with `inbox --lead JOB`.
- Preserve pending changes to a plan across retries and require a fresh review before approval. Record a run's result with its terminal status, handle lost PostgreSQL replies and keep a draining checkout visible in watch.
- Set every route at initialization with `--codex`, `--claude` or `--agy`. New projects use all three by default. Existing jobs keep their selected config.
- Track recorded agents, continuations, unread messages and provider-reported native session IDs. Include the interactive lead with `sessions --include-lead`.
- Recover interrupted packet launches, quota pauses, repairs, cleanup and conflict resolution in the original checkout. Use `--fresh` for expired worker or packet sessions.
- Check the combined result after resolving conflicts. Preserve staged files and unrelated stashes during local delivery. Save unsubmitted cleanup edits and undelivered resolutions in patches.
- Refresh unedited 0.2.0 entries automatically. Upgrade SQLite to schema 20 and PostgreSQL to schema 16 in place. Back up the store and upgrade clients together.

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
