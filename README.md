# super-code

super-code is a small CLI for running coding agents. An orchestrating agent calls `super-code`, and `super-code` calls the vendor's own agent CLI. Every call is recorded.

It replaces a much heavier harness. The aim is to decide as little as possible for the agent: say what the work is for, check the result, and keep a record.

> This README is written as the design is agreed. Sections marked *in progress* describe work that is being built.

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
    participant K as Clean-up lenses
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
    C->>S: eight yes/no questions about each job
    S-->>C: answers
    Note over C: The table and the config turn the answers into<br/>a pattern and the vendor, model and effort of each role (rule 10)
    C-->>L: one screen and its hash
    L->>P: every job, its musts, its pattern and models, the config file, and how to watch and stop the build
    L->>C: packets start, with no approval asked (rule 9)

    C->>G: snapshot of your tree, one worktree for each orchestrator (rule 12)
    C->>O: a run for each: fitted job, validation, pattern

    loop until check done accepts the job (rule 11)
        O->>C: run (a worker, by purpose)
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
    C->>G: the validated commit, on the job's branch (rule 12)

    loop prune, ergonomics, architecture, commenting, audit (rule 13)
        C->>K: one freehand agent with one lens, on the job's diff
        K-->>C: fixes, and labels for what it left
        Note over C: Every check is run again
        alt all pass
            C->>G: the lens's own commit
        else still failing after one retry
            Note over C: The lens's work is discarded
        end
    end

    C->>G: push the job's branch
    C->>G: the job's commits onto the branch you started on (rule 12)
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
- Each call names the model and the effort level. If a vendor cannot run the model or effort that was asked for, the call is refused. Nothing is changed silently.
- The output is the same stream of JSON events for every vendor.
- Every run is saved as it happens, to a SQLite file in the project or to a Postgres database, so a run that is killed still leaves a record.

Because runs have all permissions, start them only in a folder you are happy for an agent to change.

### 2. Every run says what it is for

Each run carries a purpose, such as `code-clean-prune`. A run may also carry a very short label, so that several runs with the same purpose can be told apart. `super-code watch` shows every run under the job or the run that started it, by its label, else its purpose, with what it is (an orchestrator, a worker, a decision, a lens), the skills it was given and opened, and the tokens it spends as it goes. Its plain lines for agents put the purpose first.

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
| `code-orchestration` | One orchestrator for each feature: starts workers, reads their work, records the checks. It never writes the work itself. |
| `code-clean-prune` | Clean-up lens: removes dead and old code, smells and rot in the job's change (rule 13). |
| `code-clean-ergonomics` | Clean-up lens: names, signatures and the shape of the changed code. |
| `code-clean-architecture` | Clean-up lens: answers whether the change calls for a new structure of the repository, and on yes makes it, or labels it and writes a design brief. |
| `code-clean-tests` | Clean-up lens, after architecture: leaves the fewest tests that still catch what the job's tests caught, held by coverage and breaks that `super-code` runs. |
| `code-clean-commenting` | Clean-up lens, last of the writers: makes the comments match the final code, and keeps every flag. |
| `code-clean-small` | The one clean-up run of a change too small for every lens. |
| `code-clean-audit` | Reads the cleaned-up result in a fresh context and reports findings with file and line. Point it at a frontier model of another vendor when one is available. |
| `freehand` | Does the work with no skills and no added instructions: the worker of the freehand pattern (rule 10). |
| `freehand-hard` | The step-up of `freehand`, for hard work or a must that keeps failing. |
| `worker` | The worker of the harnessed and fan-out patterns: many like jobs that a command checks. |
| `critic` | Reviews work whose errors its author could miss and no command can show. |
| `challenger` | Argues against work whose mistakes cannot be undone. |
| `prompt-improve` | Rewrites a prompt that needs improving for its model (rule 5). |
| `system-1` | Answers quick decisions in a fixed format (rule 4). |

You can add purposes of your own. Any key in a config file is a purpose.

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
  | `packets ready`, for each packet | `which pattern for o1 <its label>?` | `choosing` |
  | `packets ready`, for each orchestrator's job | `does o1 <its label> need rewriting?`, then `rewrite o1 <its label> for <model>` | `fit job` |
  | `run --fit-prompt improve` | `does the prompt need rewriting?`, then `rewrite the prompt for <model>` | `fit prompt` |
  | an agent's `super-code decision` | its `--label` | `question` |

  A label is cut with `…` to fit 40 characters; a retry keeps its words and adds `, retry 1`. Opened in `watch`, a decision has a `for` fact, a sentence on what it decides and what its answer is used for, and an `answer` fact with the answer once recorded.

