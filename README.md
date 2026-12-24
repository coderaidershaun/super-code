# super-code

Run coding jobs across vendor CLIs and follow them in one terminal. Use `/super-code` to lead one job or [`/super-master`](#supervise-several-jobs) to coordinate several code-leads. Each code-lead owns a brief, delegates features to packet orchestrators and verifies the result.

## Start a project

Install Git, [super-skills](https://github.com/coderaidershaun/super-skills) and the vendor CLIs you plan to use. Sign in to those CLIs. Start jobs only in a trusted project. Agent CLIs can execute commands with broad permissions.

Install with `cargo install super-code --locked`. If you have an older installation, follow the upgrade steps below first. To build a local checkout, run `cargo install --path . --locked` in the clone.

```sh
# In your project, choose one setup.
super-code init                         # Mix Codex, Claude and Antigravity
super-code init --codex                 # Codex only
super-code init --claude                # Claude Code only
super-code init --agy                   # Antigravity only
super-code init --profile codex-agy     # Codex and Antigravity routes

super-code config check
super-code watch                         # in another terminal
```

Start in Codex with `$super-code <request>` or in Claude Code or Antigravity with `/super-code <request>`. **The open session stays in charge.** To keep the whole job on one provider, start there and choose the matching flag. Each flag sets all 11 routes, including prompt checks, decisions, reviews and cleanup, and installs that provider's entry. `init --vendor` controls entry installation separately.

With no routing flag a fresh install mixes all three. Codex coordinates the build, Claude handles prompt checks and the strongest tiers, and Antigravity handles small tasks, prompt improvement and cleanup. `--profile codex-agy` keeps the existing two-provider option. Check the CLIs you need with `super-code vendors <vendor>`.

**Switching providers.** Run `super-code init --codex`, `--claude` or `--agy` in the same project. Init preserves an existing default file. When it differs, init adds a named profile such as `.super-code/config-codex.yaml` and records the choice for new work in the Git-ignored `.super-code/config-name.txt`. Init refuses to overwrite an edited profile of the same name. Bare `super-code init` restores mixed routing after a generated single-provider or two-provider install, including the original Claude-only default. A customized default stays in effect.

A job keeps its selected config name across commands and worktrees. Use `super-code start --config NAME "<request>"` to override the local choice for a job. Children inherit the selection. Custom profiles inherit missing purposes from the project default, then the built-in config. Check the resolved routes on the ready screen.

**Upgrading from 0.4.0.** Update clients that share a store together. Run `super-code init` with the provider flags you use to refresh untouched lead and master entries. Your policy, routing, and orchestration files stay in place. The store schema is unchanged. Older concern lists inherit [required inspections](#required-inspections) for the titles they include. Completed cleanups keep their original records. A legacy job with a finished cleanup and no delivery receipt appears as pending. Check whether the work was already delivered manually before retrying it.

**Upgrading from 0.3.0.** Finish active work and update clients sharing the same store together with `cargo install super-code --locked`. Run `init` with your usual provider flags to refresh untouched entries. The store schema stays the same. Review the [current policy](src/config/policy.md) for the new recovery steps. Existing policy files are preserved by default. For an older job with intact approved checks, `super-code check restore --packet DIR` can save the original bytes before you need them.

**Upgrading from 0.2.0.** Finish active jobs and back up the store before opening it with the new binary. Run `cargo install super-code --locked` and upgrade all clients sharing the store together. First use upgrades SQLite from schema 14 to 21 or PostgreSQL from 7 to 17. Older clients refuse newer schemas.

Run `init` with your chosen provider to refresh unedited 0.2.0 entries. Review existing `policy.md` and `config-prompt.yaml` against the [shipped files](src/config). Save local changes before using `init --force`, which replaces the policy and selected entry files. To adopt the delivery question, set `apply: ask` in `.super-code/config-orchestration.yaml`. Update super-skills before adding `git-commit` to a route.

## Supervise several jobs

In Claude Code or Antigravity, start with `/super-master`. In Codex use `$super-master`. Run `super-code init` with your usual routing selection in the target repository to install both entries.

```text
/super-master Build a greeting CLI and a farewell module. Have the code-leads agree on the interface, test both jobs together and keep all work local.
```

The interactive master saves the request, assigns independent jobs and handles approval and delivery. Each job gets its own recorded `code-lead`, profile, packet orchestrators and worktrees. A code-lead can coordinate directly with other code-leads on the same master. Multiple jobs can spend credits concurrently. Assign dependent work once its inputs are available.

**A master runs up to three jobs at a time by default.** An active code-lead and its workers count as one job. A running worker or foreground verification can still hold the slot after the lead exits. Queue additional assignments with `master add`. When a slot opens, `super-code master launch 1` starts the next unstarted jobs. A plain launch skips jobs that already have a lead.

Only after the user explicitly agrees to a higher count for this master, record that choice with `super-code master limit 1 4 --user-approved` (for four jobs). Recorded agents cannot change this setting. `super-code master limit 1 3` restores the default. Lowering the limit lets existing work finish. See [concurrency and approval](docs/master.md#concurrency-and-approval).

Use `/super-master list` to recover a lost number. Return to the original project with `/super-master resume 1`. The commands below inspect saved records without starting a model.

```sh
super-code master status 1
super-code master resume 1             # includes the request and assignments
super-code master wait 1 --timeout 30  # returns early for mail or a decision
super-code resume 3                    # inspect one job, including its master
```

To pause every job in a master, run `super-code master stop 1`. It preserves work and holds new launches. After the workers drain, an explicit `super-code master resume 1 --release-stop` permits work again. This spends no turn. Return to the master skill to supervise the remaining work. **`packets stop JOB` ends that job permanently.**

See the [master guide](docs/master.md) for direct messages, changing a plan, recovery commands and a [live cross-provider trial](docs/master.md#live-trial).

## Ask a helper directly

For a focused task, a master or code-lead can start a recorded agent without creating another job, brief, packet or worktree. Run independent calls in parallel and collect each result. Use the returned run number for follow-up.

```sh
super-code run --helper --tier standard --label "Review" --summary "Check the diff for missing tests. Cite files and lines."
super-code run --resume 12 --summary "Which case should we cover first?"
```

A recorded code-lead's helper stays in its job, inherits the assigned profile and observes its stop. An interactive master's helper is standalone, so a master stop does not reach it. Helpers receive read-only instructions by default. The CLI restricts delegation and workflow commands. The underlying vendor still has its normal filesystem permissions. For an authorized standalone edit, add `--write --cwd DIR` with a dedicated workspace outside the project and its managed checkouts. See [helper scope and parallel calls](docs/master.md#direct-helpers).

## Watch a job

Run `super-code watch --demo` from any folder to try the controls offline. To run the demo directly from a clone, open a terminal in the repository root and run

```sh
cargo run --quiet -- watch --demo
```

The example starts at Build. Press `n` to advance or `p` to go back. It uses no store or vendor.

Open a master to see its jobs, pending decisions and unread messages. Slots in use count jobs with running processes or locked folders. A job waiting for a delivery choice leaves its slot free. To find a running worker, open a job with **Enter**, press **a** to show open work, then press **Space**. Move with ↑ and ↓ to compare agents without leaving the list. Press **Tab** to read the full summary. At 160 columns or wider the list and summary sit side by side.

| Key | Action |
| --- | --- |
| ↑ ↓ or `k` `j` | Select a row. Scroll when the summary fills the screen. |
| `^` / `G` or End | Jump to the first / last row or the top / bottom of a full summary. |
| Enter or → | Open a master, job or agent. |
| `/` | Filter this list by text, model, status, assigned skill or exact run number such as `#6`. Enter keeps matches. Esc clears the search. |
| `a` | Show open agents, locked jobs and their parents. Press again to show all rows. |
| Space | Switch between the current summary and a preview of the selected agent. |
| Tab | Expand or restore the summary. An agent without children already has the full screen. |
| `[` `]` or Page Up / Page Down | Scroll the summary by line or page without changing the selection. |
| Esc or ← | Close the current view or clear filters, then return to the previous list with its selection. |
| `g` or Home | Return to all masters, jobs and runs. |
| `?` / `q` | Show the scrollable key guide / quit the monitor. The job keeps running. |

The job preview shows which stages are complete (✓), current (▶), next or waiting (◇), pending (○) or paused (■). The amber **●** marks active work. A master or job gets the dot while an agent in it is working. Counts follow the branch you opened. A check mark records completion.

A **◇ wrapping up** row means a result is already recorded and an agent still needs to exit. A completed packet can show this while another packet is paused. The job keeps its slot until its processes exit. **Locked** (`status=busy` in plain output) means a workflow command holds the folder without a live agent. **Pausing** and **stopping** describe an interruption in progress. An **orphaned** process still holds its checkout after the recorder exited.

```text
  ◇ to deliver  ·  0 at work  ·  ↻ 1 retried
  Workflow  8/9 done  Delivery prep pending · super-code clean 1
  ✓ Brief ✓ Plan ✓ Prepare ✓ Build ✓ Merge ✓ Verify ✓ Clean ✓ Review ◇ Deliver
```

The job view keeps the stage row above the agent table. **Tab** opens the longer report. The selected row's lower border shows the latest report or interruption and retry. Open a live agent to see up to three recent assistant messages and its latest tool activity. A failed plan attempt keeps its failure and identifies a successful retry. **Paused** means the assignment still needs recovery. A project halt appears separately.

The **skills** column counts assignments. A job shows the lead's assignments. Preview or open an agent for the names. A ✓ beside a skill means a tool call referenced a file in it. Inspection rules appear inline in the prompt. A tool read is separate evidence. Neither alone proves that the agent followed the rules.

The store refreshes every two seconds. `≈` marks a token estimate, `≥` a lower bound on spending and **hit** the share of prompt tokens read from cache. The details include how many runs reported a cost. If only zero costs are known and other prices are missing, spend is **unknown**. A vendor may report tokens only at the end. `watch --once` prints active runs, empty masters and jobs needing attention, including pending lead mail. A quiet monitor can print nothing. Use `sessions <N>` or `master status <M>` for completed work.

For scripts, `watch --once` reports each agent's current `status`, its `step`, `job_status` and `packet_status` when known. For example, `status=wrapping_up` with `job_recorded_status=finished` and `recorded_status=running` means the job finished and the process is still connected. A faulty validation file replaces check counts with `validation=changed`, `missing`, `unreadable` or `invalid`. Master and job recovery snapshots retain the job's original `recorded_status` alongside its current `status` and next `stage`.

Live rows can include `activity`, `activity_at`, `tool`, `report` and `report_at`. Watch looks at the last 64 normalized events per live run. It limits each excerpt to 400 characters and excludes raw tool arguments and results. Treat this output as private. An assistant can quote sensitive material in prose.

After verification, `workflow` distinguishes `clean`, `review` and `deliver`. A job at `delivery_pending` still needs preparation. An explicit failure appears as `delivery_failed` with `delivery_error`. Inspect `next` before retrying. Older versions did not record every error. Only `awaiting_delivery` means a result is ready for a choice.

## The process, end to end

```mermaid
sequenceDiagram
    actor Person
    participant Lead
    participant CLI as super-code
    participant Quick as system-1
    participant Owner as Feature orchestrator
    participant Worker
    participant Critic
    participant Git
    Person->>Lead: Request
    Lead->>CLI: start
    CLI->>Quick: Check request for the lead's model
    opt A material decision is missing
        Lead->>Person: Ask for the decision
        Person-->>Lead: Reply
    end
    Lead->>CLI: Save brief and size features
    CLI->>Quick: Label each feature
    Lead->>CLI: Create packets with checks, then ready
    CLI->>Quick: Check each orchestrator's task
    CLI-->>Lead: Tasks, checks, routes and policy hash
    Lead->>CLI: Start confirmed packets
    CLI->>Git: Isolate each feature on its own branch
    CLI->>Owner: Task, policy and validation
    loop Until checks pass or the packet stops
        Owner->>CLI: Delegate a brief to a tier
        CLI->>Quick: Check the prompt for the receiving model
        CLI->>Worker: Start or resume through the vendor CLI
        Worker-->>CLI: Events, session and result
        Owner->>CLI: Run validation and record evidence
    end
    Lead->>CLI: Wait, merge and verify
    CLI->>Git: Commit verified changes
    CLI->>Worker: Inspect coding standards and check cleanup changes
    CLI->>Critic: Request independent review of the final diff
    CLI->>Git: Prepare one result and remove temporary worktrees
    CLI-->>Lead: Report and delivery choices
    opt No prior choice applies
        Lead->>Person: Offer the available delivery choices
        Person-->>Lead: Choice
    end
    Lead->>CLI: packets finish
    CLI->>Git: Deliver the selected result
```

1. **Brief.** `start` saves the original request, lead metadata and selected config under `.super-code/jobs/<N>/`. It initializes Git if needed. The lead inspects the project and writes `brief.md` with the goal, scope, constraints, assumptions and observable acceptance criteria. It asks only about a material ambiguity or a decision that needs permission.
2. **Plan.** `orchestrators --brief-file <job folder>/brief.md` writes `orchestrators.txt`. Small related changes share an orchestrator. Independent features can run in parallel.
3. **Prepare.** `packets new <N>` creates one folder per feature. The lead writes `job.md` and `validation.yaml`. Each packet needs a required check that runs a command. `packets ready <N>` validates these files, checks the routes and skills, fits each task and records a hash of the reviewed setup. Changed inputs must be restored or reviewed again before launch. The default `confirm: none` starts work after showing this screen. With `confirm: person` the lead waits for explicit build approval.
4. **Build.** `packets start <N>` snapshots the project and creates isolated worktrees. Orchestrators record a pattern and its reason, launch workers and run checks. Parallel writers get their own trees through `tree new` and `tree merge`. A required check must pass. Each negotiable needs a result or a reason. `packets wait <N>` reports any unfinished work. An ordinary unfinished attempt can be retried once. [Provider limits pause work](#recover-interrupted-work) without spending this retry.
5. **Merge.** `packets merge <N>` combines the completed branches in order. Resolve any conflict in the reported worktree, then use `--continue`. A failed, blocked or unfinished task cannot count as a passing build.
6. **Verify.** `packets verify <N>` reruns command checks on the combined tree. A failure seen only there can go to a repair agent within the configured limit. A validated commit records the checks, evidence and shortfalls.
7. **Clean.** A cleanup orchestrator records a plan. Even a small change gets an inspection of names, types, simplicity and comments by default. `clean keep` checks scope, tests, flagged comments and previously passing checks before committing a change.
8. **Review.** A fresh critic checks the accepted result. A new cleanup commit requires another review. Use `super-code clean <N>` to continue without repeating verification.
9. **Deliver.** The default prepares one checked result branch. The lead asks for a delivery choice unless you already gave one for the job. With no answer the result stays local.

### Required inspections

The project controls `clean.required` in [config-orchestration.yaml](src/config/orchestration.yaml). The default is `[ergonomics, commenting, review]`. Older tables inherit these checks for the titles they define. An explicit list replaces the default. A cleanup plan can add optional concerns such as architecture, tests or pruning. It cannot skip a required concern by omitting it.

A cleanup orchestrator can combine the first two checks in one call. The harness puts the configured Super Skills directly into that specialist's prompt, including `code-names-and-types`, `code-simplicity` and `code-comments` by default. The separate reviewer receives the job's diff range and review instructions. For example, on a small Rust change with no findings the orchestrator can run the following commands from its merged checkout.

```sh
super-code clean plan 'Check names, simplicity and comments, then review' --concerns review
super-code run --tier standard --concern ergonomics,commenting --summary 'Inspect the CLI and tests'
super-code clean outcome ergonomics nothing --reason 'The CLI writes directly to stdout without an extra wrapper'
super-code clean outcome commenting nothing --reason 'Both changed Rust files have one-line //! headings visible in the codebase map'
super-code run --tier standard --concern review --summary 'Independently verify the output and error path'
super-code clean outcome review done --reason 'The critic verified both paths against the CLI tests'
```

Use evidence from the actual report. Each required outcome needs a completed inspection, including `nothing`. The store links it to the inspector's run. Rust and Zig module comments use `//!`. Check them with `super-code codebase --only code --with-context`. Commit a repair through `clean keep` before reporting it. Blocked work can be recorded as `not-done` with a reason. Delivery waits for all required outcomes.

## Choosing agents and effort

The [routing policy](src/config/policy.md) gives the order of decisions. The [audit and evidence](docs/policy-evidence.md) distinguish published findings, CLI observations and local judgment. [Anthropic's multi-agent research report](https://www.anthropic.com/research/multi-agent-research-system) describes delegation and its cost in research tasks. A coding project's checks and recorded results are the evidence for changing its routes.

The default config has these purposes:

| Purpose | What the agent does |
| --- | --- |
| `code-lead` | Leads one job through verification. The existing session leads `/super-code`. The configured vendor runs each detached lead for `/super-master`. |
| `code-orchestration` | Chooses a pattern, delegates a feature and verifies the work. |
| `code-clean-orchestration` | Reviews the combined change and manages follow-up work. |
| `git-commit` | Proposes a short subject from the goal and changed paths. The CLI performs Git operations. |
| `tier-small` | Searches, classifies and extracts facts with a simple check. |
| `tier-standard` | Implements a bounded change in known files and writes tests. |
| `tier-strong` | Investigates ambiguous defects and handles work spanning several components. |
| `tier-frontier` | Handles long migrations and difficult escalations. |
| `tier-challenger` | Gives an independent review in a fresh context. |
| `prompt-improve` | Rewrites a prompt when a major issue was found. |
| `system-1` | Answers short questions against a JSON schema, including prompt checks. |

Choose a tier for the task. The [default](src/config/default.yaml), [single-provider profiles](src/config/providers) and [Codex and Antigravity profile](src/config/codex-agy.yaml) set a vendor, model, effort and skills for each purpose. `tier-challenger` starts a fresh review and falls back to `tier-frontier` if omitted. Effort labels differ by vendor. Run `super-code vendors <vendor>` before changing a route.

**Escalation.** A failed required check after a change advances the round. Resume with the failure output, then try a fresh worker at higher supported effort, move up a tier, and finally compare two independently checked candidates. The policy governs selection. The CLI records the evidence, enforces limits and names the next step. `loop.on_block: request` stops the job on a blocked requirement. `packet` stops only that feature. For a faulty check, follow [validation recovery](#recover-validation).

**Cost.** In one earlier project experiment on a 30-line median function and tests, a single cleanup run took 19 seconds and cost $0.27. Orchestrated cleanup took 88 seconds and $0.93 with strong workers, or 95 seconds and $0.26 with small workers. This is a single observation. Use the queries below to measure your own tasks.

## Recover validation

A missing or changed `validation.yaml` stops the affected command. Run `super-code check restore --packet DIR` to restore the exact confirmed bytes. The CLI verifies the saved hash and keeps changed content in a separate file in the packet folder. For a job predating saved copies, recover the original from a trusted copy matching the reported hash. If a check cannot launch, correct the checkout or command environment and retry. Other jobs can continue.

For a command defect, the **active packet owner** can request a correction after a recorded failure in a job with `confirm: none`. For example, if the requirement names `out.txt` and the check looks for `ouut.txt`, the owner can run the following in its packet.

```sh
super-code check run M1
super-code check repair M1 --run 'grep -q hello out.txt' \
  --reason 'The command misspells the file named in M1.' \
  --evidence 'out.txt:1 contains hello. The failed check reports ouut.txt missing.'
super-code check list
super-code check run M1
```

Super Code asks a fresh `tier-challenger` reviewer, falling back to `tier-frontier`. The reviewer sees the original requirement, failed result, proposed command and evidence. It must approve with a reason. A rejected, interrupted, malformed or stale review leaves the command unchanged. Only the command can change. The original file, required outcome, expectations, timeout, retry count and explicit person approvals stay intact. **Approval gives no pass.** The CLI still tests the result at `check done`, on the merged tree and through cleanup and delivery. Inspect the evidence, reviewer run and effective checks with `super-code packets show JOB --all`. Review is a judgment about equivalence. Run commands only in trusted projects.

If an earlier version raised a project halt, inspect `super-code halt show`. After fixing the causes of `validation-changed`, `packet-missing`, `check-cannot-run` or `prompt-fit-failed`, an agent can request one independent review with `super-code halt clear --reason WHY --evidence PROOF`. Cite a path and line with an observation, or a command in backticks and its output. Approval clears the reviewed records together in a single transaction. New halts stay in force. Other workflow and store halts still need terminal confirmation. Use `super-code halt show --all` to find the reviewer.

## Prompt checks and communication

`super-code` starts the vendor's own CLI for each recorded run. A Codex orchestrator can give work to Antigravity or Claude, and the reverse works through the same `run --tier` command. Native delegation is disabled where the CLI supports it. Other agents receive explicit instructions to use Super Code. These checks help prevent mistakes. Agents retain their shell privileges.

The `/super-code` request, each packet and delegated worker prompts pass through the checks in `.super-code/config-prompt.yaml`, including new instructions on a delegated resume. Resuming an interrupted assignment unchanged uses the recorded instructions and skips another model check. A major issue can trigger `prompt-improve`. The CLI rejects rewrites that lose or invent protected tokens or change a recognized restriction. It appends the receiver's fixed instructions afterwards. Structural checks cannot establish that every paraphrase means the same thing. Review the stored decision, original prompt and validation evidence. See the [prompt research notes](docs/prompt-research.md).

A failed prompt check during `packets ready` stops preparation of that job. Fix the cause and repeat `packets ready` before launch. Other jobs can continue. A detected provider limit pauses it for a retry. A failed delegated check refuses the worker launch so its caller can fix the route and retry. On the initial request the lead receives the original with a warning. Internal schema decisions have fixed prompts and do not recursively trigger prompt checks. A standalone `run` defaults to appending model guidance and accepts `--fit-prompt improve`. A parent agent cannot skip the delegated check with `--fit-prompt none`.

```sh
super-code sessions 3
super-code message 12 "Keep the public interface unchanged and run the regression test."
super-code inbox --peek 12 --all
```

`sessions` returns one JSON line per run in the job, including finished and interrupted runs. It lists the stable `agent` number, parent and `resumed_from` links, checkout, role, status, CLI, model, effort, vendor session ID when available, interruption reason and unread count. `native_session_ids` lists any child conversations reported by a vendor outside Super Code. Inspect them through the parent’s trace. Only recorded Super Code runs have a **run number** for messages. An interactive host can steer a live agent. A recorded agent can steer its descendants in the same job, contact its parent and send advisory messages to peers. Managed code-leads can also reach each other across jobs of the same master.

```sh
# Inside a recorded run
super-code sessions
super-code message parent "The tests pass. Please review the diff."
super-code message --peer 13 "Can you verify the public interface?"
super-code inbox --wait 30
super-code reply 8 "Verified against the integration test."
super-code message lead "A delivery decision is needed."

# In the interactive lead or master
super-code inbox --lead 3
super-code reply 9 --lead 3 "Keep the branch local."
```

Use run numbers for `message` and message IDs for `reply`. A code-lead can discover other active leads using `sessions --peers`. Agents check their inbox at task boundaries. `--peek` leaves mail pending. `--all` includes read mail. A receipt means the recipient printed the message. Check the reply and the work separately.

`super-code sessions 3 --include-lead` shows the interactive lead or master first with a null run number. A detached code-lead has its own numeric run. `start` reads the selected host's ID when available through `CODEX_THREAD_ID`, [`CLAUDE_CODE_SESSION_ID`](https://code.claude.com/docs/en/env-vars) or [`ANTIGRAVITY_CONVERSATION_ID`](https://www.turboai.dev/docs/antigravity/env-vars/ANTIGRAVITY_CONVERSATION_ID). Some hosts expose the ID only to hooks. Use `start --session-id ID` to supply it explicitly. The monitor shows it in the lead's details.

This is cooperative communication. A vendor may be busy or finish before polling. Use `master stop <M>` for a resumable hold or `packets stop <N>` to end an active job permanently. For a completed agent with a usable session and working directory, `super-code run --resume <RUN> "<follow-up>"` continues the session. Concurrent turns on an active session are refused.

## Recover interrupted work

For a single job, use `/super-code resume 3` in a new session or `super-code resume 3` to inspect its stage. For a managed job, return to its [master](docs/master.md#recover-without-duplicating-work). Leave the store, job folder, Git history and worktrees intact. Inspect the recorded output before spending another turn. See [reliability checks](docs/reliability.md) for the recovery tests.

```sh
super-code packets wait 3 --timeout 30
super-code downtime 3
super-code sessions 3
super-code show 12 --events
super-code inbox --peek 12 --all
```

When a project database becomes unavailable, a recorded agent can call `super-code pause database`. The recorder logs the reason and stops that turn. Agents can also report `access`, `capacity`, `network` or `unavailable`. Use just the code. Keep credentials, connection strings and logs out of reports. Provider failures can also be detected from the CLI's error or termination fields.

`super-code downtime 3` prints one JSON line per interruption. `agent` identifies the first run of the conversation. `run` identifies the interrupted turn. `reason` and `paused_at` record the cause and time. `estimated` marks a missing recorder whose exit was detected later. `resumed_by`, `resumed_at` and `downtime_ms` stay null until a linked continuation starts. This measures the wait between calls, including any delay before a person restarts the job. A one-off decision without a linked successor can keep null fields.

After fixing the cause, run the saved next step. The CLI waits for an explicit retry. Interrupted attempts preserve their remaining rounds. If the **Super Code store** itself failed, reconnect to the original store and inspect `super-code halt show`. Recovery imports local records and keeps the project halted until a person clears the fault at a terminal.

| Where it stopped | What to run |
| --- | --- |
| Code-lead of a managed job | Follow `super-code master resume 1`, for example `super-code master launch 1 --retry 3` |
| Fitting packet prompts | `super-code packets ready 3` |
| Launch or a paused packet | `super-code packets start 3` then `super-code packets wait 3` |
| A worker in an open packet, from its active orchestrator | `super-code run --resume 12 --summary` |
| A repair on the combined tree | `super-code packets verify 3` |
| Cleanup or conflict resolution during delivery | `super-code clean 3` |

Use the latest run number. A linked turn keeps the same agent row in `super-code watch`, including costs, skills and children across turns. `watch --once` shows the current run with its stable agent number, previous run and recovery details. Inspect individual calls with `show RUN --events`.

Super Code reopens the recorded native session in its checkout when possible. A full context, a reported expired session or an interruption without a usable session ID starts a fresh context linked to the same work. Use `--fresh` only if a saved session cannot continue. The worker should inspect partial changes and earlier messages before repeating actions. Completed packets stay closed. Checks and cleanup cannot accept a paused worker's edits until that worker completes.

Cleanup keeps interrupted edits in place. If an agent finishes with edits outside `clean keep`, inspect `clean/unsubmitted-<RUN>.patch` in the job folder. During local delivery, a failed resolution leaves `clean/rejected-<RUN>.patch`. If local changes block a checked resolution, look for `clean/replay-<COMMIT>.patch`. These last two patches include the replay from the original branch tip. Keep patches, prompts and transcripts private. Review a patch and run `git apply --check <path>` in a separate checkout before applying it.

## Git and delivery

A new project starts on `main`. The build works on separate branches. A private base snapshot can include uncommitted project files so workers see the local context. The delivery mode shown by `packets ready` stays with that job even if you edit the project later. The default delivery process replays the verified changes on committed history and checks the result again. If a required uncommitted dependency is missing in a project with history, or if a merge conflicts, the CLI reports the problem and preserves the work.

**Before the first commit**, a starter project may already have a manifest, source files and local drafts. The result branch includes only paths touched by the job. If the job changes an existing input or needs the other local files for its checks, Super Code validates the result against the original snapshot in a disposable checkout and marks it `local_only`. Choose `keep` or `merge`. Neither pushes. A merge rechecks with current project files and protects overlapping edits. If a different branch is checked out, the CLI creates or updates local `main` separately and leaves that checkout in place. A local-only branch may require the starter files to build.

The `git-commit` purpose accepts an ordered `skills` list, initially `[git-commit]`. Those skills are provided inline to a structured CLI call at the validated commit. Its only output is the proposed subject. A rejected subject falls back to the brief. The CLI owns staging, the validation record, commit, branch cleanup and publication. An older config with no commit route, or a route with `skills: []`, uses the local subject.

With `apply: ask` the result is on `super-code/<N>/result` after the job's temporary branches and worktrees are removed. Choose one outcome with `super-code packets finish <N> <choice>`.

| Choice | Outcome |
| --- | --- |
| `pr` | Push the result and open a GitHub pull request into `main`. |
| `pr-merge` | Open or reuse the PR and request its merge. Confirm the merge before removing the result branch. |
| `merge` | Merge into local `main` and remove the result branch. No remote push. |
| `keep` | Keep the result locally. Run `finish` again when ready. |

PR choices require GitHub CLI authentication and a remote with `main`. A queued or blocked merge needs follow-up. The CLI reports the actual state. Existing projects may specify `apply: commit` to replay locally onto the starting branch, or `apply: none` to leave the merged worktree in place. `packets remove` protects the only remaining copy of work. Use `--force` only to deliberately discard a result.

With `apply: commit`, the CLI records interrupted conflict resolution in `clean/replay.json`. Run `super-code clean JOB` to continue. If overlapping edits require a temporary stash, the CLI identifies that stash by its job and object ID and restores the staged changes as well as the working files. If Git cannot restore them cleanly, the report identifies the saved stash. Keep the job folder and scratch checkout until delivery finishes.

## Command reference

Each command supports `--help`. Replace `<N>` with the job number and `<RUN>` with the run number.

### Project commands

```
super-code init [--codex | --claude | --agy | --profile codex-agy] [--database-url URL] [--vendor claude|codex|agy] [--force]   # set up the store, configs, /super-code and /super-master
super-code watch                             # a live tree of jobs and agents
super-code codebase                          # a tree outline of the repository; --with-context adds each file's purpose
super-code smells                            # every SMELL:, SAFETY:, WARNING: and HAZARD: comment, then the count
super-code halt clear [CODE]                 # confirm the code at a terminal
super-code halt clear [CODE] --reason WHY --evidence PROOF   # review resolved legacy validation halts
super-code show [RUN] [--json | --events | --raw]   # one run in full: its record, events or the vendor's own lines
super-code vendors [VENDOR]                  # installed, version, models, efforts: for choosing the config's models
```

### Master commands

```
super-code master start [--config NAME] "<request>"
super-code master add <M> <LABEL> [--config NAME] "<assignment>"
super-code master limit <M> <COUNT> [--user-approved]
super-code master launch <M> [--retry <JOB> [--fresh] [--instruction TEXT]]
super-code master list | status <M> | resume <M> [--release-stop]
super-code master wait <M> [--job <JOB>] [--timeout S]
super-code master stop <M> [--timeout S]
super-code resume <JOB>
```

### Agent commands

```
super-code start [--config NAME] [--session-id ID] "<request>"                 # what /super-code runs: fit, job folder, skills
super-code orchestrators --brief-file FILE   # the lead: one label per orchestrator
super-code packets new <N> | ready <N> | show <N> [--all]   # the lead: packets of job N
super-code packets confirm <N> --hash <h> --said "Build it"   # only with confirm: person
super-code packets start <N> [--fresh] | wait <N> [--timeout S] | stop <N>
super-code packets merge <N> [--continue] | verify <N> [--config NAME] | remove <N> [--force]
super-code clean <N> [--config NAME]         # resume cleanup
super-code packets finish <N> keep|pr|pr-merge|merge
super-code sessions <N> [--include-lead | --peers]
super-code message <RUN|lead|parent> [--peer] "<text>"
super-code reply <MESSAGE> [--lead <JOB>] "<text>"
super-code inbox [--peek <RUN> | --lead <JOB>] [--all] [--wait S]
super-code run --tier <tier> [--summary] [--skills a,b] [--effort <level>] --label "<task>" "<prompt>"
super-code run --helper --tier <tier> [--cwd DIR] [--write] [--summary] "<prompt>"
super-code check restore [--packet DIR]
super-code check repair <ID> --run COMMAND --reason WHY --evidence PROOF
super-code check list | run [ID...] | done                  # the orchestrator: its packet's checks
super-code check pass <ID> --evidence "<where, and what>"
super-code check fail <N-ID> --reason "<why>" | block <M-ID> --reason "<why>"
super-code tree new [--label L] | merge <PATH>              # the orchestrator: a worktree per writer
super-code run --purpose <purpose> [--config NAME] [--label "<few words>"] [--cwd DIR] "<prompt>"
super-code run ... --prompt-file FILE        # or pipe the prompt on stdin
super-code run --resume <RUN> [--fresh] ["<follow-up>"]   # omit text to continue interrupted work
super-code pause database|access|capacity|network|unavailable   # recorded caller only
super-code downtime <JOB>                    # one JSON line per interruption
super-code decision --prompt "<text>" --format '<JSON Schema>' [--label WORDS] [--config NAME]
super-code watch --once                      # active runs and work needing attention
super-code config list | check
super-code halt show [--all] | raise <CODE> "<message>"
```

### Project and entry commands

Super Code looks for the nearest `.super-code` directory, then the Git root, then the current directory. Nested projects can keep their own settings. `--store` or `SUPER_CODE_STORE` identifies the SQLite store. Jobs record a project location for children in other worktrees so they share the original configuration and database.

`init` writes missing configs, checks the skill names and installs entry commands. It updates the managed codebase section of `AGENTS.md`, preserves other content and sets up the `CLAUDE.md` import for Claude or a mixed install. Use `--vendor` to install a specific vendor's entry. Unedited 0.2.0, 0.3.0 and 0.4.0 entries upgrade automatically. Edited entries require `--force`, which also replaces the project's policy. Routing files keep their contents.

| Vendor | File | Typed as | What happens before the model reads it |
| --- | --- | --- | --- |
| Claude Code | `.claude/commands/super-code.md` | `/super-code <request>` | The file runs `super-code start` itself, so the lead receives the fitted request. |
| Codex | `.agents/skills/super-code/SKILL.md` | `$super-code <request>` | Nothing: the skill tells the agent to run `super-code start` first and work from its output. |
| Antigravity | the same file as Codex | `/super-code <request>` | As for Codex. |

The master entries are `.claude/commands/super-master.md` and `.agents/skills/super-master/SKILL.md`. Both inspect control requests before creating a master. `/super-code resume N` recovers an existing job.

`start` accepts text, a prompt file or standard input. It identifies the interactive vendor from `--vendor` or the session environment. Supply `--model` and `--effort` for an exact match. If unavailable, it uses what the host reports and then any matching `code-lead` defaults. Its output points to the job folder, lead skills and task. A lead whose required skills cannot be fetched stops before starting the job.

### Packet commands

**Orchestrators.** `super-code orchestrators` reads the brief from `--brief-file`, an argument or stdin, and prints one line for each orchestrator, `label=<label>`, and nothing else. A label is one line of at most 40 characters, and no two are the same.

**Packets.** `packets new <N>` reads `orchestrators.txt` and makes `o1/`, `o2/` and so on, each with an empty `job.md` and a `validation.yaml` whose comments give the format and its rules. `packets ready <N>` lists every fault, one line each, and refuses until there are none; then it fits each `job.md`, records the hash of the files, the models and the policy as what may start, and prints the screen, which ends with `To start: super-code packets start <N>   # hash <h>`. A model or the policy changed after the screen shows on the next one, with a new hash. With `confirm: person` in the table, `ready` records nothing; its screen ends with the choice and `To confirm: super-code packets confirm <N> --said "Build it" --hash <h>`. `packets confirm` takes that hash and, as `--said`, the label of the option the person chose; it refuses every label but "Build it", and says what the option chosen asks of the lead. An agent could still pass that label itself, as it could pass any words before; the record holds the label it was given.

**Check.** The packet comes from `SUPER_CODE_PACKET` or `--packet DIR`. `check run` runs the checks that have a command, in the tree under test, with `sh -c`, and prints `M2 fail: exit 101 (expected 0)` and the last 30 lines of output for each failure. `check pass` refuses a check that has a command, and evidence that names no place. `check fail` takes only a negotiable, `check block` only a must. `check done` runs every command again and accepts the job only when every must passes and every negotiable has a result.

`packets start` runs the confirmed packets in detached CLI sessions and returns a JSON line per packet with its run and worktree. If startup fails partway, fix the cause and repeat `packets start`. Already started packets retain their trees. A paused packet resumes in place. Work that passed its final checks stays closed. `packets wait` tells the lead whether to repeat the command after an unfinished attempt. `packets show` displays the recorded setup.

`packets merge` reports any files excluded by the configured new-file rules. `packets verify` reports the commit, outcomes and any unresolved shortfalls. See [Git and delivery](#git-and-delivery) for the final choices.

### Runs and decisions

For a new agent choose `--purpose` or `--tier`. Use `--summary` when delegating to keep only the launch, session, error and result events in the caller's context. The full trace remains available through `super-code show <RUN> --events`. `--skills a,b` replaces the route's skills up to `skills_max`. `--label` is one line of up to 40 characters. `--vendor`, `--model` and `--effort` override individual fields and the record keeps their configured values. `--timeout SECONDS` bounds a run. `--allow-inexact` records the reason for accepting an otherwise unsupported combination.

Skills come from `super-skills call ingest`. Cleanup inspections receive the assigned rules inline. Ordinary sessions receive a short list of `SKILL.md` paths in `<cwd>/.super-skills/`. A resumed worker keeps its original assignments. Schema-only decisions can receive inline instructions without file access.

**Decision.** The text comes from `--prompt` or stdin, the schema from `--format` or `--format-file FILE`.

```
$ super-code decision --label 'did the checks pass?' --prompt 'The run printed "73 passed; 0 failed". Did the checks pass?' \
    --format '{"type":"object","properties":{"verdict":{"enum":["pass","fail"]},"reason":{"type":"string"}},"required":["verdict","reason"],"additionalProperties":false}'
{"verdict":"pass","reason":"73 tests passed and none failed."}
```

stdout is that one line and nothing else; the events go to the store only. An answer that does not fit goes back to the same vendor session with the reason, at most `--retries` times (2 unless given), and each attempt is a recorded run. With no fitting answer, stdout is empty, stderr has one line and the exit status is 1. A `--format` that is not a JSON Schema is refused before any vendor starts. The agent works in an empty temporary directory, without tools where the vendor can turn them off (Claude Code: no tools; Codex: a shell that can only read; the others: their usual tools).

A named config is a YAML mapping from a purpose to its route.

```yaml
# .super-code/config-example.yaml
review:
  vendor: codex
  model: gpt-6.2-sol
  effort: medium
  skills: [test-tdd]
```

Use `super-code config list` to see project configs and `super-code config check` to validate them. A purpose uses lowercase words joined with hyphens. Available vendor IDs are `claude`, `codex`, `agy`, `cursor` and `copilot`. Configs can be committed. Keep `database.yaml`, transcripts, prompts and the local database private.

### Recorded events and storage

**The stream** of `run` (stdout, one JSON object per line):

| `type` | fields |
| --- | --- |
| `started` | `run`, `purpose`, `label`, `config`, `config_file`, `vendor`, `model`, `effort`, `overridden`, `skills`, `skills_version`, `cwd`, `command` (the vendor's command line, prompt left out), `resumed_from`, `inexact`, `prompt_fit` (what was done to the prompt) |
| `session` | `session_id`, `model` (as the vendor reports it) |
| `text` | `text` (one whole assistant message) |
| `tool_call` | `id`, `name`, `input` |
| `tool_result` | `id`, `output`, `is_error` |
| `error` | `message` |
| `result` | `run`, `status` (`completed`, `failed`, `killed`), `exit_code`, `session_id`, `model`, `final_message`, `usage`, `cost_usd`, `duration_ms`, optional `interruption` (see [reason codes](docs/master.md#interruption-reasons)) |

`usage` holds `input_tokens` (cached tokens left out), `output_tokens`, `cache_read_tokens`, `cache_write_tokens` and `reasoning_tokens` (part of `output_tokens`); `null` means the vendor did not say.

**Exit status:** 0 when the run completed or the decision was given; 1 when it failed, was killed or was refused; 2 for a wrong command line; 3 for a halt. Errors and warnings are on stderr, one line each.

**The store** is `.super-code/runs.db`, a SQLite file, unless a Postgres database URL is set: then it is that database, and only that. The URL is the first of `--database-url`, `SUPER_CODE_DATABASE_URL`, and `.super-code/database.yaml`, which `super-code init --database-url URL` writes readable by you alone; a URL wins over `--store`. A URL that is set and cannot be reached is the halt `store-unreachable`, never a reason to use the file, so a project's records are never split between two stores without anyone knowing. The folder's own `.gitignore` keeps everything but the configs and the policy out of Git. `--store DIR` or `SUPER_CODE_STORE` moves the SQLite file; a file made by an older `super-code` keeps its runs and gains what is new when it is first opened. A project that moves to a database leaves its earlier runs in the file, and `init` says so: nothing copies them over.

Use PostgreSQL 14 or later. Connect locally, remotely, over a Unix socket (`postgres://user@%2Fvar%2Frun%2Fpostgresql/database`), or hosted with TLS (`?sslmode=require` encrypts, as `psql` does; `verify-ca` and `verify-full` check the certificate against the public authorities or `sslrootcert=FILE`; `sslcert` and `sslkey` give a client certificate). The tables go in the connection's schema, `public` unless `?options=-csearch_path%3Dname` names another, which is made when it is missing. Messages name the database without its password. Every run `super-code` starts is given `SUPER_CODE_PROJECT` and either `SUPER_CODE_STORE` or `SUPER_CODE_DATABASE_URL`, so it records where its parent does; an agent's shell can therefore read the URL. Each `super-code` process holds one connection while it works, because a run commits each event as it arrives and looks for a halt every second: about one per agent at work, plus one for each orchestrator and for `watch`, so twenty agents need about 25, and a central database fed by several harnesses needs that many for each. Short-lived connections would not lower this (a run is never idle for long) and would pay a TLS handshake per event; one connection per job tree would need a process to share it, which super-code does not have. So for a hosted database, use the provider's pooled endpoint: a transaction-mode pooler that keeps prepared statements (PgBouncer 1.21 or newer with `max_prepared_statements` set, or the pooler a hosted provider gives), since super-code's client prepares each statement. A pooler has not yet been tried with super-code.

**One database for every project.** Many projects can record into one central database. A project is one clone: its id, made the first time it records, is kept in its `database.yaml`, every row carries it, and run and job numbers count per project, so two clones never share a number. The `project` table names each one by `repo`, the repository as the world knows it, and `host`, the machine; both are refreshed whenever `super-code` starts there, so a renamed repository takes its old rows with it. `repo` is `git config super-code.repo` when set, else the path of the `origin` remote with no host, user or token (`https://x:token@github.com/acme/widget.git` is `acme/widget`), else the project folder's name. The view `runs` is every run with its `repo` and `host`:

```sql
-- the runs of one repository this week
SELECT host, id, purpose, model, status, started_at FROM runs
WHERE repo = 'acme/widget' AND started_at > now() - interval '7 days' ORDER BY started_at;
-- tokens and spend by repository
SELECT repo, count(*) AS runs, sum(tokens_input + tokens_output) AS tokens, sum(cost_usd) AS usd
FROM runs GROUP BY repo ORDER BY usd DESC NULLS LAST;
```

Each decision is recorded by the program as it is made: the pattern and the step of `## Choose` that settled it, the policy and table each job ran by (by hash, the text kept in `policy`), each step-up with its round, the rung of the ladder it named and the agent that took it, which agent's work each check judged, where each agent's skills came from, and its role. `packet_outcome` has one row for each packet. These three queries show which decisions pay off:

```sql
-- which pattern, by which step, passes first time, and at what cost
SELECT pattern, step, adds, count(*) AS packets, avg(first_pass::int) AS first_pass,
       avg(rounds) AS rounds, sum(cost_usd) AS usd, avg(wall_ms) / 60000 AS minutes
FROM packet_outcome GROUP BY pattern, step, adds ORDER BY packets DESC;
-- whether a step-up was taken, and how the packet ended after it
SELECT step_ups_taken > 0 AS taken, status, count(*) AS packets, avg(rounds) AS rounds
FROM packet_outcome WHERE step_ups > 0 GROUP BY 1, status ORDER BY 1, status;
-- agents by where their skills came from and by role: how often a check after them failed
SELECT r.skills_from, r.role, count(*) AS agents, sum(r.cost_usd) AS usd,
       avg((SELECT avg((c.result <> 'pass')::int) FROM check_record c
            WHERE c.project = r.project AND c.after_run = r.id)) AS failed_after
FROM runs r WHERE r.purpose <> 'code-orchestration' AND r.step IS NULL
GROUP BY r.skills_from, r.role ORDER BY agents DESC;
```

The SQLite file has the same `project` table, with its one row.
