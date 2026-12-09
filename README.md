# super-code

super-code is a small CLI for running coding agents. An orchestrating agent calls `super-code`, and `super-code` calls the vendor's own agent CLI. Every call is recorded.

It replaces a much heavier harness. The aim is to decide as little as possible for the agent: say what the work is for, check the result, and keep a record.

## The process, end to end

One request, from `/super-code` to a result committed on your branch. The ground rules below say why each step is as it is; the number of the rule is given at each step.

```mermaid
sequenceDiagram
    autonumber
    actor P as You
    participant L as Lead
    participant C as super-code
    participant S as system-1
    participant O as Orchestrators
    participant W as Workers
    participant K as Clean-up orchestrator
    participant A as Clean-up agents
    participant G as Git

    P->>L: /super-code and your request
    L->>C: start
    C->>S: does the prompt fit the lead's model?
    S-->>C: reasons, and so yes or no
    C-->>L: fitted request, job folder, skills (rule 5)

    loop until both share one understanding (rule 6)
        L->>P: a question, with options
        P-->>L: the option you pick
    end
    L->>C: orchestrators (the brief)
    C->>S: how many features?
    S-->>C: one label for each orchestrator (rule 7)

    L->>C: packets new, then a job and a validation file for each
    L->>C: packets ready
    C-->>L: one screen and its hash: each job and its musts, the models of each tier, the policy's hash
    L->>P: every job, its musts, the models, the config file, and how to watch and stop the build
    L->>C: packets start, with no approval asked (rule 9)

    C->>G: snapshot of your tree, one worktree for each orchestrator (rule 12)
    C->>O: a run for each: fitted job, validation, the policy

    O->>C: check pattern: the pattern it chose by the policy, and why (rule 10)
    loop until check done accepts the job (rule 11)
        O->>C: run --tier, with the skills it chose (an agent)
        C->>W: the vendor's agent, in the worktree
        W-->>O: the work
        O->>C: check run
        C-->>O: each check's exit status, and the meter
    end
    alt every must passes, every negotiable has a result
        O->>C: check done
    else a must cannot be met
        C-->>L: the whole request stops, with the reason
        L->>P: what stopped it
    end

    L->>C: packets wait, merge, verify
    C->>G: merge every orchestrator's branch
    Note over C: Every command check is run again on the merged tree
    Note over C: A must that fails only there goes to one agent on that tree, then all are run again
    C->>G: the validated commit, on the job's branch (rule 12)

    C->>K: the diff, the concerns, the limits and the policy (rule 13)
    K->>C: clean plan: concerns, order, pattern, agents
    loop each concern in its plan
        K->>C: run agents on tiers
        C->>A: a recorded run
        A-->>K: work in the job's worktree
        K->>C: clean keep
        Note over C: Every must, the scope, the flags and the tests are checked
        alt all hold
            C->>G: a commit named by what changed
        else
            Note over C: The change is discarded, and why is told
        end
        K->>C: clean outcome: done, nothing, or not done and why
    end

    C->>G: push the job's branch
    C->>G: the job's commits onto the branch you started on (rule 12)
    C->>G: then the job's own worktrees and local branches are removed
    C-->>L: the report, everything not done first
    L->>P: the report, unchanged, and no question
```

- **You** speak only to the lead: the session where you typed `/super-code`.
- **super-code** is the only thing that starts an agent, runs a check, commits or pushes. Every arrow from it to an agent is a recorded run.
- **A halt** (rule 8) can end the process at any step: a fault of the workflow itself stops every run until you clear it.
- The process ends with the result committed on the branch you had checked out when the job started, and the job's branch pushed. Your own branch is never pushed. After your questions are answered you are asked nothing, unless a must cannot be met.

## Ground rules

### 1. Vendor agnostic

Every sub-agent is started the same way, whichever vendor runs it: one headless command-line call, with all permissions granted, that streams JSON.

- Five vendors are supported: Claude Code, Codex, Antigravity, Cursor and GitHub Copilot.
- An agent learns one command, `super-code`. It never learns a vendor's own flags.
- Every agent is a `super-code run`: Codex runs with its own sub-agent tools off (`-c agents.enabled=false`). Claude Code, Antigravity, Cursor and Copilot keep theirs; the policy asks for none.
- Each call names the model and the effort level. If a vendor cannot run the model or effort that was asked for, the call is refused. Nothing is changed silently.
- The output is the same stream of JSON events for every vendor.
- Every run is saved as it happens, to a SQLite file in the project or to a Postgres database, so a run that is killed still leaves a record.

Because runs have all permissions, start them only in a folder you are happy for an agent to change.

### 2. Every run says what it is for

Each run carries a purpose, such as `code-lead`. A run may also carry a very short label, so that several runs with the same purpose can be told apart. `super-code watch` shows every run under the job or the run that started it, by its label, else its purpose, with what it is (an orchestrator, a worker, a decision, the clean-up), the skills it was given and opened, and the tokens it spends as it goes. Its plain lines for agents put the purpose first.

### 3. A config file decides who does what

The orchestrating agent does not choose the model. It passes a purpose, and a config file says which vendor, model, effort level and skills that purpose gets.

- Config files live in `.super-code/` and are named `config-<name>.yaml`. The file name is the config's name.
- `config-default.yaml` always exists. `super-code` writes it if it is missing and never overwrites one that is there.
- You can add more configs, for example a cheaper one, and choose one by name when you start a run. A purpose that a named config leaves out is taken from the default config.
- Config files are meant to be committed. The store of runs, and a database URL kept in `.super-code/database.yaml`, never are.

The default config has these purposes:

| Purpose | What the agent does |
| --- | --- |
| `code-lead` | The lead: receives your request, agrees the brief with you, and writes each orchestrator's packet. `super-code start` uses it. |
| `code-orchestration` | One orchestrator for each feature: starts agents by the policy (rule 10), reads their work, records the checks. It never writes the work itself. |
| `code-clean-orchestration` | The clean-up orchestrator: plans the concerns by the policy, starts agents on tiers, and keeps their work only through `clean keep` (rule 13). It never writes the work. |
| `tier-small` | The tier for one small job: search, read, classify, extract (rule 10). |
| `tier-standard` | The tier for a well-specified change in known files, or a fan-out worker. |
| `tier-strong` | The tier for any job no other tier fits: the default. |
| `tier-frontier` | The tier for work of hours across many files, a ladder's last rungs, or a challenger when no `tier-challenger` is set. |
| `prompt-improve` | Rewrites a prompt that needs improving for its model (rule 5). |
| `system-1` | Answers quick decisions in a fixed format (rule 4). |

You can add purposes of your own. Any key in a config file is a purpose. One more is read when a config sets it: `tier-challenger`, a top model of another family for the policy's challenger (`run --tier challenger`); without it the challenger runs on `tier-frontier`.

### 4. Quick decisions in a fixed format

Sometimes an agent needs a small decision, not a piece of work: which of three options fits, whether a check passed, what kind of request this is. `super-code decision` takes some text and a JSON Schema and returns JSON that fits the schema, or fails. It never returns free text.

- The config's `system-1` purpose says which model answers. It should be a small, fast one.
- It works on any vendor, because `super-code` checks the answer against the schema itself and asks again if it does not fit.
- Each decision is recorded like any other run. Pass `--label` with a few words that say what the question is for (at most 40 characters), so that `super-code watch` can show it; a decision without one shows as an agent's own question with no purpose given.
- `super-code` asks its own decisions at fixed steps, and each says which step it is, in `super-code watch` and `super-code show`:

  | Step | Label | Row word |
  |---|---|---|
  | `/super-code`, before the lead reads the request | `does the request need rewriting?`, then `rewrite the request for <model>` | `fit request` |
  | `orchestrators`, after the brief | `how many orchestrators?` | `sizing` |
  | `packets ready`, for each orchestrator's job | `does o1 <its label> need rewriting?`, then `rewrite o1 <its label> for <model>` | `fit job` |
  | `run --fit-prompt improve` | `does the prompt need rewriting?`, then `rewrite the prompt for <model>` | `fit prompt` |
  | an agent's `super-code decision` | its `--label` | `question` |

  A label is cut with `…` to fit 40 characters; a retry keeps its words and adds `, retry 1`. Opened in `watch`, a decision has a `for` fact, a sentence on what it decides and what its answer is used for, and an `answer` fact with the answer once recorded.

### 5. Prompts are fitted to the model that receives them

Different models read a prompt in different ways. A prompt that suits one model can make another do worse.

- `.super-code/config-prompt.yaml` holds short prompt-writing notes for each model family, vendor, model and effort level: yes/no checks, a guide for the improver, and fixed texts. The lookup is fixed: the same vendor, model and effort always give the same notes. An effort's notes add to its model's, a model's to its vendor's, and a vendor's to its model family's (Claude, GPT, Gemini, other, told by the model id), so a GPT model gets the GPT lines whether Codex, Copilot or Cursor runs it, and a model the file does not name still gets its family's and vendor's notes. `super-code` writes the file when it is missing and never overwrites it.
- When you type `/super-code <prompt>`, your prompt is checked before the lead works on it. The `system-1` model reads the checks and your prompt and names the checks your prompt fails. If one of them is major, the answer is yes: the prompt needs improving. The yes or no is shown and recorded.
- Then an improver agent rewrites it and the lead receives the improved prompt. Otherwise your prompt goes through unchanged.
- The improver makes the goal, the evidence of done, the scope and the limits clear. It never changes your facts and never adds requirements: a rewrite that drops or adds a path, a command or a number is thrown away, and your prompt goes through as you wrote it.
- A vendor the file has no entry for gets only the checks that apply to every model, and nothing appended. A check that fails leaves your prompt unchanged, and says so.
- A sub-agent started with `super-code run` gets only the fixed texts that the notes name for its model, with no model call: its family's lines (for GPT and Gemini: no person answers, what done includes, the check; for GPT also what blocked it), and for every family last the way out: if the task cannot be done as given or a check is wrong, stop and report. `--fit-prompt improve` checks and rewrites its prompt as well.

### 6. The lead asks until the work is clear

The agent that receives your prompt is the lead. Before any work is planned, it must understand exactly what is wanted.

- It asks you questions, one decision at a time, until you both agree on the work or you say stop.
- You answer by picking an option, never by typing a sentence. The lead comes to you only for these questions and, later, for a stopped request (a must that cannot be met); each is a choice. The recommended option comes first and is marked, and one option is always your own words, for when none fits. Claude Code shows its question tool (AskUserQuestion), Antigravity its `ask_question` and Codex its `request_user_input` where the session offers it; a session without one ends its message with a short numbered list that one digit answers.
- It looks in the codebase first and asks only what the code cannot answer. Each question comes with its recommended answer.
- It ends with a short written brief: the goal, how to tell the work is done, what is in and out of scope, the limits, any assumptions, and the rough size of each part. Once your questions are answered the work goes ahead by itself: you are not asked to approve the brief, or later the build, because approving what you have just described is friction, and stopping the build is one command away. The brief is saved in the job's folder, `.super-code/jobs/<N>/brief.md`, beside your prompt, so later agents read that same text.
- If there is nothing to ask, it asks nothing and goes straight to the brief. If no person is there to answer, it asks nothing and writes its assumptions into the brief.

### 7. One orchestrator for each feature

Once the brief is written, the `system-1` model reads it and says how many orchestrators the job needs.

- Each orchestrator owns one feature. Features can be large, so orchestrators are few.
- Small features, or small pieces in different parts of the code, share one orchestrator. Very large pieces get one each.
- The answer is only a list of labels, one for each orchestrator, and there is always at least one. Each label is what `super-code watch` shows for that orchestrator.

`super-code orchestrators` also saves the list in the job folder as `orchestrators.txt`, so the next step reads the very list you were shown.

### 8. Fail fast and fail loud

A fault of the work and a fault of the workflow are treated differently. A failed test is a fault of the work: the agent fixes it or reports it. A skill that does not exist, or a step that cannot run, is a fault of the workflow: no agent should work on after it.