### 5. Prompts are fitted to the model that receives them

Different models read a prompt in different ways. A prompt that suits one model can make another do worse.

- `.super-code/config-prompt.yaml` holds short prompt-writing notes for each vendor, model and effort level: yes/no checks, a guide for the improver, and fixed texts. The lookup is fixed: the same vendor, model and effort always give the same notes. An effort's notes add to its model's, and a model's to its vendor's, so a model the file does not name still gets its vendor's notes. `super-code` writes the file when it is missing and never overwrites it.
- When you type `/super-code <prompt>`, your prompt is checked before the orchestrator works on it. The `system-1` model reads the checks and your prompt and names the checks your prompt fails. If one of them is major, the answer is yes: the prompt needs improving. The yes or no is shown and recorded.
- Then an improver agent rewrites it and the orchestrator receives the improved prompt. Otherwise your prompt goes through unchanged.
- The improver makes the goal, the evidence of done, the scope and the limits clear. It never changes your facts and never adds requirements: a rewrite that drops or adds a path, a command or a number is thrown away, and your prompt goes through as you wrote it.
- A vendor the file has no entry for gets only the checks that apply to every model, and nothing appended. A check that fails leaves your prompt unchanged, and says so.
- A sub-agent started with `super-code run` gets only the fixed texts that the notes name for its model, with no model call. `--fit-prompt improve` checks and rewrites its prompt as well.

### 6. The orchestrator asks until the work is clear

The agent that receives your prompt is always an orchestrator. Before any work is planned, it must understand exactly what is wanted.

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
- An agent can raise a halt itself with `super-code halt raise`.
- Only a person clears it, at a terminal, by typing the halt's code back: `super-code halt clear`. An agent's shell has no terminal, so an agent cannot clear it.
- These guards, like the rule that only an orchestrator records its checks, stop mistakes, not a determined agent: one that fakes a terminal or edits the store can pass them. That is accepted; hardening super-code against its own agents would be the over-control it avoids.

### 9. Each orchestrator gets a job, a prompt and its validation

Before an orchestrator starts, the lead writes it a **packet**: a folder in the job folder with the orchestrator's job (`job.md`) and its validation (`validation.yaml`). `super-code` fits the job to the model that will receive it (`fitted.md`).

- **Validation says what correct output looks like**, never how to do the work. Each check is one fact, shown by a command where one can show it, or else by a concrete observation that a reader who did not do the work could confirm.
- Each check is a **must** or a **negotiable**. A must that fails is fixed; a must that cannot be met stops the work. A negotiable is tried; when it cannot be met, the reason is recorded and the work goes on.
- `super-code` refuses a validation file that breaks its rules: no must, no must with a command, a check written as a step ("Add ...") or as an opinion ("the code is clean"), a command that cannot fail, an observation that names no place to look.
- **You see it once, as the build starts.** `super-code` prints one screen with every orchestrator, its job and its musts with their commands, and a hash. It ends by naming the config file that gives each role its model, saying whether this job created it, and asking you to check it; then it says the build starts now, and how to watch it (`super-code watch`) and stop it (`super-code packets stop <N>`). No approval is asked. The hash binds what starts to what the screen showed: a file, a decision or a model in the config changed after the screen needs a new screen before anything starts.
- **Approval can be turned back on.** With `confirm: person` in `.super-code/config-orchestration.yaml`, the screen ends instead with a choice: *Build it*, *Change something*, *Check the models first* or *Stop*, and nothing starts until you choose *Build it*. The default is `confirm: none`, and a table written before the setting existed has none.
- **Commands are run by `super-code`, not reported by an agent.** An agent saying the tests passed is not proof; an exit status is. Only the orchestrator records the other checks, with evidence that names a place.
- An orchestrator's job is done only when every must has passed and every negotiable has a result. A validation file changed after the screen showed it raises a halt.

### 10. The pattern and the models are decided, not guessed

When the packets are ready, `system-1` reads each job and its checks and answers eight yes/no questions: can the work be split, must its steps go in order, can a command judge it, can a mistake do damage that reverting does not undo, could its author miss its own error, is it too big for one agent, is it many like jobs, does it need the strongest judgement.

