# Reliability checks

The [recovery guide](../README.md#recover-interrupted-work) lists the commands to run after an interruption. This page records the failure cases a change to Super Code must keep working. The review started at `4acc5f6` on 18 December 2026 and followed a job from project setup through local delivery.

## Where work could be lost

The most serious cases either lost an agent's work or allowed the wrong work to reach the person's branch.

| Priority | Failure | What protects the job | Test |
| --- | --- | --- | --- |
| 1 | An owner finished while its launcher was still recording the start. A second launch could overwrite its judgement or start a duplicate. | The store registers the run and claims the packet together. A later update must match that owner and the previous state. Starting a partial group fills only missing positions. | [Packet recovery](../tests/integration/recovery.rs) |
| 2 | A provider limit consumed retries. A child could outlive its owner or finish after the lead stopped watching. | Each attempt records its checkout, parent and continuation. Limits pause work. The next owner can review the complete directory, messages and worker trees. The recorder drains queued output even when a CLI exits quickly. | [Provider failures](../tests/contract/vendor_failures.rs), [pipe and process tests](../tests/integration/runs.rs), [messages](../tests/integration/messages.rs) |
| 3 | Rerunning verification, cleanup or conflict resolution could discard an edit, accept partial work or pay twice for a completed turn. | Save the assignment before launch. On re-entry, find the recorded result or continue the pending turn. Check the original parent and staged tree before accepting an interrupted Git operation. Keep a patch when delivery rejects resolver edits. | [Cleanup](../tests/integration/clean.rs), [delivery onto the starting branch](../tests/integration/apply.rs) |
| 4 | A changed check, an earlier merge or a later commit after a resolved conflict could bypass validation. | Run the confirmed bytes, require the current merge, wait for writers and test the combined replay when the starting branch moved. Stop if the original Git index cannot be copied safely. | [Validation](../tests/integration/recovery.rs), [snapshots](../tests/integration/base.rs), [replay](../tests/integration/apply.rs) |
| 5 | Choosing a provider could still send a prompt check, review or cleanup to another CLI. | Each [single-provider profile](../src/config/providers) sets all 11 purposes. A job retains its config name. Setup preserves edited profiles and recognizes the shipped 0.2.0 files. | [Setup](../tests/integration/setup.rs), [full workflows](../tests/integration/walkthrough.rs) |

## Assumptions and limits

- The person controls when to spend another turn. A reset time is often unknown. A paused job waits for the [stage command](../README.md#recover-interrupted-work). A new session reuses the checkout and run history when the old context is full or unavailable.
- The interactive lead stays in its original CLI. Start in the matching provider to keep the whole workflow there. Existing jobs keep a config name, so editing that file can affect them.
- A run number identifies a recorded invocation. A vendor can omit a session ID or stream a native child. Use `sessions JOB --include-lead` for the directory and `show RUN --raw` for provider events. Native children have no independent Super Code run number. Super Code cannot reconstruct events a provider never wrote.
- Recovery assumes the job folder, store, worktrees and Git objects survive. Keep them together. Back up shared stores and upgrade clients together before opening SQLite schema 17 or PostgreSQL schema 10.

## Where the behavior lives

The original command directory had 24 direct children. Grouping related implementations keeps each Rust module within the repository's layout limits. Public command imports still use `super_code::commands`. The move was checked separately against command help, installed files, flags and the tests.

| Before, under `src/commands` | Current implementation |
| --- | --- |
| Setup, profile and routing commands at the root | [project](../src/commands/project) |
| Request and orchestrator selection at the root | [intake](../src/commands/intake) |
| Run inspection, halts and messages at the root | [history](../src/commands/history) |
| Output, store options and file destinations at the root | [console](../src/commands/console) |
| `packets/start.rs` and `packets/wait.rs` | [packets/launch](../src/commands/packets/launch) |
| Display code alongside the monitor's state | [watch/draw](../src/commands/watch/draw) |

Keep provider diagnostics in [vendors](../src/vendors), ownership changes in [the store](../src/store) and recovery decisions with the command that knows the workflow stage. A shared retry loop would spend credits without knowing whether a result had already committed. Reconstructing ownership from process logs would race short-lived agents. Rewriting the default config whenever someone switches providers would change existing jobs.

## How to verify a change

Use Git and PostgreSQL 14 or later with `initdb` and `postgres` available. The tests start disposable databases. Requiring PostgreSQL makes a missing test server fail the run.

```sh
cargo fmt --all -- --check
cargo build --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
SUPER_CODE_TESTS_NEED_POSTGRES=1 cargo test --workspace --locked --no-fail-fast
cargo rustc --locked --lib -- -D unreachable_pub
```

The [fitness tests](../tests/fitness/repository.rs) guard module layout, source headers and file size. The end-to-end tests run the real CLI and Git with scripted vendor programs. They exercise mixed and single-provider jobs, quota recovery, process termination and terminal output. They cannot establish live model availability, account permissions, billing behavior or remote GitHub merge results.