- On a fault of the workflow, `super-code` raises a **halt**. It prints one fixed line on stderr, `super-code HALT: <code>: <message>`, and exits with status 3.
- The halt is recorded in the store. While it is open, every command that starts work refuses with the same line, and every running run is stopped within about a second.
- A Postgres database that cannot be reached is a halt too, `store-unreachable`, but one that nothing records and nothing needs to clear: every command refuses with the reason until the database answers. A run that loses it tries again for ten seconds, then stops its agent; it leaves a note in `.super-code/`, and the first command that reaches the database again records why the run ended and raises the halt `store-lost` for a person to clear.
- A fault found before any agent of a job works is a refusal, not a halt: there is nothing to stop, so there should be nothing to clear. `super-code start` refuses a lead whose skills cannot be had, `packets ready` refuses a job whose orchestrators or tiers name one, and a run outside a job refuses too. Each says what to install or fix. The same fault met by a run of a job is a halt.
- An agent can raise a halt itself with `super-code halt raise`.
- Only a person clears it, at a terminal, by typing the halt's code back: `super-code halt clear`. An agent's shell has no terminal, so an agent cannot clear it.
- These guards, like the rule that only an orchestrator records its checks, stop mistakes, not a determined agent: one that fakes a terminal or edits the store can pass them. That is accepted; hardening super-code against its own agents would be the over-control it avoids.

### 9. Each orchestrator gets a job, a prompt and its validation

Before an orchestrator starts, the lead writes it a **packet**: a folder in the job folder with the orchestrator's job (`job.md`) and its validation (`validation.yaml`). `super-code` fits the job to the model that will receive it (`fitted.md`).

- **Validation says what correct output looks like**, never how to do the work. Each check is one fact, shown by a command where one can show it, or else by a concrete observation that a reader who did not do the work could confirm.
- Each check is a **must** or a **negotiable**. A must that fails is fixed; a must that cannot be met stops the work. A negotiable is tried; when it cannot be met, the reason is recorded and the work goes on.
- `super-code` refuses a validation file that breaks its rules: no must, no must with a command, a check written as a step ("Add ...") or as an opinion ("the code is clean"), a command that cannot fail, an observation that names no place to look.
- **You see it once, as the build starts.** `super-code` prints one screen with every orchestrator, its job and its musts with their commands, and a hash. It names the models of the orchestrators and of each tier, and the hash of the policy they work by. It ends by naming the config file that gives each model, saying whether this job created it, and asking you to check it; then it says the build starts now, and how to watch it (`super-code watch`) and stop it (`super-code packets stop <N>`). No approval is asked. The hash binds what starts to what the screen showed: a file, a model in the config or the policy changed after the screen needs a new screen before anything starts.
- **Approval can be turned back on.** With `confirm: person` in `.super-code/config-orchestration.yaml`, the screen ends instead with a choice: *Build it*, *Change something*, *Check the models first* or *Stop*, and nothing starts until you choose *Build it*. The default is `confirm: none`, and a table written before the setting existed has none.
- **Commands are run by `super-code`, not reported by an agent.** An agent saying the tests passed is not proof; an exit status is. Only the orchestrator records the other checks, with evidence that names a place.
- An orchestrator's job is done only when every must has passed and every negotiable has a result. A validation file changed after the screen showed it raises a halt.

### 10. The orchestrator works by the policy

How an orchestrator uses agents is in one file you edit: `.super-code/policy.md` (see Policy below). `super-code` puts it in every orchestrator's prompt.

- The orchestrator picks its pattern by the policy (freehand by default; fan-out, harnessed, best-of-n, a critic or a challenger for a reason the policy names) and records it with `super-code check pattern <pattern> [--add critic] --step <n> --reason "<why>"`, where n is the step of the policy's `## Choose` that settled it, checked against the policy as it is; a later pattern keeps the earlier one in its history. Only the orchestrator of the packet can record it.
- It starts each agent with `super-code run --tier <tier> [--effort <effort>] [--skills a,b] --label "<few words>" [--role critic|challenger|reader|candidate] [--why "<why>"] "<brief>"`. The config maps each tier to a vendor and model, so the policy never names one. super-code records where each run's skills came from (config, concern or the caller), and the role and the one-line why beside the run.
- `super-code` holds two limits on skills: a skill the library does not hold refuses the run, and `skills_max` in `config-orchestration.yaml` (3 unless set) caps the skills one agent is given.
- `super-code watch` shows `pattern <pattern>` after each orchestrator's name, and, opened, a `pattern` fact with its reason. The final report gives each orchestrator's pattern, the runs it started, and the policy's hash.
- A table written before the policy may still hold `questions`, `patterns`, `adds`, `step_up`, `roles` and `loop.step_up_after`; they are ignored, and `config check` says so in one line.

### 11. The loop is counted, and a must that cannot be met stops the request

Each orchestrator works in a loop: start agents, run the checks, give the failures back, until `super-code check done` accepts the job. `super-code` counts the loop; the agent does not.