- The model never names a pattern or a model. A table, `.super-code/config-orchestration.yaml`, turns the answers into a pattern (freehand, harnessed or fan-out), any additions (a critic or a challenger), and a purpose for each role. The purposes then come from the config as for any run.
- The screen of `packets ready` shows each orchestrator's pattern, why, and the vendor, model and effort of each role. `super-code watch` shows `pattern <pattern>` after each orchestrator's name, and, opened, a `pattern` fact with its additions and reasons, and a `roles` fact with its models.
- The pattern and its additions are a recommendation: the orchestrator may judge a critic or a challenger needless and skip it, and nothing stops it. The final report says so instead: each orchestrator's line gives its pattern and additions, the runs it started with their purposes, and `not run: critic (purpose critic)` for an addition no run took.
- `super-code` writes the table when it is missing and never overwrites it. `super-code config check` refuses a table that names an unknown question or purpose.

### 11. The loop is counted, and a must that cannot be met stops the request

Each orchestrator works in a loop: start a worker, run the checks, give the failures back, until `super-code check done` accepts the job. `super-code` counts the loop; the agent does not.

- A **round** is a `check run` or `check done` with a failure, on work that changed since the last round. Asking again on unchanged work does not count, and what the check commands themselves write (a log, a cache) is not a change of the work.
- After a must fails 2 rounds in a row, `super-code` says to step up to the role's stronger purpose. After 4, it blocks the must itself. After 8 rounds with any failed must, it blocks the must that failed most.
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
- **Once validation has passed, the work is committed.** When every must passes on the merged tree, `packets verify` itself commits the whole change as one commit on the job's branch `super-code/<N>/merged`, never on your branch. The validation was on the screen before the build started, so no yes is asked here. The message comes from recorded facts: the goal from the brief, then for each orchestrator how many musts a command proved and how many rest on its word, and each negotiable not met with its reason. Your repository's hooks run as usual. A hook that rewrites files has them added and the commit is tried once more; a hook that refuses is treated like a failed must: verify fails with the hook's output, nothing is committed, and the work goes back through the loop. The commit's hash is printed and recorded, and the steps that follow carry on from it.
- **The result is committed onto your branch, with no question.** When the clean-up ends, `super-code` replays the job's commits (the validated commit and each lens's) on the branch you had checked out at `packets start`, in a scratch worktree, and moves your branch to them. Your uncommitted work that was in the snapshot is yours, not the job's: it is not in these commits and stays uncommitted in your tree. Your branch is not pushed; merging into your default branch is a separate decision. Case by case:
  - *Nothing changed since the start*, or only uncommitted files the job did not touch: your branch fast-forwards, the job's files appear in your tree, and your uncommitted changes stay as they are.
  - *You committed since*: the job's commits go on top of yours. When they conflict, or a gating check fails on the combination, one `freehand` agent resolves it in the scratch worktree; its work is kept only with no conflict marker left and every gating check passing.
  - *You switched to another branch*: the branch you started on gets the commits; your tree, on the other branch, is not touched.
  - *Your uncommitted changes touch files the job changed*: they are set aside in a stash, tried on the result in a scratch worktree, and, when they fit, put back on top, uncommitted. When they do not fit, they are put back at once and nothing is applied.
  - *No branch was checked out, or it is gone, or the agent cannot resolve a conflict*: nothing of yours changes. The job's branch stands, committed and pushed where there is a remote, and the final message says it was not applied, why, and that `super-code clean <N>` tries again.
  - `apply: none` in `config-orchestration.yaml` keeps the old behaviour: the result stays on the job's branch.
- `packets remove` removes the job's worktrees and local branches; nothing is removed on its own. It refuses while the job's branch is the only copy of its result (not committed onto your branch, not copied into your tree, not pushed), and says so; `--force` removes it anyway.

### 13. Validated work is cleaned up, one lens at a time, then pushed

When the validated commit exists, the orchestrators are finished, and `packets verify` goes straight on to the clean-up. No agent decides whether it runs. `super-code clean <N>` runs it alone, or resumes it after an interruption.

