# Supervise several code-leads

Start `/super-master <request>` in Claude Code or Antigravity, or `$super-master <request>` in Codex. For a single job use [`/super-code`](../README.md#start-a-project). Install the commands in the repository with `super-code init` using the routing flags you normally use.

The interactive master records the request and the division of work. Each assignment gets a job number, a stable label, a profile and a detached `code-lead`. The lead prepares the plan, manages its packet orchestrators and checks the combined result through cleanup. Packet orchestrators run the individual workers. The interactive host handles decisions that need the person, including approval and delivery. Worktrees and recorded runs belong to the original checkout.

## Start with distinct outcomes

The skill normally issues these commands. To do it by hand, substitute the numbers returned in your project.

```sh
super-code master start "Build a greeting CLI and a reusable farewell module."
super-code master add 1 Sunrise "Own world.py and CLI tests. Agree on the module interface with Sunset."
super-code master add 1 Sunset "Own goodbye_world.py and unit tests. Agree on the interface with Sunrise."
super-code master launch 1
super-code master wait 1 --timeout 30
super-code watch
```

Use `--config NAME` on `start` for a group default and on `add` for a single assignment. The profile's `code-lead` route determines the detached lead's vendor, model, effort and skills. Keep profiles stable during work. Prompt checks, workers and cleanup consume separate calls. Launch only as many jobs as your budget and the providers can support.

`start` and `add` also accept a prompt file or stdin. A repeated `add` with identical label, assignment and profile returns the same job. Changing one under a used label is refused. If `launch` exits with an error, inspect its JSON and stderr. Other independent jobs may have started successfully. Repeating a normal launch fills the remaining positions. It leaves recorded turns alone.

Split by ownership. When a later job needs an earlier commit, defer that assignment until the required files are available. A master's `finished` state means its **assigned** jobs finished. Compare the integrated result to the saved request before declaring the whole task complete.

## Concurrency and approval

Each master can run **three jobs at a time** by default. `master add` can queue more. A lead and all of its packet owners and workers occupy one slot together. A job still occupies its slot if a worker outlives its lead or a foreground command is verifying, repairing, merging, cleaning or delivering its work. A paused, idle job keeps its files and frees its slot.

Read `job_limit`, `active_jobs` and each job's `queued` flag in `master status` or `master resume`. At capacity, keep waiting for mail or a released slot. A timeout only ends the wait. Repeat `master launch` to fill openings in job order. Recover an existing job with its own `supervise` or `next` command. A targeted retry and a direct packet launch respect the same limit.

Only the user can authorize more than three. Agree on the exact count for this master before the interactive session records it. For example, after the user agrees to four jobs for master 1, run the first command below. The second restores the default.

```sh
super-code master limit 1 4 --user-approved
super-code master limit 1 3
```

The CLI rejects an increase above three without `--user-approved` and rejects limit changes from recorded agents. The flag records the interactive caller's statement that the user agreed. The count and `limit_approved_at` survive a restart. Another master retains its own limit. Lowering the count closes admission for new jobs until enough slots are free. It preserves existing work.

## Direct helpers

Use a helper when a bounded task needs a separate agent and a recorded answer. Each invocation runs in the foreground. A shell can run several independent calls concurrently. Keep the exit status and run number of each.

```sh
out=$(mktemp -d) || exit 1
super-code run --helper --tier standard --summary "Check the parser diff and cite evidence" > "$out/parser.txt" &
parser=$!
super-code run --helper --tier small --summary "Find tests covering invalid input" > "$out/coverage.txt" &
coverage=$!
wait "$parser" || echo "Check the parser review"
wait "$coverage" || echo "Check the coverage review"
cat "$out/parser.txt" "$out/coverage.txt"
```

An interactive caller starts a standalone run. A code-lead starts a child in its assigned job, using its selected profile and sharing its slot and stop. No new job or packet is created. Resume with `super-code run --resume RUN --summary "Follow up"`. A code-lead can consult a checkout with `--cwd DIR`. Its helpers remain advisory. Use the normal packet workflow for implementation and the [validation commands](../README.md#recover-validation) for approvals.

For standalone edits, supply both `--write` and `--cwd DIR` on the initial call. Choose a dedicated directory outside the project and managed worktrees. A live writer reserves the checkout, including overlapping parent and child directories, even if its recorder goes away. Coordinate across separate stores yourself. Helpers keep their recorded mode on resume. Watch distinguishes `step=helper` from `step=helper-write`. Read-only intent is enforced by instructions and CLI command restrictions. A vendor can still access the filesystem. A master stop applies only to its assigned jobs.

## Send a message

All commands use the same project store. A run number addresses one recorded invocation across vendors. The vendor's native session ID is useful for resuming a session. A message ID identifies a single note for a reply.

| From | How to reach the recipient |
| --- | --- |
| Interactive host | `super-code sessions 3 --include-lead`, then `super-code message 12 "Keep the public API stable."` |
| Recorded agent | `super-code message parent "The combined test failed."` or `super-code message lead "I need a decision."` |
| Recorded supervisor | `super-code message 14 "Please verify the Unicode case."` for a live descendant in its job |
| Same-job peers | Find the run with `super-code sessions` and use `super-code message --peer 15 "What interface did you verify?"` |
| Other code-leads of this master | Discover active leads with `super-code sessions --peers`, then use `message --peer RUN TEXT` |
| Recorded recipient | `super-code inbox --wait 30` followed by `super-code reply 8 "I verified both commands."` |
| Interactive recipient | `super-code inbox --lead 3` followed by `super-code reply 9 --lead 3 "Keep the result local."` |

On a managed job, `lead` addresses the interactive master's mailbox for that job. The recorded code-lead has its own run number. Workers can reach the direct parent with `parent`. A peer note is advisory. It grants no additional scope, approval or authority to read another inbox.

- **Queued** means the store accepted the note for that run. An agent checks its inbox at work boundaries. A long command or model call may delay retrieval. Never wait for a parent that is blocked on the child.
- **Read** means the inbox command flushed the note to its output and recorded a receipt. If it fails in between, a note can appear again. Use the message ID. `inbox --peek 12 --all` inspects history without marking anything read.
- **Replied** means a new note records `in_reply_to`. Inspect the work and checks to establish completion. A timeout or an unread message alone cannot establish failure.

A run can end before reading its mail. Inspect outstanding messages and deliberately contact its active successor if the request is still relevant. The CLI does not reroute old directions automatically or start a paid turn just to read mail. A structured decision, an unrecorded native subagent and a dead recorder cannot receive new messages. These routing checks assume trusted processes on one host with access to the same files. The agents have shell permissions.

## Review a plan

With `confirm: person`, the lead reports the review screen and exits. Review `super-code packets show JOB --all` and the current screen. If the screen is missing and no correction is outstanding, recover it with `super-code packets ready JOB`. For a requested change before approval, give the correction to that job's lead.

```sh
super-code master launch 1 --retry 3 --instruction "Also test blank names and preserve nonblank spaces."
super-code master wait 1 --job 3 --timeout 30
```

Use `--instruction -` to pass multiline corrections on stdin. Unreviewed instructions survive a failed launch. Only the assigned lead's successful new review can clear them. Check the revised evidence yourself. Wait for the lead to exit and use the latest confirmation command and hash only after the person chooses “Build it”. Resume the lead with `super-code master launch 1 --retry 3`. With `confirm: none`, a successful review allows the lead to start work itself.

After approval, preserve the checked inputs. Keep acceptance commands valid in both the working tree and a committed, integrated tree. Check files, outputs or a comparison with `$SUPER_CODE_BASE`. A dirty-file listing changes at commit time.

## Recover without duplicating work

Return to the original project. Keep its store, job folders, worktrees, credentials and Git objects intact. Use `/super-master list` to find a lost number, then `/super-master resume 1` in a new session. The underlying `super-code master resume 1` reads back the request, assignments and pending corrections without spending a model turn or releasing a hold. A standalone job has `/super-code resume 3` and `super-code resume 3`.

| What you see | Next step |
| --- | --- |
| `queued` | Wait for an opening with `master wait 1`. Then inspect `master resume 1` for the current action. |
| `active` runs or a `busy` folder | `master wait 1 --timeout 30` returns on mail, a decision, completion, halt or timeout. Use `--job 3` while other jobs await decisions. Wait again on timeout. |
| `wrapping_up` | A lead is still connected after delivery or while waiting for a delivery choice, or the remaining packet agents are exiting after their work passed. Other packets can still require attention. The job keeps its slot. Use `master wait 1 --job 3` and check the next action once the run ends. |
| `pausing` | An interruption has been requested. Wait for the agent to exit before resuming it. |
| `orphaned` | A recorder has gone away while a related process still holds the checkout. Inspect the process and `watch --once`. Keep the checkout reserved until the writer exits. |
| Missing lead, `paused` or `failed` | Read `super-code show RUN --events`, `super-code sessions JOB`, prior mail and the checkout. Resolve the cause first. Use the snapshot's `supervise` command for the original job when idle. An ordinary launch skips prior turns. |
| Full context, unavailable session or quota | Wait for capacity or access to return. A full context or a reported missing session gets a fresh context with recorded history. Use `master launch 1 --retry 3 --fresh` if a saved session is otherwise unusable. |
| Interrupted worker | The owner inspects partial edits and runs `super-code run --resume RUN --summary` using the latest run number. Supply text only to change the instructions. The next turn keeps the agent identity and links to the previous turn through `resumed_from`. |
| `recorded_status` is `merged` but the snapshot shows an unfinished packet | The combined tree contains only completed work. Follow `next` to retry outstanding packets within their limits, then merge again before verification. |
| `revise` or `review` | Continue pending corrections with the targeted retry, or check the current review as described above. |
| `collect`, `verify`, `clean` or a merge conflict | Follow the saved `next` step or resume the lead when offered. Inspect unresolved files before continuing a merge. Keep any recovered patch private. |
| `deliver` | Inspect the verification report and shortfalls. Use `packets finish JOB CHOICE` one job at a time. The choices are `keep`, `merge`, `pr` and `pr-merge`. A result with `local_only: true` permits only `keep` and `merge`. Publication needs separate authorization. Check what actually happened in `delivery`. |
| `halted` | Inspect `super-code halt show`. Fix the fault before a person clears it at a terminal. An unreachable configured database never causes a fallback to another store. |

**Pause safely.** `super-code master stop 1` records the hold first, invalidates older launches, then waits for the recorded agents and busy folders. A timeout leaves the hold in force. Inspect `super-code master status 1` and `super-code watch --once`. Only on an explicit decision to continue, run `super-code master resume 1 --release-stop` once drained. This permits further launches. It starts none. `super-code packets stop JOB` permanently ends that individual job.

`watch` groups the runs under their jobs and master. `watch --once` reports live runs and outstanding work, so a clean finish can produce empty output. `master status` keeps the completed history. `recorded_status` is the stored phase. `status` includes observations such as a lost connection before the waiter collects the result. `stage` determines the next action. `unread` counts host mail and `pending` identifies runs with unread notes.

On each `watch --once` run line, `status` describes the agent, `job_status` describes its job and `packet_status` gives the packet outcome when available. When the agent's displayed status differs from its process record, `recorded_status` preserves that record. A packet agent may be `wrapping_up` while other packets are still building. The `step` field identifies helpers and their role. If validation cannot be trusted, `validation` gives the reason in place of pass counts (`changed`, `missing`, `unreadable` or `invalid`).

After verification, `workflow` shows `clean`, `review` or `deliver`. The recovery `stage` remains `clean` until preparation succeeds. Look for `review`, `review_run`, `delivery_error` and `next`. If review completed but preparation stopped, fix the reported problem and run `super-code clean JOB`. An older job may only say `delivery_pending` when no failure was stored. Never infer a completed delivery from a successful agent exit.

The master reports `wrapping_up` when all occupied slots are waiting for agents to exit after acceptance. A folder lock alone shows as `busy`. If watch cannot inspect a folder lock it reports that job as `unavailable` and continues to show other jobs and halts. A stop or lost recorder can instead show `stopping` or `orphaned`. Each still counts towards `active_jobs`. A completed delivery returns to `finished` once the last run and lock are gone.

## Interruption reasons

A recorded agent can report a missing dependency with `super-code pause database`. Use only a reason code. This stops the caller's vendor and needs no extra agent. An external supervisor reads `super-code downtime JOB`. Inside the job `super-code downtime` inherits its number.

| Reason | What to do before continuing |
| --- | --- |
| `database`, `access` | Restore the project's database or the required access. A tool error in the conversation alone does not pause an agent. |
| `network`, `unavailable`, `capacity` | Wait for connectivity, provider availability or the quota reset. |
| `context`, `session_expired` | Inspect saved messages and changes. A fresh context will use the same checkout and recorded assignment. |
| `turn_limit`, `timeout` | Check the remaining work and the budget. |
| `interrupted`, `abandoned` | Confirm the old process has exited. Check for partial command effects. |
| `resume_failed` | A worker's continuation failed. Inspect that run before resuming its outstanding edits. |
| `stopped` | Respect the master's hold. Only an explicit release allows new work. |
| `store_lost`, `halted` | Restore the original store or resolve the project fault. Use [independent review](../README.md#recover-validation) for legacy validation faults. Other halts need a person at the terminal. |

A job snapshot includes `lead_agent` and each packet's `agent` alongside the latest run numbers. For interrupted work, `downtime` identifies the agent, turn, cause and time. In `super-code watch` one agent row covers all linked turns. In `watch --once`, `run` is the current call and `agent` remains stable. Use the current run for messages and resumption.

The downtime log closes an interval when a linked turn starts. The wait includes time spent on approval or scheduling. If a recorder vanished, `estimated` marks detection time. A null end means there is no linked successor. For example, a one-off decision can be superseded by a later workflow step.

## Why a shared inbox

- [Herdr's socket API](https://herdr.dev/tui/docs/socket-api/) associates a wait with a specific agent occupying a terminal. Its [automation guide](https://herdr.dev/tui/docs/agent-automation/) explains why a timed-out submission needs a state check before retrying. [Herder's session commands](https://github.com/herder-sh/herder/blob/main/crates/herder/README.md) queue input behind an ongoing turn. Super Code targets a recorded run and makes waiting independent of submitting a note.
- [Codex App Server](https://learn.chatgpt.com/docs/app-server#steer-an-active-turn) supports steering a specific live turn. [Claude Code](https://code.claude.com/docs/en/cli-reference) also accepts streaming input, and [Claude agent teams](https://code.claude.com/docs/en/agent-teams#architecture) use per-agent mailboxes. The existing [Codex CLI](https://learn.chatgpt.com/docs/non-interactive-mode) and other headless providers differ in how they consume input. A shared store lets them exchange messages without a second writer in a live vendor session.
- [A2A task lifecycles](https://a2a-protocol.org/latest/topics/life-of-a-task/) distinguish ongoing context from a terminal task. Here the job carries the context and a retry links a new run to its predecessor. This is a local cooperative protocol backed by the project's SQLite or PostgreSQL store. It does not expose an A2A server or emulate provider-native live steering.

## Live trial

A disposable Git repository exercised the installed `/super-master` entry with two jobs. The request asked for a fully tested Python CLI supporting `hello-world` and `goodbye-world`, Unicode names, useful errors and a local merge. The master ran in Antigravity. The job profiles selected Codex and Claude Sonnet through Antigravity. The native Claude Code account was unavailable during this test.

An early run used a dirty-file listing in a check. It passed during development and failed after the files were committed. The attempt also exposed that an inspection command could release a hold. The trial was stopped. The CLI now rejects checks that rely on a dirty-file listing during preparation. The skill explains how to check a committed result. Releasing a hold takes a separate `--release-stop` action.

| Exercise in the second run | Observed result |
| --- | --- |
| Stop the interactive host after both code-leads launch. Return through `/super-master resume 1` in a fresh session. | Both original leads remained active under the same master. No new master, job or duplicate lead was created. |
| Agree on a shared module before integration. | Four direct peer messages connected the leads. The proposal, change and acceptance were linked by reply IDs. |
| Terminate the worker's recorder after it writes `goodbye_world.py`. | The record for run 9 ended as `killed`. Its packet owner resumed it as run 14 with the same vendor session and checkout. The partial file matched the final module byte for byte. |
| Follow delivery through the terminal and 750 `watch --once` snapshots. | Both jobs finished and merged locally. Of 37 runs, 36 completed and one was deliberately interrupted. All 23 messages were read. The final snapshot had no active runs or pending mail. Only the main worktree and branch remained. |
| Check the integrated CLI independently. | All 12 app unit tests and 30 command-line cases passed, including exact output, Unicode, whitespace, missing values and invalid commands. |

In a separate live test, a Codex worker generated a random name and sent its actual greeting to a Claude worker through the CLI. The Claude worker ran the farewell command with that name and replied. Codex acknowledged the matching output. The three direct notes had read receipts and a fourth summary reached the interactive mailbox. No human or master forwarded a peer message.

The [reliability checks](reliability.md) cover repeatable cases with scripted providers and real local databases. Model access, availability and provider behavior can change.