- A **round** is a `check run` or `check done` with a failure, on work that changed since the last round. Asking again on unchanged work does not count, and what the check commands themselves write (a log, a cache) is not a change of the work.
- After the n-th failed round in a row of a must, `super-code` names rung n of the ladder in the policy (`## Choose`, step 7); each rung above the first is a step-up, recorded with its round and rung, and the packet's next new agent (not a resume) takes it. After 5 (`block_after`), one more than the ladder's rungs, it blocks the must itself. After 10 rounds with any failed must (`max_rounds`), it blocks the must that failed most.
- **An orchestrator that ends before `check done` gets one more.** A vendor that fails, or an agent that stops early, would otherwise lose the whole job. `packets wait` tells the lead to run `packets start` again; the second orchestrator works on in the first one's worktree. After two, the lead tells you, and nothing is committed.
- **A must that fails only on the merged tree goes to an agent.** Two orchestrators can each pass their own checks and still fail together. `packets verify` then starts one agent on the merged tree with each failing must and what it printed, commits its change on the job's branch, and runs every check again. As in the ladder, two tries run on `tier-strong` and later ones on `tier-frontier`, and the try that would reach `block_after` is not made (four tries by default). A commit that your repository's hooks refuse goes the same way. Only when that is used up does the job end with nothing committed: the message names what still fails, and says where the merged tree and each orchestrator's worktree are kept.
- **A blocked must stops the whole request**: every other orchestrator of the job is stopped within about a second, and the blocking one a minute later, so it can end with the reason. `packets wait` prints why, and the lead tells you. (`loop.on_block: packet` in the table stops only the blocking orchestrator instead.)
- Orchestrators are told to start other agents only with `super-code run`. Only Claude Code can be made to hold to it: its orchestrators run with `--disallowedTools Agent,Task`, and a real run showed the tool gone. Codex and Antigravity have no switch that works: Codex keeps its collaboration tools with `features.multi_agent` and `multi_agent_v2` off, and Antigravity has no option for it. On those vendors it rests on the instruction.
- Every `check` command ends with a meter: time, runs, tokens, cost and round so far.

### 12. Each orchestrator works in its own copy of your folder

No agent writes into your working tree.

- `packets start` takes a snapshot of your working tree, uncommitted and untracked files included, as a commit kept by the ref `refs/super-code/<N>/base`. It uses a temporary index, so your index and branch are untouched.
- A folder that is not a git repository is refused at `packets start`, with the advice to run `git init`: worktrees and the commit need git.
- Each orchestrator gets a git worktree from that snapshot, beside your repository in `<repo>-super-code/<N>/o<k>` on the branch `super-code/<N>/o<k>`. They sit outside the repository so that tools which look upward for a project root do not take them for part of yours. `SUPER_CODE_TREES` moves them.
- A writer that works in parallel with another gets its own worktree (`super-code tree new`, then `tree merge`). `super-code run` refuses a second writer in one worktree of a packet.
- At the end, `packets merge` merges every finished orchestrator's branch into one tree, and `packets verify` runs every command check again on it. The report says which checks super-code ran and which rest on the orchestrator's word.
- **Once validation has passed, the work is committed.** When every must passes on the merged tree, `packets verify` itself commits the whole change as one commit on the job's branch `super-code/<N>/merged`, never on your branch. The validation was on the screen before the build started, so no yes is asked here. The message comes from recorded facts: the goal from the brief, then for each orchestrator how many musts a command proved and how many rest on its word, and each negotiable not met with its reason. Your repository's hooks run as usual. A hook that rewrites files has them added and the commit is tried once more; a hook that refuses is treated like a must that fails on the merged tree: an agent is given the hook's output (rule 11), and only when no agent ends the refusal does verify fail with that output, nothing committed, and the lead tells you. The commit's hash is printed and recorded, and the steps that follow carry on from it.
- **The result is committed onto your branch, with no question.** When the clean-up ends, `super-code` replays the job's commits (the validated commit and each clean-up commit) on the branch you had checked out at `packets start`, in a scratch worktree, and moves your branch to them. Your uncommitted work that was in the snapshot is yours, not the job's: it is not in these commits and stays uncommitted in your tree. Your branch is not pushed; merging into your default branch is a separate decision. Case by case:
  - *Nothing changed since the start*, or only uncommitted files the job did not touch: your branch fast-forwards, the job's files appear in your tree, and your uncommitted changes stay as they are.
  - *You committed since*: the job's commits go on top of yours. When they conflict, or a gating check fails on the combination, one `tier-strong` agent resolves it in the scratch worktree; its work is kept only with no conflict marker left and every gating check passing.
  - *Your branch had no commit yet* (a new repository): its first commit becomes the snapshot of the files you had at the start, and the job's commits go on top.
  - *You switched to another branch*: the branch you started on gets the commits; your tree, on the other branch, is not touched.
  - *Your uncommitted changes touch files the job changed*: they are set aside in a stash, tried on the result in a scratch worktree, and, when they fit, put back on top, uncommitted. When they do not fit, they are put back at once and nothing is applied.
  - *No branch was checked out, or it is gone, or the agent cannot resolve a conflict*: nothing of yours changes. The job's branch stands, committed and pushed where there is a remote, and the final message says it was not applied, why, and that `super-code clean <N>` tries again.
  - `apply: none` in `config-orchestration.yaml` keeps the old behaviour: the result stays on the job's branch.
- **A job that ends on your branch cleans up after itself.** Once the result is committed onto your branch, the job's worktrees, its local branches and its base ref are removed, since nothing in them is the only copy of the work; the report says what went, and the new files the merge left out as cache or build output go with them. The branch pushed to the remote stays. The report then names each of the job's commits by its hash on your branch, and no tree or branch that is gone. When the result is not on your branch (`apply: none`, or an apply that could not be done), or a run of the job still works, everything stays and the report says where it is. The last report is kept in the job's folder as `clean-report.md`, and `super-code clean <N>` shows it again.
- `packets remove` removes the job's worktrees and local branches when they stayed. It refuses while the job's branch is the only copy of its result (not committed onto your branch, not copied into your tree, not pushed), and says so; `--force` removes it anyway.

### 13. Validated work is cleaned up by one orchestrator, then pushed

When the validated commit exists, the orchestrators are finished, and `packets verify` goes straight on to the clean-up. No agent decides whether it runs. `super-code clean <N>` runs it alone, or resumes it after an interruption.