- The clean-up looks only at the job's change: the diff from the base to the validated commit.
- `super-code` runs a fixed pipeline of freehand agents, one lens each, one after another, on the job's branch: prune, ergonomics, architecture, tests, commenting, then an audit. Each lens is a purpose, so its vendor, model and skills are yours to set. The order, and which lenses run, are in `config-orchestration.yaml` (`clean:`); a table written before the clean-up existed gets the built-in one, and `packets start` halts when a clean-up purpose is in no config.
- A change of fewer than 50 changed lines gets one run of `code-clean-small` instead (`clean.small_below`). A one-line fix does not pay for five agents. That run has no architecture lens and no audit: a change that small does not reshape a repository.
- **Each lens resolves what it finds, now.** It labels only what it cannot resolve here, or what is not worth it: a comment `SMELL: <the problem, and why it is left>` at its place in the code. It writes what it resolved to `jobs/<N>/clean/<lens>.json`. The report gives each lens's count of resolved findings, marked as its word, and its labels, found by `super-code` in the diff, each with file, line and reason. A lens that labels much and resolves little shows in the report.
- A lens may change only the files the job changed, and delete only files the job added. Two narrow exceptions, each checked from the diff: the ergonomics lens may update a caller in another file when it renames a name of the job's change, and the architecture lens may when it moves, splits, merges or renames something of the job's change. Each such move must be recorded, must name something in the job's diff, and the other file must lose a line with the old name and gain one with the new. Every such file is listed in the report and the commit message. Whether the edit in that file is only the move rests on the gate and on the agent's word.
- **Every code file opens with a comment that says what it is for.** The commenting lens and the small pass are told the form: at most two lines, in the file's own comment syntax, along the lines of "used for what, by doing what, so that what outcome, connecting to which modules". It is the harness's rule, so the commenting skill leaves it out. After either one, `super-code` checks each code file of the job's change (every language `codebase` knows) for an opening comment that `codebase --with-context` can read, of at most two lines, and a file without one fails the gate like a failed check, with the files named. The audit's fix run is held to the same check for the files it changes, so the comments are there at the end. The wording is not checked. Allowed: a shebang, an encoding line or another line the language requires before the comment; a licence header before it; a file marked generated (`@generated`, `DO NOT EDIT`) in its first lines; an empty file; and a file in no language `codebase` knows, such as JSON or Markdown. Files the job did not change are left alone.
- A lens may not remove a comment flagged `SMELL:`, `SAFETY:`, `WARNING:` or `HAZARD:` while the code after it stays. When it resolves the problem by changing or removing that code, the flag goes in the same change. `super-code` checks this from the diff.
- **New files.** A new file is committed when git does not ignore it and it does not match the never-list in `config-orchestration.yaml` (`new_files.never`): caches and build output such as `__pycache__/`, `*.pyc`, `node_modules/`, `target/`, `dist/`, `build/`, `.DS_Store`. This holds for `packets merge` too. In the clean-up, only the architecture lens may add files, and only in a folder of a job file or below it; and the tests lens, only test files. A new file a lens may not add is removed before its checks run, so the checks judge exactly what would be committed. Every new file committed, and every one left out, is listed in the commit message and the report.
- After each lens, `super-code` runs every must's command again, and every negotiable's command that passed. When all pass, the lens's work is its own commit, with a message built from facts: the lens, its files, its lines, files outside the job's diff, new files, and the number of labels. When a check or a limit fails, the lens is resumed once with the failure. If it still fails, its work is discarded, and it is resumed once more to label what it could not resolve: comment lines only, in the job's files, gated again. A lens that changes nothing is a valid result.
- **The tests lens leaves the fewest tests that still catch what the job's tests caught** (docs/tests-lens.md). By the test skills it merges small tests into broad ones through the public surface, deletes tests that restate the code, repeat another or cannot fail, moves a lasting rule into a fitness test, and keeps a unit test only for dense logic an outer test cannot reach cheaply, saying why. The musts cannot judge a removed test, so `super-code` holds this lens itself: it runs the project's coverage command (`clean.tests.coverage`) before and after, and a line a test ran before that no test runs now fails the lens like a failed must; each removed test needs a break, one line of the code under test made wrong, that `super-code` applies and the remaining tests must catch; a test a must's command names keeps its name and file. It may add test files, and outside the job's diff only add lines to a test file. Where coverage cannot be measured the report says so, and that the claim rests on the lens's word and its breaks. The report counts tests and their lanes before and after, gives coverage before and after, each break, each unit test kept with its reason, and what it left. The small pass touches no test.
- The architecture lens answers yes or no, with reasons: does this change call for a material change to the repository's structure? On yes it makes the change in this run. It labels instead only when the change cannot be made safely or is not worth it: then a `SMELL:` label, and a design brief in the job folder, which the report names with how to start it as a new `/super-code` job.
- The audit only reads. Each finding must name a file and a line that exist, or it is dropped. Every finding then goes to one fix run of `freehand` (`clean.audit.fix`), never the audit's author, which decides finding by finding to fix it or leave it, and records a reason for each one left. Its work is gated like any lens, with one resume on a failed check; work that still fails is discarded. It and the commenting lens, which also run after the tests lens, may change a test but never remove one: super-code counts the tests by name, and checks line coverage where it can, after each of them (docs/tests-lens.md). You are never asked: each finding not fixed is in the final message with its reason.
- The clean-up never undoes the validated commit, and never blocks the job.
- At the end, the job's branch is pushed to `origin` (or the only remote) as `super-code/<N>-<base>`, where `<base>` is 7 hex digits of the job's base commit so that two clones of one remote do not push the same name, never by force, with your hooks. With no remote, or a refused push, the report says so and the branch stays local; `super-code clean <N>` tries the push again. No pull request is opened.
- The report gives each lens with what it changed, or why it changed nothing or was discarded, its resolved and labelled counts, the architecture answer, the audit's findings, the time and cost of each run, the pushed branch and the commits on your branch. The lead shows it unchanged and asks nothing.
- **Everything not done comes first.** The final message opens with `NOT DONE: <n> thing(s) were left undone. Read these first.` and one line for each: a flaw found and not fixed with its reason, a negotiable not met, a lens whose work was not kept, a `SMELL:` label left in the code, a push or an apply that did not happen. When there is none, one line says so.

