# Delegation and prompt policy audit

Evidence reviewed 12 December 2026. Routing and recovery updated 18 December 2026. The [runtime policy](../src/config/policy.md) tells an orchestrator how to act. This audit explains the decisions, what the CLI enforces and what still depends on the agent. The [earlier delegation research](policy-research.md) and [prompt experiments](prompt-research.md) remain available for comparison.

## Use Codex and Antigravity with limited Claude credits

From the project root, check both installations and prepare the project.

```sh
super-code vendors codex
super-code vendors agy
super-code init --profile codex-agy
super-code config check
```

This installs the [Codex and Antigravity profile](../src/config/codex-agy.yaml) as the default in a new project. If an existing default differs, init preserves it and selects a named profile locally. Start from a Codex lead with `super-code start --vendor codex '<request>'`. Starting from a Claude session still consumes that session's credits.

Bare `init` on a fresh project uses the [three-provider default](../src/config/default.yaml). Use `init --codex`, `init --agy` or `init --claude` for [one provider](../src/config/providers) on every route.

**Check the routes on the ready screen.** A named config inherits missing purposes from the project's default, then from built-in defaults. The Codex and Antigravity profile specifies every shipped purpose, including the two prompt decisions, the commit decision, cleanup and an explicit challenger. No configured route requires Claude. A [contract test](../tests/contract/configs.rs) detects a future purpose that would reintroduce a fallback. Explicit overrides, a different lead or local edits can still change the provider. A catalog entry alone does not establish authentication, balance or entitlement.

## How to choose a model

These are starting points by task. The [Claude profile](../src/config/providers/claude.yaml) uses Claude aliases. The [two-provider profile](../src/config/codex-agy.yaml) uses model IDs. Each cell gives the model and effort.

| Purpose | Work assigned | Claude | Codex and Antigravity |
| --- | --- | --- | --- |
| `code-lead` | Interpret the request and coordinate delivery in the current session | opus high | gpt-6.2-sol high |
| `code-orchestration` | Plan one packet, delegate work and judge evidence | opus medium | gpt-6.2-sol medium |
| `code-clean-orchestration` | Review the validated result in a fresh context | opus medium | gemini-4-neon medium |
| `tier-small` | Extract facts, classify or repeat one checked transformation | haiku medium | gpt-6-luna high |
| `tier-standard` | Build a bounded feature, fix or test with known acceptance criteria | sonnet medium | gemini-4-hydrogen medium |
| `tier-strong` | Diagnose subtle failures across files or choose among competing designs | opus medium | gemini-4-neon high |
| `tier-frontier` | Resolve difficult cross-service defects or large, coupled migrations | fable high | gpt-6.3-astra medium |
| `tier-challenger` | Independently challenge a costly decision or result | opus high | gemini-4-carbon high |
| `system-1` | Classify a prompt or answer a bounded JSON question | haiku high | gpt-6-luna high |
| `prompt-improve` | Correct major prompt defects without changing requirements | sonnet medium | gpt-6.2-sol medium |
| `git-commit` | Propose a subject under the configured commit skill | haiku medium | gpt-6-luna high |

The lead row supplies skills and context for the initial prompt. It cannot change the model of a running interactive session. Choose by the cost of **an independently verified result**, including retries and review.

### Why these routes