- The clean-up looks only at the job's change: the diff from the base to the validated commit.
- `super-code` starts one clean-up orchestrator (`code-clean-orchestration`) on the job's branch. It is given how to read the diff, the concerns, the limits and the policy. The concerns are `clean.concerns` in `config-orchestration.yaml`, each a title and a short goal: prune, ergonomics, architecture, tests, commenting, smells, and a last independent review. Add, drop or rewrite them there.
- By the policy, the orchestrator decides which concerns apply, their order, the pattern, and each agent's tier, effort and skills, and records that plan (`clean plan "<why>" --concerns <titles>`); each concern it leaves out ends as not applicable, with the plan as its reason. `watch` shows the plan and each concern's outcome.
- **An agent still at work when the clean-up orchestrator ends is stopped.** Nobody would read what it still wrote. `super-code` stops each such run as an interrupt would, so it ends its vendor and keeps its record, and the final message lists it under NOT DONE.
- **Only `super-code clean keep` commits.** It stages the change and holds it to every must and negotiable that passed, the job's files (a file outside them needs `--outside <path>`, listed in the commit message), the flags (`SMELL:`, `SAFETY:`, `WARNING:`, `HAZARD:` go only with the code they flag), the never-commit list, an opening comment of at most two lines on every code file the change touches, and, when tests are removed, the tests a must names and line coverage measured before and after (`clean.tests.coverage`). It commits, or discards the change and says why. Each commit is named by what changed, the first line of the message the orchestrator gave, so your `git log` reads as changes; the job and the concern are in the commit's body.
- **Every concern ends with an outcome** (`clean outcome`): done, nothing to do, or not done with a reason. A concern with none is not done, "no outcome recorded".
- The orchestrator has a time limit and a cap on the agents it starts (`clean.minutes`, `clean.max_runs`). The clean-up never undoes the validated commit, and never blocks the job.
- At the end, the job's branch is pushed to `origin` (or the only remote) as `super-code/<N>-<base>`, where `<base>` is 7 hex digits of the job's base commit so that two clones of one remote do not push the same name, never by force, with your hooks. With no remote, or a refused push, the report says so and the branch stays local; `super-code clean <N>` tries the push again. No pull request is opened.
- The report gives the plan, each kept or discarded change and why, each concern's outcome, the orchestrator's time and cost and the agents it started, the pushed branch and the commits on your branch. A cost reads `at least $0.14` when a run gave none, as a killed run or a vendor that reports no cost does not, and `cost not reported` when no run gave one. The lead shows it unchanged and asks nothing.
- **Everything not done comes first.** The final message opens with `NOT DONE: <n> thing(s) were left undone. Read these first.` and one line for each: a negotiable not met, a concern not done with its reason, a change discarded for a concern not done, a code file without an opening comment, a `SMELL:` label left in the code, a push or an apply that did not happen. When there is none, one line says so.

### Policy

`.super-code/policy.md` is the one place that says how work is orchestrated, for any vendor's models: the pattern a job gets and what is added to it, the tier an agent starts on, the ladder to climb when a must fails, how to brief each tier, which skills to give, and how to judge the work. It is walked from the top, and the orchestrator records the step it took. `super-code init` writes it from the built-in default, and leaves an edited one as it is unless given `--force`. It is committed with the configs.