### Skills

A skill is a folder of Markdown rules, such as `code-tdd`. Skills come from [super-skills](https://github.com/coderaidershaun/super-skills). A config lists the skills for each purpose by name. When a run starts, `super-code` fetches those skills and tells the agent where to read them. This works the same way for every vendor. While the run goes, it notes each skill file that a tool call of the agent names, so `show` and `watch` tell the skills given from the skills opened.

## What happens when a run starts

1. The caller passes a purpose and a prompt, and may name a config.
2. `super-code` reads the config and finds the vendor, model, effort level and skills for that purpose.
3. It checks them. A vendor it does not know or an effort the vendor cannot run stops the run before anything starts. A skill that does not exist raises a halt (rule 8).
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

**Watch.** Run `super-code watch` anywhere in the project that runs the job: it shows the runs of that project only, and the footer of the view names the store, the file or the database without its password, and the repository. On a terminal the view is live and is read again every two seconds. The home screen lists every job, and every run that hangs under no job, newest first, with a `●` while it or a run below it is at work; an empty store says so and why. Enter opens a row: its facts on top, and every run below it as a tree. A run hangs under the run whose agent started it, else under its job: the orchestrators of `packets start`, the lenses of the clean-up and the `system-1` decisions of `start`, `orchestrators` and `packets ready` hang under their job, and the workers an orchestrator starts hang under it. The session you talk to is not a run, so a job is the top of its tree. A row shows what the run is (orchestrator, worker, helper, decision, lens, audit or agent; a decision of super-code's own shows its step instead, such as `sizing` or `choosing`, see section 4), its label else its purpose (an orchestrator's followed by the word pattern and its pattern and additions, such as `pattern fan-out+critic`; on a narrow terminal the kind shortens to `orch` and the label gives way first), its state, model, time, tokens, spend, cache hit, and on a line under it, inside the tree, the name of every skill it was given, `✓` before each it opened (`watch --once` marks them the same way in `skills=`); the facts list an orchestrator's pattern with the reasons the decision gave, and its roles with their models, the skills it was given and each skill file it opened, and add up the tokens of every run below. Claude Code and Antigravity report the tokens of each model call, so their tokens show as the run goes, marked `≈` until the vendor's own total replaces them at the end; Claude tells a call's output only at the end, so `out` stays low until then. Codex and Cursor report tokens only at the end, and Copilot not at all. An open halt takes the line under the top bar; a store that cannot be read takes it first, as a `STORE` line, while the view keeps what it read last and tries again. `?` lists the keys and `q` quits. Elsewhere, or with `--once`, it prints one plain `key=value` line for each run in progress, for agents and scripts (an orchestrator's has `pattern=` and `adds=`): an open halt first as a `HALT` line, and a stopped request keeps a line with what was blocked and why.

