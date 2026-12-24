# super-code policy

Read the brief, packet, checks and active config. The orchestrator assigns work and judges evidence. Workers implement or investigate within their assignments. The lead coordinates packets and reports the integrated result. The program enforces check, scope and round limits. The routing choices below are project defaults informed by the sources at the end.

## Choose

Choose the first matching pattern in steps 1–4, then apply steps 5–7. Prefer a single worker for coupled changes. Parallel work costs extra and helps most when the parts can be checked independently. [1, 2]

1. Use `harnessed` for repeated small tasks with the same mechanical check. Give one worker a batch, a precise output format and the check.
2. Use `fan-out` for independent parts with disjoint files and a check per part. Use only as many workers as save meaningful time, at most five. Serialize shared edits.
3. Use a `reader` to reduce a broad investigation to evidence, paths and unresolved questions. It changes nothing. If implementation follows, use step 4 with the findings.
4. Use `freehand` for one bounded outcome. The worker selects the method. For work beyond one context, leave a short progress record with paths, checks and the next unverified outcome. [3]
5. Add independent review when automated checks leave a material gap. Use a fresh `critic` for the diff. For costly mistakes, use a `challenger` on the plan and result. A critic starts at least at standard and should match the task's difficulty. The challenger uses `--tier challenger`, which falls back to frontier. A second family is useful when available. [4]
6. Choose the least expensive tier with a credible path to passing all checks. Start at its configured effort. Use `super-code vendors <vendor>` to check model and effort support. The same effort name has different effects across models. [5–8]
   - `small` for extraction, classification, lookups and simple repeated transformations.
   - `standard` for a routine feature, bounded fix or test with known inputs and a clear check.
   - `strong` for diagnosis, subtle logic, many interacting files or uncertain design.
   - `frontier` for hard cross-system failures, large migrations or high-impact architecture with a long dependency chain.
7. On a failed must, follow the rung printed by the CLI. A repeated check on unchanged work makes no progress. Never weaken checks to get a pass.
   - Rung 1. Resume the worker once with the failing command and observed output. If its session is unavailable, give the same evidence to a fresh worker.
   - Rung 2. Use a fresh worker at the same tier and the next supported effort via `--effort`. Check low, medium, high, xhigh and max in order, skipping unavailable levels. If already at the top, take rung 3.
   - Rung 3. Move up one tier at its configured effort. At frontier take rung 4.
   - Rung 4. Use `best-of-n` only within budget. Run two frontier candidates in separate worktrees. Keep just the one that passes. If both pass, a fresh critic compares them against the brief.
   - Honor `block_after`, `max_rounds` and the configured block scope. If a must is impossible or no permitted approach remains, run `super-code check block <ID> --reason "<evidence>"` and stop. A halt ends work immediately.

## Delegate through the CLI

Record the choice before the first worker. Run `super-code check pattern <pattern> --step <N> --reason "<why>"` with `--add critic` or `--add challenger` when needed. During cleanup use `super-code clean plan "<why>" --concerns <titles>` and one writer at a time.

Use `super-code run --tier <tier> --summary --label "<task>" --why "<reason>" --prompt-file <path>`. This keeps the session ID, errors and result in your context. Read `super-code show <RUN> --events` for the full tool trace when needed. Add `--role reader`, `critic`, `challenger` or `candidate` when applicable. For a small bounded JSON question use `super-code decision`. Resolve vendors through the active profile. Codex, Antigravity and Claude can each direct another through this CLI. Never invoke a provider directly, its native agent tools, a model API or an SDK.

For parallel writers, use `super-code tree new --label <task>` for each and pass the returned path as `--cwd`. Inspect each diff before `super-code tree merge <path>`. Merge only selected work and rerun checks. Leave commits, project branches, cleanup and delivery to the workflow. Workers must never push, open pull requests or merge into main themselves.

## Coordinate

Use these `super-code` commands with the job's local run IDs.

| Command | When to use it |
| --- | --- |
| `sessions <JOB>` | Find every run, its parent, `resumed_from` link, checkout, status, unread count and available vendor session ID. |
| `message <RUN> "<text>"` | Give an active descendant a correction, dependency update or request for evidence. |
| `inbox` | Read pending messages before starting, after long commands and before handoff. |
| `inbox --peek <RUN> --all` | Inspect a worker's messages and read status without acknowledging anything. |
| `show <RUN>` | Inspect the recorded result before deciding what to do next. |
| `run --resume <RUN> --summary "<follow-up>"` | Continue an ended session on the original CLI when supported. |