- **The coordinator needs judgment.** On Anthropic's defect search spanning more than one context, Opus 5.5 directing Sonnet 5.5 workers achieved a similar score at roughly a third less cost than a separate default-effort Opus session per part. Switching the coordinator to Fable 5.2 raised cost by 19% for a similar score. That experiment supports trying a capable coordinator with cheaper workers on separable work. It supplies no universal saving for coding or other vendors. [Anthropic's cost and intelligence measurements](https://platform.claude.com/docs/en/about-claude/models/optimizing-for-cost-and-intelligence).
- **Effort depends on the model.** Anthropic suggests medium for routine Haiku 5.5 work, high for strict instructions, medium for well-specified Sonnet 5.5 tool work, medium as the Opus 5.5 default and high as the Fable 5.2 starting point. These are API recommendations. Super Code passes an explicit effort to Claude Code and uses the returned model where available. [Anthropic's effort guide](https://platform.claude.com/docs/en/build-with-claude/effort).
- **Codex handles both ends of the workload.** OpenAI recommends Luna for focused repeatable jobs, Sol for everyday coding and planning from several sources, and Astra for demanding end-to-end problems. Those strengths inform the assignments. Luna high for small schema-bound decisions and Astra medium before escalation are local tradeoffs. [OpenAI's model guide](https://learn.chatgpt.com/docs/models).
- **Antigravity handles routine implementation and independent review.** Google lists Hydrogen for everyday maintenance, Neon and Carbon for deep reasoning. A fresh Neon session directs cleanup. Carbon gives an Astra plan a second perspective. This specific pairing has no demonstrated error-rate advantage here. Google's built-in Orchestrator has separate planner and executor settings and no standalone `--effort`. Use individual models so each Super Code run has one attributable effort. [Google's model and effort guide](https://antigravity.google/docs/models/).

Use `super-code vendors <vendor>` on the installed account. The CLI accepts low, medium, high, xhigh and max only where supported. A Codex catalog can also report levels beyond these. For Antigravity, the current Hydrogen and Neon ranges end at xhigh and Carbon ends at high. An effort suffix on an Antigravity ID must match the configured effort. When choosing a higher effort on a later attempt, use the base ID. Do not use `--allow-inexact` to conceal an incompatible combination.

## Which agent does what

| Situation | Routing decision | Evidence and limits |
| --- | --- | --- |
| One coherent bug or feature | Use one worker with a measurable result. | [Anthropic's workflow guidance](https://www.anthropic.com/research/building-effective-agents) starts with the simplest arrangement that works. |
| Many independent changes | Split by file ownership and check, then combine and retest. | [Anthropic's multi-agent research system](https://www.anthropic.com/research/multi-agent-research-system) benefited from broad searches. It also consumed substantially more tokens and exposed problems with shared context. Five concurrent workers is a project ceiling. |
| Broad reading before a narrow fix | Ask a reader for evidence and paths. Give the writer just the relevant material. | The [delegation guidance](https://www.anthropic.com/research/multi-agent-research-system) emphasizes boundaries, sources, output and responsibility. One reader per independent question is a local strategy. |
| Long-running changes | Work incrementally. Preserve checks, failed attempts and the next unresolved item in the handoff. | [Anthropic's long-running agent experiments](https://www.anthropic.com/research/effective-harnesses-for-long-running-agents) describe progress records and clean checkpoints. Super Code retains control of Git. |
| Incomplete mechanical coverage | Give a fresh critic the requirements and actual diff. Consider a challenger for a costly error. | [Anthropic's evaluation guidance](https://www.anthropic.com/research/demystifying-evals-for-ai-agents) distinguishes outcome evidence from an agent's report. Review independence and the challenger threshold are project decisions. |

For example, a new CSV download with a known input and output can go to a standard worker. If downloads intermittently lose rows across service boundaries, give a strong worker the reproduction and affected paths. A change to a shared serialization format needs an independent compatibility review. Splitting those edits across simultaneous writers makes sense only once ownership and checks are disjoint.

A failed must on changed work triggers a recorded escalation. First resume once with the failure. Then try a fresh worker one supported effort higher, move up a tier, and finally compare two isolated frontier candidates if budget allows. Skip unavailable levels. The [default limits](../src/config/orchestration.yaml) block at five consecutive failed rounds on one must or ten failed rounds overall. An unchanged repeat earns no extra attempt. The exact ladder and caps are project choices. The CLI counts failures and enforces limits. The orchestrator chooses the next run. `on_block: packet` leaves sibling packets active. `on_block: request` stops the job.

## What happens to each prompt

1. Resolve the active profile and receiving vendor, model, effort and attended state. Use the [prompt notes](../src/config/prompt.yaml) to combine common checks, family guidance, vendor defaults, model overrides and effort rules. A model's family can follow it across CLIs. An unknown vendor uses the default checks without fixed text.
2. Check the incoming request, packet briefs and delegated prompts, including follow-ups. The `system-1` decision sees the prompt as data and returns known check IDs. Super Code derives the rewrite decision from each ID's configured severity. A contradictory yes/no field cannot force or suppress rewriting. The dedicated decision calls do not recursively check themselves. The internal classification, planning and rewrite calls allow three minutes per attempt to keep a stalled vendor from blocking a job indefinitely. If a custom notes file has no major checks, the CLI skips the classifier.
3. Only a major finding triggers `prompt-improve`. Missing outcome, vague edit scope, unclear read-only mode, ambiguous acceptance evidence and off-channel delegation are examples. Minor wording issues can accompany an existing rewrite. Advice alone never triggers one. A correction must preserve permissions, prohibited actions, scope, commands, paths, numbers and budgets. If information is missing, report it as unresolved.
4. The [rewrite guard](../src/commands/fit/guard.rs) checks concrete tokens, protected instructions, added permission or publication language, growth and duplicate fixed instructions. A rejected rewrite keeps the original. Structured output and text checks cannot prove semantic equivalence. Keep the original requirements and runnable checks authoritative. A failed packet fit halts preparation. A recognized provider limit pauses preparation until the lead retries `packets ready`. If the configured classifier or improver fails during delegation, the worker does not start. The caller receives the error and can retry. Initial requests preserve the original with a warning. Inspect the recorded prompt decision when a model or check was unavailable.
5. Add receiver-specific reminders for unattended work. Read-only reviews remain read-only. A worker can make small reversible assumptions inside its scope. It must report any missing authority. The lead can ask a focused question when a user choice is genuinely required. `agent-prompt-validation` is the standard lead skill. Add `design-grill-me` explicitly for an interview when that interaction is wanted.

The shared brief format follows [OpenAI's Codex prompting guidance](https://learn.chatgpt.com/docs/prompting), [Google's file and verification guidance](https://antigravity.google/docs/learn/prompting/) and [Anthropic's prompt guidance](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices). The two-model check and rewrite process is a local design. No vendor requires this extra call or guarantees that it improves results.

A useful worker brief is short and concrete.

> Add CSV export to `src/export.rs` and its integration test. Leave the database and public JSON format unchanged. Use the existing fixture. Run `cargo test --test export` and verify that the row count and headers match the fixture. Return the changed paths, test outcome and any remaining uncertainty.

The assigned skills come from the resolved purpose or an explicit replacement list. The default caller limit is three. Give a kit at most one companion. Assign cleanup skills to the worker doing the corresponding work. A skill assignment records what the agent received. Evidence of reading a skill, when available, is a separate fact.

## How the CLIs cooperate

Each worker starts with `super-code run`. A small JSON decision uses `super-code decision`. The installed provider CLI executes each request. A Codex coordinator can select an Antigravity tier. An Antigravity coordinator can select a Codex tier. A Claude session can use either through the same interface. A different provider starts a new context, so pass the relevant paths, failed check and next action explicitly.

| Provider | Super Code uses | Session and native delegation limits |
| --- | --- | --- |
| Codex | `codex exec --json`, `--output-schema` for decisions | [Non-interactive mode](https://learn.chatgpt.com/docs/non-interactive-mode) supports resuming a thread. [Agent configuration](https://learn.chatgpt.com/docs/agent-configuration/subagents) documents `agents.enabled=false`, passed on each run. |
| Antigravity | `agy --print --output-format stream-json`, `--json-schema` for decisions | [Headless mode](https://antigravity.google/docs/cli/headless/) documents `--conversation`, terminal `structured_output`, tool errors and child conversation records. Version 1.5.30 exposes no dedicated native subagent disable switch. Detect reported activity and inspect it. |
| Claude Code | `claude -p --output-format stream-json --verbose`, `--json-schema` for decisions | The [Claude Code CLI reference](https://code.claude.com/docs/en/cli-reference) documents `--resume`, `--disallowedTools` and tool restrictions. The adapter targets both `Agent` and the earlier `Task` name. |

A provider's schema is an aid. Super Code validates the answer locally against the original schema, even when a provider rejects a keyword. For example, Codex receives a copy without `uniqueItems`. Decisions run in a scratch directory with provider-specific restrictions. Antigravity adds a sandbox and [per-call deny rules](https://antigravity.google/docs/permissions/) for file, command, URL and MCP access.

Ordinary coding workers have broad host permissions. Worktrees isolate files for merging. **An agent can still access the host.** Use trusted project commands. The CLI checks for reported native subagent tools in all job runs. The build report covers packets. The cleanup report adds warnings for other stages, including prompt checks and reviews. A clean report cannot prove that a command never launched another process.

### Communicate without losing context

The [master guide](master.md#send-a-message) describes how code-leads and workers on different vendors find each other and reply. A code-lead under `/super-master` runs as a recorded agent with a numeric address. A lead under `/super-code` occupies the interactive session.

- Run `super-code sessions <JOB>` to find the run, parent, state, vendor and provider session when available. A provider ID may not arrive until the stream starts. The local run number is the address for Super Code.
- Run `super-code message <RUN> "<specific correction>"` for an active worker. Recorded agents can address their own descendants in the same job. The worker checks `super-code inbox` before starting, after a long command and before returning.
- To inspect a worker's unread messages without acknowledging them use `super-code inbox --peek <RUN>`. Add `--all` to include read messages. Verify the change from evidence. A read receipt only proves retrieval.
- Inspect the record with `super-code show <RUN> --json` or its events with `--events`. Continue a completed session using `super-code run --resume <RUN> "<follow-up>"` while its work is still eligible. Add `--fresh` with a concise handoff if the vendor can no longer resume it.
- A capacity limit preserves the attempt for an explicit retry after the quota resets. Context exhaustion starts a new session on retry. Inspect the earlier run and its checkout. Follow the [stage recovery commands](../README.md#recover-interrupted-work) to avoid repeating completed work.
- Use `super-code master stop <M>` for a resumable hold across managed jobs. Use `super-code packets stop <JOB>` to end an individual job permanently. The shared inbox does not interrupt model generation or a running shell command.

Some vendor-specific transports support additional turns, such as [Antigravity's streamed input](https://antigravity.google/docs/cli/headless/) and [Claude's background sessions](https://code.claude.com/docs/en/cli-reference). Those transports differ across products. Super Code uses the same cooperative protocol for all three providers.

## Checks from intake through delivery

| Stage in `super-code watch` | What to verify |
| --- | --- |
| Brief | Preserve user scope, select a complete profile and record the brief. |
| Plan | Split independent features into packets. Keep coupled changes under one orchestrator and give each packet a clear owner. |
| Prepare | Check the validation files and routes, including challenger and enabled commit skills. Bind the launch to the brief, packet files, setup, rules and policy. Use automatic build unless the project sets `confirm: person`. |
| Build | Record the pattern, tier and reason. Use an isolated worktree per concurrent writer. Check each outcome against the original requirement. |
| Merge | Combine the selected work on one job branch. Resolve conflicts before declaring success. |
| Verify | Repeat command checks on the combined tree. Separate observations from program results. Inspect native-tool warnings on packet workers and orchestrators. The configured `git-commit` skill advises the subject. Legacy configs without an enabled skill get a local subject. |
| Review | Use the validated commit as the reference. Keep changes only when the cleanup checks pass. Record each concern's outcome, including anything left undone. |
| Deliver | Ask once for the final action unless the user has already chosen it. The CLI performs Git actions and records the result. |

Run `super-code packets ready <JOB>` again after changes. The CLI reuses a fitted brief only while the source, fitted text, receiver, checker, improver, notes and profile still match. A worker tier change updates the screen without a redundant prompt decision.

For delivery use `super-code packets finish <JOB>` with `keep`, `pr`, `pr-merge` or `merge`. Keep retains the result branch. A pull request needs a remote and credentials. Cleanup must preserve unpublished work and unrelated branches. User authorization for a local merge does not imply permission to publish.

## Verification and remaining uncertainty

The audit checked Codex 0.177.3, Claude Code 2.1.341 and Antigravity 1.5.27, then rechecked the Antigravity help and catalog at 1.5.30. The mixed profile's model and effort pairs were available in the local catalogs. Isolated Antigravity CLI probes verified a schema-constrained decision, a Hydrogen medium standard worker and a Neon medium cleanup coordinator. Each reader retrieved the expected content from a temporary marker file. These checks establish routing and parsing only. They provide no estimate of application-level quality or comparative cost. Claude was checked through documentation, local CLI help and recorded fixtures without consuming Claude credits.

### Disposable application trial

A real run on 12 December 2026 started in an empty directory. A Codex orchestrator delegated the Python word counter and its CLI tests to Antigravity Hydrogen. The orchestrator and its worker each read a message during execution. Antigravity Neon coordinated review, using Codex for the worker prompt checks. The CLI recorded a vendor session ID on all 13 runs, nine Codex and four Antigravity. The commit decision returned `Count words from standard input`.

The parent can use `run --summary` to receive the session and result without reading all of a worker's intermediate tool output. Full tool evidence remains available through `show --events`. This reduces the size of the handoff. Token savings depend on the parent CLI and were not measured.

The review tried to consolidate seven named tests into one table-driven test. The coverage check rejected the edit, recorded the shortfall and kept the original seven. The independent review passed. After local delivery, the project had just `main`, its primary checkout and two tracked Python files. All seven tests passed again and `déjà vu 世界` produced `3`. This is one functional trial, with the lead's brief and validation supplied by the operator. It does not measure relative model quality. Pull-request scenarios used a local bare Git remote and a simulated `gh`, without publishing the sample.

The [offline walkthrough test](../tests/integration/walkthrough.rs) exercises the process on every test run. It uses scripted CLI responses to build and execute a shell word counter in a fresh Git project and verifies the session hierarchy, message acknowledgement, tool routing, commit subject and cleanup.

Use `super-code watch --demo` to walk through a shorter illustrative run with no vendor calls. The example data is synthetic and does not include private run logs.

The [vendor contracts](../tests/contract/vendors.rs), [failure contracts](../tests/contract/vendor_failures.rs), [decision contracts](../tests/contract/decision.rs), [prompt rules](../tests/contract/notes.rs) and [packet integration tests](../tests/integration/policy.rs) cover invalid effort, structured answers, native delegation, stale fits, skill preflight and packet-only blocking. See [reliability checks](reliability.md) for the failure cases and the full test command. Re-run after changing profiles or upgrading a CLI.

```sh
cargo test --test contract
cargo test --test integration
cargo test --test fitness
```

For a local comparison, replay the same independent tasks on clean snapshots. Hold the brief, checks and time budget fixed. Record the actual model, effort, first-pass rate, attempts, elapsed time, cost where reported, verified outcome and any new defect. Include failed and abandoned runs. Compare multiple trials by task class before changing default effort. A missing price is unknown. The best threshold for escalating a difficult job remains a local measurement.