**Run.** `--purpose` is required. `--label` is one line of at most 40 characters. `--fit-prompt none|append|improve` says how the prompt of a new session is fitted to its model (rule 5); `append` is the default, and `none` for the purpose `freehand`. `--vendor`, `--model` and `--effort` override one field of the config each; the run records each override with the config's own value. `--timeout SECONDS` stops a run. `--allow-inexact` runs a model and effort that would be refused, and records why.

**The `/super-code` command.** `super-code init` writes it into the project; a file that is there and differs is left as it is unless `--force` is given. A project installed before the build and its result went ahead without approval has the old text, whose lead still asks you to confirm the brief, the build and the result: run `super-code init --force` from its root to get the new one (it replaces any change you made to those two files).

| Vendor | File | Typed as | What happens before the model reads it |
| --- | --- | --- | --- |
| Claude Code | `.claude/commands/super-code.md` | `/super-code <request>` | The file runs `super-code start` itself, so the orchestrator receives the fitted request. |
| Codex | `.agents/skills/super-code/SKILL.md` | `$super-code <request>` | Nothing: the skill tells the agent to run `super-code start` first and work from its output. |
| Antigravity | the same file as Codex | `/super-code <request>` | As for Codex. |

**Start.** `super-code start` takes the request as an argument or on stdin. The orchestrator's vendor is `--vendor`, else the vendor whose session runs the command. Its model and effort are `--model` and `--effort`, else what the session tells (Claude Code: the effort), else the `code-orchestration` entry of the config when that names the same vendor. It fits the request (rule 5), makes the job folder `.super-code/jobs/<N>/` with `prompt.md` (and `improved.md` when it was rewritten), fetches the skills of `code-orchestration`, and prints the skills note, the job folder and the task. Notes go to stderr; a check, improver or skill that fails is reported there and does not stop the job.

**Orchestrators.** `super-code orchestrators` reads the brief from `--brief-file`, an argument or stdin, and prints one line for each orchestrator, `label=<label>`, and nothing else. A label is one line of at most 40 characters, and no two are the same.

**Packets.** `packets new <N>` reads `orchestrators.txt` and makes `o1/`, `o2/` and so on, each with an empty `job.md` and a `validation.yaml` whose comments give the format and its rules. `packets ready <N>` lists every fault, one line each, and refuses until there are none; then it fits each `job.md`, decides each pattern, records the hash of the files and decisions as what may start, and prints the screen, which ends with `To start: super-code packets start <N>   # hash <h>`. It decides each pattern once, but takes each role's vendor, model and effort from the config every time, so a model changed after the screen shows on the next one, with a new hash. With `confirm: person` in the table, `ready` records nothing; its screen ends with the choice and `To confirm: super-code packets confirm <N> --said "Build it" --hash <h>`. `packets confirm` takes that hash and, as `--said`, the label of the option the person chose; it refuses every label but "Build it", and says what the option chosen asks of the lead. An agent could still pass that label itself, as it could pass any words before; the record holds the label it was given.

**Check.** The packet comes from `SUPER_CODE_PACKET` or `--packet DIR`. `check run` runs the checks that have a command, in the tree under test, with `sh -c`, and prints `M2 fail: exit 101 (expected 0)` and the last 30 lines of output for each failure. `check pass` refuses a check that has a command, and evidence that names no place. `check fail` takes only a negotiable, `check block` only a must. `check done` runs every command again and accepts the job only when every must passes and every negotiable has a result.