- **What it rests on.** Each rule names its sources in a short marker, and the list at the end gives their titles and links: Anthropic's guidance and measurements, the documentation of the other vendors (OpenAI, Google, GitHub), and published studies of coding agents. Agents are told not to open a source unless two rules conflict on their task. [docs/policy-evidence.md](docs/policy-evidence.md) gives each rule's evidence in a line or two, on which models it was measured, its strength, and what no study settles.
- **Judgement is marked.** A rule no study settles carries [J]: the challenger for a costly or irreversible change, and briefs without steps for the `strong` tier. The cap of three atom-level skills for an agent (a molecule of the library, a skill named `-kit`, goes with at most one other) is the owner's rule.
- **It holds for any vendor.** The policy names tiers, never models. What differs by model family is said by the program, not by the orchestrator: `config-prompt.yaml` appends each family's lines to a sub-agent's prompt (rule 5), and the tier table beside the tiers in `config-default.yaml` says which model of each vendor fits each tier and the effort to start it at.
- A clean-up concern in `config-orchestration.yaml` may list the skills known to fit it, which the orchestrator gives instead of searching (the clean-up's prompt says that an `audit-` skill forbids edits, so it goes to an agent that only reports, and that report to the agent that fixes); `config check` checks those names against the library.
- Edit it in plain words to change how orchestrators work; the next `packets ready` shows its new hash.
- `super-code` checks what a program can: not empty, under 2,500 words, and every `` `super-code <command>` `` it names exists (`config check`, also run by `init`). A job does not start on a policy or a table that fails its check: `packets ready`, `packets start` and the clean-up raise the halt `policy-invalid` or `config-orchestration-invalid`.
- What `super-code` holds by program stays in `config-orchestration.yaml`: the loop limits, `skills_max`, `confirm`, `apply`, the clean-up and the never-commit list.

The clean-up's cost, measured on one small change (a `median` function and its tests, about 30 changed lines), against the single clean-up run super-code made before the clean-up orchestrator:

| Clean-up | Cost | Time |
| --- | --- | --- |
| One run, before the orchestrator (opus, medium) | $0.27 | 19s |
| Orchestrator, with the default policy (`strong` agents) | $0.93 | 88s |
| Orchestrator, with a policy that asks for `small` agents | $0.26 | 95s |

The feature orchestrator itself, on the same kind of job, cost $0.35 on its default (opus, medium) and $0.18 on sonnet at high, its model before; the tiers the policy picks decide the rest.

### Skills

A skill is a folder of Markdown rules, such as `test-tdd`. Skills come from [super-skills](https://github.com/coderaidershaun/super-skills). A config lists the skills for each purpose by name. When a run starts, `super-code` fetches those skills, with each skill that one of them links to, and tells the agent where to read the ones named. This works the same way for every vendor. While the run goes, it notes each skill file that a tool call of the agent names, so `show` and `watch` tell the skills given from the skills opened.

## What happens when a run starts

1. The caller passes a purpose and a prompt, and may name a config.
2. `super-code` reads the config and finds the vendor, model, effort level and skills for that purpose.
3. It checks them. A vendor it does not know or an effort the vendor cannot run stops the run before anything starts. A skill that does not exist refuses the run, whether a config names it or `--skills` does; when a config names it and the run is part of a job, that is a halt (rule 8).
4. It fetches the skills and adds a short note to the top of the prompt that says where they are.
5. It starts the vendor's CLI and streams the events.
6. It saves the run and its events to the store as they arrive, and the tokens of each model call where the vendor reports them as it goes.

The same purpose and the same config always give the same vendor call.

## Commands

Every command starts with `super-code`, and `--help` on each gives its flags. Few are for you; the rest are called by the `/super-code` lead, the orchestrators and super-code itself, and are listed so that you can read what they do.

**For you:**

```
super-code init [--database-url URL] [--vendor claude|codex|agy] [--force]   # make a project ready: store, configs, /super-code, AGENTS.md, check
super-code watch                             # a live tree of jobs and agents
super-code codebase                          # a tree outline of the repository; --with-context adds each file's purpose
super-code smells                            # every SMELL:, SAFETY:, WARNING: and HAZARD: comment, then the count
super-code halt clear [CODE]                 # clear a halt, after typing its code back
super-code show [RUN] [--json | --events | --raw]   # one run in full: its record, events or the vendor's own lines
super-code vendors [VENDOR]                  # installed, version, models, efforts: for choosing the config's models
```

**For agents and the pipeline:**

```
super-code start "<request>"                 # what /super-code runs: fit, job folder, skills
super-code orchestrators --brief-file FILE   # the lead: one label per orchestrator
super-code packets new <N> | ready <N> | show <N> [--all]   # the lead: packets of job N
super-code packets confirm <N> --hash <h> --said "Build it"   # only with confirm: person
super-code packets start <N> | wait <N> [--timeout S] | stop <N>
super-code packets merge <N> [--continue] | verify <N> [--config NAME] | remove <N> [--force]
super-code clean <N> [--config NAME]         # the clean-up and push, alone or resumed
super-code check list | run [ID...] | done                  # the orchestrator: its packet's checks
super-code check pass <ID> --evidence "<where, and what>"
super-code check fail <N-ID> --reason "<why>" | block <M-ID> --reason "<why>"
super-code tree new [--label L] | merge <PATH>              # the orchestrator: a worktree per writer
super-code run --purpose <purpose> [--config NAME] [--label "<few words>"] [--cwd DIR] "<prompt>"
super-code run ... --prompt-file FILE        # or pipe the prompt on stdin
super-code run --resume <RUN> "<prompt>"     # continue the vendor session of a recorded run
super-code decision --prompt "<text>" --format '<JSON Schema>' [--label WORDS] [--config NAME]
super-code watch --once                      # one line per run in progress
super-code config list | check
super-code halt show [--all] | raise <CODE> "<message>"
```

**The project.** Every command works in one project: the nearest folder that holds a `.super-code` folder, from where it is started up to the top of its git working tree; else that top; else the folder itself. So a command run from a subfolder finds the project's configs and store and makes none of its own, and a project nested inside a larger repository keeps its own `.super-code`. `SUPER_CODE_STORE` and `--store` still name the folder of the SQLite store, and an agent of `super-code run` still works where it was started unless `--cwd` says otherwise.

**Init.** Run `super-code init` once in a project; with `--database-url postgres://user:password@host:5432/database` it keeps the project's records in that database instead of the SQLite file (see The store below). It never asks. It writes the default config, the prompt notes and the orchestration table into `.super-code/`, writes the `/super-code` command for each vendor, writes the codebase map into `AGENTS.md`, and checks every config, skill names included. The map is a block between `<!-- super-code:codebase -->` and `<!-- /super-code:codebase -->` that tells every agent in the project to run `super-code codebase` (with `--only code`, `--only <language>`, `--with-context`, `--for-human`) and `super-code smells` before searching the tree by hand; its text comes from the commands' own help. `AGENTS.md` is made when missing; the block is replaced when it is there, and put on top otherwise, and the rest of the file is never touched. Codex, Antigravity, Cursor and Copilot read `AGENTS.md`; Claude Code reads `CLAUDE.md`, so `init` adds one line, `@AGENTS.md`, at the end of `CLAUDE.md` (making it when missing) unless a line already imports it, and changes nothing else there. A file that is there is left as it is, so it is safe to run again. It ends with the same check as `config check`. The models in the default config are super-code's considered defaults; edit `.super-code/config-default.yaml` to choose your own. After the lines for machines, `init` ends with a plain statement: the full path of the default config, whether this run created it, and that you should check its models; then where the records are: the file, or the database, its schema and that the connection works, with the repository the project records as. A folder that is not in a git repository gets a note, since a job needs one.

**Watch.** Run `super-code watch` anywhere in the project that runs the job: it shows the runs of that project only, and the footer of the view names the store, the file or the database without its password, and the repository. On a terminal the view is live and is read again every two seconds. The home screen lists every job, and every run that hangs under no job, newest first, with a `●` while it or a run below it is at work; an empty store says so and why. Enter opens a row: its facts on top, and every run below it as a tree. A run hangs under the run whose agent started it, else under its job: the orchestrators of `packets start`, the clean-up orchestrator and the `system-1` decisions of `start`, `orchestrators` and `packets ready` hang under their job, and the workers an orchestrator starts hang under it. The session you talk to is not a run, so a job is the top of its tree. A row shows what the run is (orchestrator, worker, helper, decision, clean-up or agent; a decision of super-code's own shows its step instead, such as `sizing`, see section 4), its label else its purpose (an orchestrator's followed by the word pattern and its pattern and additions, such as `pattern fan-out+critic`; on a narrow terminal the kind shortens to `orch` and the label gives way first), its state, model, time, tokens, spend, cache hit, and on a line under it, inside the tree, the name of every skill it was given, `✓` before each it opened (`watch --once` marks them the same way in `skills=`); the facts list an orchestrator's pattern with the reason it recorded, the clean-up's plan and each concern's outcome, the skills it was given and each skill file it opened, and add up the tokens of every run below. Claude Code and Antigravity report the tokens of each model call, so their tokens show as the run goes, marked `≈` until the vendor's own total replaces them at the end; Claude tells a call's output only at the end, so `out` stays low until then. Codex and Cursor report tokens only at the end, and Copilot not at all. An open halt takes the line under the top bar. `?` lists the keys and `q` quits. Elsewhere, or with `--once`, it prints one plain `key=value` line for each run in progress, for agents and scripts (an orchestrator's has `pattern=` and `adds=`, the clean-up's `plan=` and `concerns=`): an open halt first as a `HALT` line, and a stopped request keeps a line with what was blocked and why.

**Run.** `--purpose`, or `--tier small|standard|strong|frontier|challenger` for the purpose `tier-<tier>` (`challenger` falls back to `tier-frontier`), is required. `--skills a,b` gives the agent those skills in place of the purpose's, at most `skills_max`. `--label` is one line of at most 40 characters. `--fit-prompt none|append|improve` says how the prompt of a new session is fitted to its model (rule 5); `append` is the default. `--vendor`, `--model` and `--effort` override one field of the config each; the run records each override with the config's own value. `--timeout SECONDS` stops a run. `--allow-inexact` runs a model and effort that would be refused, and records why.

**The `/super-code` command.** `super-code init` writes it into the project; a file that is there and differs is left as it is unless `--force` is given. A project installed before the build and its result went ahead without approval has the old text, whose lead still asks you to confirm the brief, the build and the result: run `super-code init --force` from its root to get the new one (it replaces any change you made to those two files).

| Vendor | File | Typed as | What happens before the model reads it |
| --- | --- | --- | --- |
| Claude Code | `.claude/commands/super-code.md` | `/super-code <request>` | The file runs `super-code start` itself, so the lead receives the fitted request. |
| Codex | `.agents/skills/super-code/SKILL.md` | `$super-code <request>` | Nothing: the skill tells the agent to run `super-code start` first and work from its output. |
| Antigravity | the same file as Codex | `/super-code <request>` | As for Codex. |

**Start.** `super-code start` takes the request as an argument or on stdin. The lead's vendor is `--vendor`, else the vendor whose session runs the command. Its model and effort are `--model` and `--effort`, else what the session tells (Claude Code: the effort), else the `code-lead` entry of the config when that names the same vendor. It fits the request (rule 5), makes the job folder `.super-code/jobs/<N>/` with `prompt.md` (and `improved.md` when it was rewritten), fetches the skills of `code-lead`, and prints the skills note, the job folder and the task. Notes go to stderr; a check or improver that fails is reported there and does not stop the job. When the skills of `code-lead` cannot be fetched (`super-skills` is not installed, or does not hold one), no job is started and the error says what to install or fix: a lead without its skills would run the whole job worse with nobody told.

**Orchestrators.** `super-code orchestrators` reads the brief from `--brief-file`, an argument or stdin, and prints one line for each orchestrator, `label=<label>`, and nothing else. A label is one line of at most 40 characters, and no two are the same.

**Packets.** `packets new <N>` reads `orchestrators.txt` and makes `o1/`, `o2/` and so on, each with an empty `job.md` and a `validation.yaml` whose comments give the format and its rules. `packets ready <N>` lists every fault, one line each, and refuses until there are none; then it fits each `job.md`, records the hash of the files, the models and the policy as what may start, and prints the screen, which ends with `To start: super-code packets start <N>   # hash <h>`. A model or the policy changed after the screen shows on the next one, with a new hash. With `confirm: person` in the table, `ready` records nothing; its screen ends with the choice and `To confirm: super-code packets confirm <N> --said "Build it" --hash <h>`. `packets confirm` takes that hash and, as `--said`, the label of the option the person chose; it refuses every label but "Build it", and says what the option chosen asks of the lead. An agent could still pass that label itself, as it could pass any words before; the record holds the label it was given.

**Check.** The packet comes from `SUPER_CODE_PACKET` or `--packet DIR`. `check run` runs the checks that have a command, in the tree under test, with `sh -c`, and prints `M2 fail: exit 101 (expected 0)` and the last 30 lines of output for each failure. `check pass` refuses a check that has a command, and evidence that names no place. `check fail` takes only a negotiable, `check block` only a must. `check done` runs every command again and accepts the job only when every must passes and every negotiable has a result.

**Start and wait.** `packets start <N>` refuses while a halt is open, before `packets ready` (and, with `confirm: person`, before the person's confirmation), or when a file, the policy or a model in the config changed since the screen; `packets ready` again makes a new one. It starts one detached `super-code run --purpose code-orchestration` per packet, with the fitted job and the fixed text of the loop as its prompt (`prompt.md` in the packet), and prints one JSON line per packet: `{"packet":"o1","run":7,"tree":"..."}`. When an orchestrator does not start (a vendor that is not installed, a missing skill), `packets start` fails with the reason and can be run again once the cause is gone: it starts only the orchestrators not yet started, from the same base. Once a job has started, `packets ready` and `packets confirm` refuse it. `packets wait <N>` returns when every orchestrator has ended and none of a packet's runs is still alive, or the request stopped; an orchestrator that ended without `check done` is `unfinished`, or `failed` if its run failed. `packets wait` then says what to do: `packets start <N>` once more gives each such packet a second orchestrator, in the same worktree with the work so far, since a vendor's fault is often gone by then. A packet is never given a third; `packets wait` then says to tell you, and nothing of the job is committed without it.

**Merge and verify.** `packets merge <N>` makes the worktree `<N>/merged` from the base and merges each finished orchestrator's branch in order. On a conflict it prints the files and exits 1; resolve them in that tree and run `packets merge <N> --continue`. A new file a worker left that matches the never-list of rule 13 is not committed; merge prints it as `left_out packet=<id> file=<path>`, and the verify report lists every new file and every one left out. `packets verify <N>` runs every command check on the merged tree and prints the report; a must that fails there goes to an agent on that tree first (rule 11); one that still fails after the attempts the table allows, or an orchestrator that did not finish, is listed first, nothing is committed, and the exit status is 1. When all pass it commits, prints `Committed: <hash> on super-code/<N>/merged.`, runs the clean-up and the push (rule 13), commits the result onto your branch (rule 12), and prints the message: everything not done first, then the verify report, then the clean-up's. `verify` and `merge` refuse a job that is committed already; `super-code clean <N>` resumes its clean-up, and skips every step it recorded. `packets remove <N>` removes the worktrees and the local branches, and leaves any other file in their folder; a pushed branch stays on the remote.

**Decision.** The text comes from `--prompt` or stdin, the schema from `--format` or `--format-file FILE`.

```
$ super-code decision --label 'did the checks pass?' --prompt 'The run printed "73 passed; 0 failed". Did the checks pass?' \
    --format '{"type":"object","properties":{"verdict":{"enum":["pass","fail"]},"reason":{"type":"string"}},"required":["verdict","reason"],"additionalProperties":false}'
{"verdict":"pass","reason":"73 tests passed and none failed."}
```

stdout is that one line and nothing else; the events go to the store only. An answer that does not fit goes back to the same vendor session with the reason, at most `--retries` times (2 unless given), and each attempt is a recorded run. With no fitting answer, stdout is empty, stderr has one line and the exit status is 1. A `--format` that is not a JSON Schema is refused before any vendor starts. The agent works in an empty temporary directory, without tools where the vendor can turn them off (Claude Code: no tools; Codex: a shell that can only read; the others: their usual tools).

**A config file** holds one entry per purpose, and every entry names vendor, model and effort:

```yaml
# .super-code/config-default.yaml
freehand:
  vendor: claude          # claude, codex, agy, cursor or copilot
  model: opus             # in the vendor's own naming
  effort: high            # low, medium, high, xhigh or max
  skills: []
system-1:
  vendor: claude
  model: haiku
  effort: high
  skills: []
```

A config is read strictly: an unknown key, vendor or effort is refused, and a purpose name is lowercase words joined by hyphens. `super-code config check` also checks every skill name against `super-skills`. The run records which file answered for its purpose.

**Skills** are copied into `<cwd>/.super-skills/` by `super-skills call ingest`, and the note at the top of the prompt names the path of each `SKILL.md`. A purpose with no skills needs no `super-skills`. A resumed run gets no second note.

**One example entry per vendor:**

```yaml
ask-claude:  { vendor: claude,  model: haiku,             effort: low }
ask-codex:   { vendor: codex,   model: gpt-5.6-luna,      effort: low }
ask-agy:     { vendor: agy,     model: gemini-4-hydrogen, effort: low }
ask-cursor:  { vendor: cursor,  model: gpt-5.4-high,      effort: high }   # the effort is part of the model id
ask-copilot: { vendor: copilot, model: claude-haiku-5.5,  effort: low }
```

**The stream** of `run` (stdout, one JSON object per line):

| `type` | fields |
| --- | --- |
| `started` | `run`, `purpose`, `label`, `config`, `config_file`, `vendor`, `model`, `effort`, `overridden`, `skills`, `skills_version`, `cwd`, `command` (the vendor's command line, prompt left out), `resumed_from`, `inexact`, `prompt_fit` (what was done to the prompt) |
| `session` | `session_id`, `model` (as the vendor reports it) |
| `text` | `text` (one whole assistant message) |
| `tool_call` | `id`, `name`, `input` |
| `tool_result` | `id`, `output`, `is_error` |
| `error` | `message` |
| `result` | `run`, `status` (`completed`, `failed`, `killed`), `exit_code`, `session_id`, `model`, `final_message`, `usage`, `cost_usd`, `duration_ms` |

`usage` holds `input_tokens` (cached tokens left out), `output_tokens`, `cache_read_tokens`, `cache_write_tokens` and `reasoning_tokens` (part of `output_tokens`); `null` means the vendor did not say.

**Exit status:** 0 when the run completed or the decision was given; 1 when it failed, was killed or was refused; 2 for a wrong command line; 3 for a halt. Errors and warnings are on stderr, one line each.

**The store** is `.super-code/runs.db`, a SQLite file, unless a Postgres database URL is set: then it is that database, and only that. The URL is the first of `--database-url`, `SUPER_CODE_DATABASE_URL`, and `.super-code/database.yaml`, which `super-code init --database-url URL` writes readable by you alone; a URL wins over `--store`. A URL that is set and cannot be reached is the halt `store-unreachable`, never a reason to use the file, so a project's records are never split between two stores without anyone knowing. The folder's own `.gitignore` keeps everything but the configs and the policy out of Git. `--store DIR` or `SUPER_CODE_STORE` moves the SQLite file; a file made by an older `super-code` keeps its runs and gains what is new when it is first opened. A project that moves to a database leaves its earlier runs in the file, and `init` says so: nothing copies them over.

Any database a URL can name works: local, remote, over a Unix socket (`postgres://user@%2Fvar%2Frun%2Fpostgresql/database`), or hosted with TLS (`?sslmode=require` encrypts, as `psql` does; `verify-ca` and `verify-full` check the certificate against the public authorities or `sslrootcert=FILE`; `sslcert` and `sslkey` give a client certificate). The tables go in the connection's schema, `public` unless `?options=-csearch_path%3Dname` names another, which is made when it is missing. Messages name the database without its password. Every run `super-code` starts is given `SUPER_CODE_PROJECT` and either `SUPER_CODE_STORE` or `SUPER_CODE_DATABASE_URL`, so it records where its parent does; an agent's shell can therefore read the URL. Each `super-code` process holds one connection while it works, because a run commits each event as it arrives and looks for a halt every second: about one per agent at work, plus one for each orchestrator and for `watch`, so twenty agents need about 25, and a central database fed by several harnesses needs that many for each. Short-lived connections would not lower this (a run is never idle for long) and would pay a TLS handshake per event; one connection per job tree would need a process to share it, which super-code does not have. So for a hosted database, use the provider's pooled endpoint: a transaction-mode pooler that keeps prepared statements (PgBouncer 1.21 or newer with `max_prepared_statements` set, or the pooler a hosted provider gives), since super-code's client prepares each statement. A pooler has not yet been tried with super-code.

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

Claude Code, Codex and Antigravity are proven by real runs. Cursor and Copilot are built from their documentation and not yet proven; `super-code vendors` shows this as `proof=documentation`.
