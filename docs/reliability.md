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

## Multi-job recovery

[The master guide](master.md) covers role boundaries, operational commands and the live trial. These tests use isolated projects and recorded provider streams.

| Interruption or race | Expected result | Regression tests |
| --- | --- | --- |
| A host exits during launch, a vendor is unavailable or two hosts recover the same job. | Keep the assignment, profile and existing owners. Start missing leads. Check the saved launch identity and reject older generations after a stop. | [Master](../tests/integration/master.rs), [shutdown](../tests/integration/stop.rs) |
| A requested change is interrupted before registration or while the lead is working. | Carry the instruction into the next launch. Require a fresh review before approval. | [Revisions](../tests/integration/revisions.rs) |
| A caller addresses a dead recorder, a different master or another agent's mailbox. | Reject the send or reply. Keep prior mail available to the authorized reader. Only acknowledge flushed output. | [Mail](../tests/integration/mail.rs), [sessions](../tests/integration/messages.rs) |
| A writer outlives a vendor, a launch holds a folder or an old record leaves the recent window. | Watch keeps the correct packet and live ancestry, reports drainage and counts the full job history. | [Watch](../tests/integration/watch.rs), [stops](../tests/integration/stop.rs), [processes](../tests/integration/runs.rs) |
| A machine reboots and reuses a process number. | Compare the recorded boot identifier on macOS and Linux when available. Use the process checks for older records. Never signal a process using a saved number. | [Reused process numbers](../tests/integration/database.rs) |
| A worker is loading skills or checking its prompt across a stop and release. | Remember the original generation before preparing the turn. Check that generation in the transaction that registers the worker or raises a skill failure. If a detached launch fails before registration, stop its helper group before releasing the process number. | [Worker preparation](../tests/integration/stop/worker.rs) |
| A merge leaves an unfinished packet or a provider rejects a cleanup continuation. | Direct recovery back to the unfinished packet. Keep a failed cleanup visible in both watch views until the next attempt. | [Partial merge](../tests/integration/recovery.rs), [cleanup recovery](../tests/integration/recovery/cleanup.rs) |
| A local commit lands and cleanup loses its final write after retiring worktrees. | Save a draft before removal. On retry, check the applied commit receipt and finish the report without replaying commits or running the vendor again. | [Interrupted removal](../tests/integration/clean.rs) |
| Evidence or a terminal event fails to write. A connection drops during commit. | Keep status and evidence in the same transaction. Retain the original invocation's identity across a reconnect. A later failure cannot turn a recorded completion into a lost-agent halt. | [Atomic blocks](../tests/integration/blocks.rs), [database recovery](../tests/integration/database.rs) |

In PostgreSQL, registration and master stops take the same project lock before checking active work. A job or check insert may already hold a lock needed by the stop. Using [`FOR NO KEY UPDATE`](https://www.postgresql.org/docs/14/explicit-locking.html#LOCKING-ROWS) lets that insert finish its foreign-key check. The [database tests](../tests/integration/database.rs) hold the foreign-key lock through both registration and stop.

In a separate launch test, a stand-in for `super-skills` slept past the 120-second registration deadline. The original launcher reported the timeout while the helper kept running. On the same test the revised launcher stopped both processes and recorded no run. The automated test exercises the same cleanup path with a failed skill lookup so it can run without a two-minute delay.

PostgreSQL can lose the reply to a successful write. A replay uses the original assignment, registration or message identity. Each transcript stream keeps its next position so two legitimately identical lines remain distinct. For conditional writes and append-only results without a stable application key, [the transaction helper](../src/store/postgres/transaction.rs) uses PostgreSQL's [transaction status functions](https://www.postgresql.org/docs/14/functions-info.html#FUNCTIONS-PG-SNAPSHOT). It returns a committed result, retries a known rollback and reports an uncertain outcome if it cannot decide. A local outage note is scoped to the database, schema and project.

A separate fault-injection trial dropped 16 replies after commit on a disposable PostgreSQL server. The test held the success response until the server reported an idle transaction, closed the local connection and let the CLI reconnect. It exercised creation, assignment, stop, release, job claim, run registration, event, raw line, terminal result, mail, packet creation, ordinary check, escalation, escalation claim, block and halt. Inspection found one intended change at each step. The ordinary test suite includes rollback and replay cases without requiring the proxy.

## Upgrade trial

Two disposable repositories started with the published 0.2.0 binary. The source build upgraded SQLite from schema 14 to 20 and PostgreSQL from 7 to 16. On SQLite, a second `init` preserved the original routing and policy files and both sets of refreshed entries. The integrity and foreign-key checks passed. The PostgreSQL project kept its original identity, settings and halt history without creating a SQLite file. Both trials assigned two jobs and checked stop, read-only resume, explicit release and watch without starting any vendor.

## Assumptions and limits

- The person controls when to spend another turn. A reset time is often unknown. A paused job waits for the [stage command](../README.md#recover-interrupted-work). A new session reuses the checkout and run history when the old context is full or unavailable.
- For `/super-code`, the interactive session leads. Under `/super-master` it oversees detached code-leads chosen by each job’s profile. Existing jobs keep a config name, so editing that file can affect them.
- A run number identifies a recorded invocation. A vendor can omit a session ID or stream a native child. Use `sessions JOB --include-lead` for the directory and `show RUN --raw` for provider events. Native children have no independent Super Code run number. Super Code cannot reconstruct events a provider never wrote.
- Recovery assumes the job folder, store, worktrees and Git objects survive. Keep them together. Back up shared stores and upgrade clients together before opening SQLite schema 20 or PostgreSQL schema 16.
- A master hold stops recorded agents and prevents stale launches. The recorder drains vendor process groups. A tool deliberately detached into a different session outside the recorder's control may require manual inspection. Quitting watch leaves work running.
- All cooperating processes must have the same project files and local process view. A shared PostgreSQL server stores records for many projects. It does not turn one checkout into a distributed executor.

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