**Start and wait.** `packets start <N>` refuses while a halt is open, before `packets ready` (and, with `confirm: person`, before the person's confirmation), or when a file, a decision, the table or a model in the config changed since the screen; `packets ready` again makes a new one. It starts one detached `super-code run --purpose code-orchestration` per packet, with the fitted job and the fixed text of the loop as its prompt (`prompt.md` in the packet), and prints one JSON line per packet: `{"packet":"o1","run":7,"tree":"..."}`. When an orchestrator does not start (a vendor that is not installed, a missing skill), `packets start` fails with the reason and can be run again once the cause is gone: it starts only the orchestrators not yet started, from the same base. Once a job has started, `packets ready` and `packets confirm` refuse it. `packets wait <N>` returns when every orchestrator has ended and none of a packet's runs is still alive, or the request stopped; an orchestrator that ended without `check done` is `unfinished`, or `failed` if its run failed.

**Merge and verify.** `packets merge <N>` makes the worktree `<N>/merged` from the base and merges each finished orchestrator's branch in order. On a conflict it prints the files and exits 1; resolve them in that tree and run `packets merge <N> --continue`. A new file a worker left that matches the never-list of rule 13 is not committed; merge prints it as `left_out packet=<id> file=<path>`, and the verify report lists every new file and every one left out. `packets verify <N>` runs every command check on the merged tree and prints the report; a must that fails there, or an orchestrator that did not finish, is listed first, nothing is committed, and the exit status is 1. When all pass it commits, prints `Committed: <hash> on super-code/<N>/merged.`, runs the clean-up and the push (rule 13), commits the result onto your branch (rule 12), and prints the message: everything not done first, then the verify report, then the clean-up's. `verify` and `merge` refuse a job that is committed already; `super-code clean <N>` resumes its clean-up, and skips every step it recorded. `packets remove <N>` removes the worktrees and the local branches, and leaves any other file in their folder; a pushed branch stays on the remote.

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

**The store** is `.super-code/runs.db`, a SQLite file, unless a Postgres database URL is set: then it is that database, and only that. The URL is the first of `--database-url`, `SUPER_CODE_DATABASE_URL`, and `.super-code/database.yaml`, which `super-code init --database-url URL` writes readable by you alone; a URL wins over `--store`. A URL that is set and cannot be reached is the halt `store-unreachable`, never a reason to use the file, so a project's records are never split between two stores without anyone knowing. The folder's own `.gitignore` keeps everything but the configs out of Git. `--store DIR` or `SUPER_CODE_STORE` moves the SQLite file; a file made by an older `super-code` keeps its runs and gains what is new when it is first opened. A project that moves to a database leaves its earlier runs in the file, and `init` says so: nothing copies them over.

Any database a URL can name works: local, remote, over a Unix socket (`postgres://user@%2Fvar%2Frun%2Fpostgresql/database`), or hosted with TLS (`?sslmode=require` encrypts, as `psql` does; `verify-ca` and `verify-full` check the certificate against the public authorities or `sslrootcert=FILE`; `sslcert` and `sslkey` give a client certificate). The tables go in the connection's schema, `public` unless `?options=-csearch_path%3Dname` names another, which is made when it is missing. Messages name the database without its password. Every run `super-code` starts is given `SUPER_CODE_PROJECT` and either `SUPER_CODE_STORE` or `SUPER_CODE_DATABASE_URL`, so it records where its parent does; an agent's shell can therefore read the URL. Each `super-code` process holds one connection while it works: about one per agent at work, plus one for each orchestrator and for `watch`, so twenty agents need about 25. A hosted plan that allows fewer needs its provider's pooled endpoint.

**One database for every project.** Many projects can record into one central database. A project is one clone: its id, made the first time it records, is kept in its `database.yaml`, every row carries it, and run and job numbers count per project, so two clones never share a number. The `project` table names each one by `repo`, the repository as the world knows it, and `host`, the machine; both are refreshed whenever `super-code` starts there, so a renamed repository takes its old rows with it. `repo` is `git config super-code.repo` when set, else the path of the `origin` remote with no host, user or token (`https://x:token@github.com/acme/widget.git` is `acme/widget`), else the project folder's name. The view `runs` is every run with its `repo` and `host`:

```sql
-- the runs of one repository this week
SELECT host, id, purpose, model, status, started_at FROM runs
WHERE repo = 'acme/widget' AND started_at > now() - interval '7 days' ORDER BY started_at;
-- tokens and spend by repository
SELECT repo, count(*) AS runs, sum(tokens_input + tokens_output) AS tokens, sum(cost_usd) AS usd
FROM runs GROUP BY repo ORDER BY usd DESC NULLS LAST;
```

The SQLite file has the same `project` table, with its one row.

Claude Code, Codex and Antigravity are proven by real runs. Cursor and Copilot are built from their documentation and not yet proven; `super-code vendors` shows this as `proof=documentation`.