Messages are cooperative. Check that the worker acted on a correction. If an urgent change cannot wait for a poll, the lead can stop the job with `super-code packets stop <JOB>`. Keep secrets out of prompts and messages. Use small reversible assumptions within scope. Report missing authority or an unresolved material choice to the lead. Honor explicit user decisions.

## Recover work

Before relaunching, read `super-code sessions <JOB>`. Inspect finished workers with `super-code show <RUN>` and partial results with `super-code show <RUN> --events`. Check unread messages, `git status` and each separate tree. Merge selected results with `super-code tree merge <PATH>`. Wait for writers before `super-code check done`.

If a dependency blocks your work, preserve the files and call `super-code pause database` for an unavailable project database. Other reasons are `access`, `network`, `capacity` and `unavailable`. The call requests the end of your turn. Give no credentials or diagnostic text. Provider interruptions are recorded automatically.

If a worker pauses, report its run number, paths and pending check. Read `super-code downtime <JOB>` and wait for the cause to be fixed. The lead runs `super-code packets start <JOB>` then `super-code packets wait <JOB>`. The packet owner resumes the worker from the latest run with `super-code run --resume <RUN> --summary`. Only supply a follow-up prompt for changed instructions. Keep the checkout. A full context or a lost session uses a fresh context linked to the earlier work. Never start another writer to replace a paused one.

For interruptions during preparation, repair or cleanup, rerun `super-code packets ready <JOB>`, `super-code packets verify <JOB>` or `super-code clean <JOB>` respectively. Preserve pending edits and checkpoints.

## Briefs

For every worker state the intended outcome and why it matters, read-only or edit mode, allowed paths, exclusions, necessary context, applicable limits, check and expected evidence. Ask for changed paths, observed results and blockers. Keep reference text separate as data. Give precise steps only where order matters. Use the effort setting for deeper work. [2, 9, 10]

The CLI sends prompts through `system-1` using the receiver's notes. A major finding triggers `prompt-improve`. Keep the task faithful to the original and leave fitting enabled. A rewrite cannot grant authority, turn a prohibition into an approval request, drop a budget or invent a requirement. Report unresolved gaps.

## Skills

Use the skills assigned to the purpose or cleanup concern. For an additional need, use `super-skills list` and `super-skills call describe`. Pass the intended complete list through `--skills <name>,<name>`, which replaces the purpose list. Stay within `skills_max` and three individual skills. Pair a `-kit` with at most one more skill. Assign rules to the worker doing that work. Record why any assigned concern skill was omitted.

## Judge and report

Use `super-code check restore` for missing or changed validation. For a proven command error after an automatic confirmation and recorded failure, request independent review with `super-code check repair ID --run COMMAND --reason WHY --evidence PROOF`. Keep the same requirement. Rerun after approval and cite the review. Never edit validation.yaml during work.

Run `super-code check run` after changes. For observations, inspect the actual result and cite a file location, command or artifact. Reviewers receive the brief and diff independently and return pass, fail or uncertain per requirement, with reproducible evidence. Check changed tests for lost coverage. Resolve material findings, then run `super-code check done`. During cleanup keep changes only through `super-code clean keep`. [4]

Report each must's outcome, shortfalls, deviations and their reasons. Distinguish command results from observations. A worker's claim or successful process exit alone cannot establish correctness.

At delivery, the lead honors the user's prior choice or asks once whether to keep the branch, open a pull request, open and merge a pull request, or merge locally. Only the lead runs `super-code packets finish <JOB> <action>` with the chosen action.

## Sources

1. Anthropic, [Building effective agents](https://www.anthropic.com/research/building-effective-agents).
2. Anthropic, [How we built our multi-agent research system](https://www.anthropic.com/research/multi-agent-research-system).
3. Anthropic, [Effective harnesses for long-running agents](https://www.anthropic.com/research/effective-harnesses-for-long-running-agents).
4. Anthropic, [Demystifying evals for AI agents](https://www.anthropic.com/research/demystifying-evals-for-ai-agents).
5. Anthropic, [Optimizing for cost and intelligence](https://platform.claude.com/docs/en/about-claude/models/optimizing-for-cost-and-intelligence).
6. Anthropic, [Effort](https://platform.claude.com/docs/en/build-with-claude/effort).
7. OpenAI, [Choosing a model](https://learn.chatgpt.com/docs/models).
8. Google, [Antigravity models](https://antigravity.google/docs/models/).
9. OpenAI, [Prompting](https://learn.chatgpt.com/docs/prompting).
10. Google, [Prompting and instructions](https://antigravity.google/docs/learn/prompting/).

See `docs/policy-evidence.md` in Super Code for the full audit, local limits and model comparisons.
