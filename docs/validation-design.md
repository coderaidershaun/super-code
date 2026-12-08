# Job packets and validation: design

Status: phase 1 design, 2026-12-08. No code is changed by this document.

## Result

Before an orchestrator starts, it gets a **packet**: a folder holding its job (`job.md`), the same job fitted to the model that will receive it (`prompt.md`), and its validation (`validation.yaml`). The lead orchestrator writes `job.md` and `validation.yaml`; the CLI checks them, fits the prompt, shows the person one confirmation screen for all packets, and starts nothing until the person confirms. Each check in a validation file is a **must** or a **negotiable**. A check that a command can show is run by the CLI, never self-reported. An orchestrator cannot record its job as done while a must is open, and a must that cannot be met stops that orchestrator only. When every orchestrator has ended, the CLI runs every command check again on the final tree, and the person sees which musts were proved by a command and which rest on an agent's word.

## 1. The flow

1. The entry flow ends with a confirmed brief in `.super-code/jobs/<job>/brief.md` and the list of orchestrators from `super-code orchestrators`. (The folder name is whatever the entry flow settles; this design only needs one folder per request.)
2. The lead runs `super-code packets new <job>`. The CLI makes one folder per orchestrator (`o1/`, `o2/`, ...) with a `job.md` and a commented `validation.yaml` skeleton, fetches the skills of the `code-planning` purpose, and prints the authoring text (section 6.1) with their paths.
3. The lead writes `job.md` and `validation.yaml` for each orchestrator, from the brief, its conversation with the person and its reading of the code.
4. The lead runs `super-code packets ready <job>`. The CLI checks every file against the rules of section 3, refuses with every fault listed if one fails, fits each `job.md` into `prompt.md` with the prompt-fitting step of the entry flow, and prints the confirmation screen and its hash.
5. The lead shows that screen to the person unchanged. If the person asks for changes, the lead edits the files and returns to step 4.
6. On the person's yes, the lead runs `super-code packets confirm <job> --hash <h> --said "<the person's reply>"`.
7. The lead runs `super-code packets start <job>`. The CLI starts one detached `super-code run --purpose code-orchestration` per packet, with the prompt assembled as in section 6.2, and prints the run ids.
8. Each orchestrator works. It runs command checks with `super-code check run`, records the other checks with `super-code check pass` or `check fail`, stops with `super-code check block` on a must it cannot meet, and ends with `super-code check done`, which refuses while a must is open.
9. The lead runs `super-code packets wait <job>`, which returns when every packet has ended or one is blocked. On a block, the lead tells the person; the other orchestrators continue unless the person says to stop them.
10. When all have ended, the lead runs `super-code packets verify <job>`. The CLI runs every command check of every packet again on the final tree and prints the report, which the lead shows the person unchanged.

## 2. Files of a packet

```
.super-code/jobs/<job>/
  brief.md                 # entry flow
  o1/
    job.md                 # the lead: the clear prompt for this orchestrator
    prompt.md              # the CLI: job.md fitted to the receiving model
    validation.yaml        # the lead: what correct output looks like
  o2/ ...
```

`.super-code/` is git-ignored apart from configs, so packets are never committed, which is what the owner's "temporary file" asks for, while still surviving a crash and being readable afterwards. Labels and statuses live in the store, not in files.

**`job.md`** is free Markdown of at most 600 words: what this orchestrator must achieve, what is in and out of its scope, its limits and assumptions, and one line on what each other orchestrator of the request is doing, so that two agents in the same tree do not change the same thing. It states no method and does not repeat the validation; the fixed text points to the validation file.

## 3. The validation file

### 3.1 Format

YAML, read strictly (an unknown key is refused), in the vocabulary of the `prompt-validation` skill: musts are `M1`, `M2` ...; negotiables are `N1`, `N2` ...; each has a check and a proof.

```yaml
# .super-code/jobs/20261208-json-report/o1/validation.yaml
version: 1
good: >
  A script runs `ledger report --json` and gets one JSON document holding the same
  accounts and balances as the text table. People who run `ledger report` see no change.
out_of_scope:
  - JSON output for any other command.
  - New dependencies.
must:
  - id: M1
    check: "`ledger report --json` prints one valid JSON document."
    run: cargo run -q -- report --json --file tests/fixtures/three.ledger | jq -e .
  - id: M2
    check: The JSON holds the three accounts and balances of the fixture ledger.
    run: >
      cargo run -q -- report --json --file tests/fixtures/three.ledger
      | jq -e '[.accounts[].balance] == ["10.00","-4.50","0.00"]'
  - id: M3
    check: The existing text-output tests pass with their expected text unchanged.
    run: git diff --quiet HEAD -- tests/report.rs && cargo test --test report
    expect: { exit: 0, output_has: ["test result: ok"] }
  - id: M4
    check: Tests, clippy and rustfmt pass on the whole crate.
    run: cargo test --locked && cargo clippy --all-targets -- -D warnings && cargo fmt --check
    timeout_s: 1200
  - id: M5
    check: "`ledger report --help` lists `--json` with a one-line description."
    run: cargo run -q -- report --help
    expect: { output_has: ["--json"] }
negotiable:
  - id: N1
    check: An empty ledger gives `{"accounts": []}`.
    run: cargo run -q -- report --json --file tests/fixtures/empty.ledger | jq -e '.accounts == []'
  - id: N2
    check: The README shows one `ledger report --json` example.
    observe: "`README.md`, section Report, has a code block containing `ledger report --json`."
    waive_only_if: The repository has no README.
```

Fields:

| Field | Rule |
| --- | --- |
| `version` | `1`. |
| `good` | Required. One to three sentences, at most 80 words: the outcome the person sees, not steps. The confirmation screen shows it as the orchestrator's job line. |
| `out_of_scope` | Optional list of one-line items. |
| `must` | Required. 1 to 12 checks. At least one must have `run`. |
| `negotiable` | Optional. 0 to 8 checks. |
| `id` | `M<n>` in `must`, `N<n>` in `negotiable`, unique in the file. |
| `check` | One sentence, one line, at most 30 words, ending in a full stop: the end state that is true when the work is right. |
| `run` | A shell command, run by the CLI with `sh -c` in the run's working directory. Exactly one of `run` and `observe`. |
| `expect` | Only with `run`. `exit` (default 0), `output_has` and `output_lacks` (lists of literal strings, looked for in stdout and stderr together). Default: `{ exit: 0 }`. |
| `timeout_s` | Only with `run`. Default 600, at most 3600. A timeout is a failed check. |
| `observe` | A concrete observation that a reader who did not do the work can confirm: where to look and what they will see. At most 40 words. |
| `waive_only_if` | Optional, negotiables only: the blocker that would excuse failing it, as in the skill. |

### 3.2 The two levels

- **must**: not negotiable. If it fails and the orchestrator can fix it, it fixes it and carries on. If it cannot be met, the orchestrator records why (`check block`) and stops. Its job ends `blocked`.
- **negotiable**: nearly a must. The orchestrator tries to meet it. If it cannot, it records why (`check fail`) and carries on. Its job ends `done_with_shortfalls`, and the person sees the reason.

The names come from the `prompt-validation` skill, so the lead reads one vocabulary in the skill and the CLI. The skill is stricter on one point: it counts a negotiable failed without a "real blocker" as an overall FAIL. This design follows the owner's words instead: a failed negotiable never stops or fails the work; it is reported with its reason. (Open question 1.)

### 3.3 What the CLI refuses (`packets ready`)

Every fault is listed, one line each, with file and check id; nothing is fitted or confirmed until there are none. These are refusals (exit 1), not halts: the lead fixes them in the normal flow.

1. A file that is not valid YAML, an unknown key, a missing `version`, `good` or `must`.
2. No must; more than 12 musts or 8 negotiables; no must with `run`.
3. A bad, repeated or wrongly prefixed id.
4. A check with both or neither of `run` and `observe`; `expect` or `timeout_s` without `run`; `waive_only_if` on a must.
5. A `check` that is not one line, is over 30 words, does not end in a full stop, or begins with a verb of doing: add, implement, create, write, refactor, update, make, ensure, fix, improve, handle, support, change, use, test, verify, check. (It describes a step, not an end state.)
6. A `run` that cannot fail: empty, `true`, `:`, `exit 0`, or ending in `|| true`, `|| :` or `; true`; or one that names `validation.yaml`.
7. An `observe` with no anchor: no backticked token and no path (a token with `/` or a file extension). An observe check is a place to look, not an opinion.
8. A `check` verified by `observe` that uses a word of judgement: clean, cleaner, good, well, properly, correct, correctly, appropriate, robust, nice, better, reasonable, readable, clear, idiomatic, maintainable, works, "as expected". With `run`, the command decides, so the word does no harm.
9. A `job.md` that is empty, over 600 words, or contains the fixed validation text of section 6.2.

These rules catch the common forms of vagueness without judgement. They do not catch a check that is precise but irrelevant, or a missing must; that is what the person's confirmation is for.

## 4. Guidance on good validation

This is written to be given to an agent; it belongs in the validation skill (the CLI does not print it).

> Validation says what correct output looks like, so that someone who did not do the work can tell whether it was done. It never says how to do the work.
>
> - Write each check as the end state that is true when the work is right: "`report --json` prints valid JSON", not "add JSON support".
> - One fact per check. If "and" joins two facts that can fail apart, split them.
> - If a command can show it, give the command. Commands are run by super-code; an observation rests on an agent's word. Use `observe` only where no command can show the fact, and name where to look and what will be seen.
> - Every explicit ask, named file, name, number, format and limit of the job is a must. So is no regression: what built and passed before still builds and passes.
> - Add nothing the brief does not ask for. If you are unsure whether it is asked for, it is negotiable.
> - A test that passes is weak proof when the same agent wrote the test. Add the outcome the test protects: the command a user runs and what they see.
> - A check that already passes before the work starts proves nothing about the new work, unless it guards against regression.
> - Other orchestrators may be changing the same tree. Aim your commands at this job (one test target, one file); one whole-project must is enough.
> - Musts are few and hard. Up to 12; most jobs need 3 to 6.

### Example 1: a new feature

The packet of section 3.1. Bad and good:

| Bad | Good | Why |
| --- | --- | --- |
| `check: Add JSON support to report.` | M1 as above, with `run: ... \| jq -e .` | An end state with a command, not a step. |
| `check: Tests are written for the JSON output.` | M2 as above: the exact balances of a named fixture | Tests the agent wrote may test the wrong thing; the visible output cannot. |

### Example 2: a bug fix

Job: `super-code watch --once` panics when a run has no label.

```yaml
version: 1
good: "`super-code watch --once` prints a line for a run that has no label, with `label=-`, and exits 0."
must:
  - id: M1
    check: A test starts a run with no label and sees `watch --once` print its line and exit 0.
    run: cargo test --test run watch_once_shows_run_without_label
    expect: { output_has: ["1 passed"] }
  - id: M2
    check: That test fails on the code before the fix.
    observe: "With `src/commands/watch.rs` restored from `HEAD`, `cargo test --test run watch_once_shows_run_without_label` fails; the final message quotes that failure."
  - id: M3
    check: The whole test suite passes.
    run: cargo test --locked
negotiable:
  - id: N1
    check: "`super-code runs` prints `label=-` for the same run."
    run: cargo test --test run runs_shows_run_without_label
```

| Bad | Good | Why |
| --- | --- | --- |
| `check: The crash is fixed.` | M1 | "Fixed" is a claim; a named test that reproduces the fault is a fact. |
| (no M2) | M2 | A regression test that would pass without the fix proves nothing. |

### Example 3: a refactor that must not change behaviour

Job: split `src/commands/run/mod.rs` so no file in `src/commands/run/` exceeds 300 lines.

```yaml
version: 1
good: No file in `src/commands/run/` has more than 300 lines, and every test passes unchanged.
out_of_scope:
  - Any change to a command's flags, output or exit status.
must:
  - id: M1
    check: No file in `src/commands/run/` has more than 300 lines.
    run: "! wc -l src/commands/run/*.rs | grep -v total | awk '$1 > 300' | grep ."
  - id: M2
    check: No file under `tests/` is changed.
    run: git diff --quiet HEAD -- tests/
  - id: M3
    check: Tests, clippy and rustfmt pass.
    run: cargo test --locked && cargo clippy --all-targets -- -D warnings && cargo fmt --check
  - id: M4
    check: The help text of `super-code run` is byte for byte the same as before.
    run: cargo run -q -- run --help | diff - .super-code/jobs/20261208-split-run/o1/run-help.before
negotiable:
  - id: N1
    check: Each new file opens with a module comment of the form "Provides ... to support ... so that ...".
    observe: "The first line of each new file in `git status --short src/commands/run/` starts with `//! Provides`."
```

(M4's `run-help.before` is written by the lead when it writes the packet, before any work: `cargo run -q -- run --help > .../run-help.before`. A packet folder may hold such reference files.)

| Bad | Good | Why |
| --- | --- | --- |
| `check: The code is cleaner and easier to read.` | M1 | Refused by rule 8 with `observe`; with a number it is a fact. |
| `check: Behaviour is unchanged.` | M2 + M3 + M4 | "Unchanged" becomes three things a command shows: tests untouched, tests pass, output identical. |

### Example 4: a docs job

Job: add a README section on `super-code decision`.

```yaml
version: 1
good: README.md has a "Decision" section that tells a reader how to call `decision`, what it prints, and its exit status.
must:
  - id: M1
    check: README.md has exactly one heading named Decision.
    run: test "$(grep -c '^#\+ Decision' README.md)" -eq 1
  - id: M2
    check: Every flag the section names exists in `super-code decision --help`.
    observe: "Each `--flag` in the Decision section of `README.md` appears in the output of `cargo run -q -- decision --help`."
  - id: M3
    check: The section states that stdout is one JSON line and that exit status 1 means no fitting answer.
    observe: "The Decision section of `README.md` has a sentence on stdout being one line and one on exit status 1."
negotiable:
  - id: N1
    check: The section has at most 250 words.
    run: "test $(awk '/^#+ Decision/{f=1;next} /^#+ /{f=0} f' README.md | wc -w) -le 250"
  - id: N2
    check: The section has one example that runs as written.
    observe: "The code block in the Decision section of `README.md`, run as is, exits 0."
```

| Bad | Good | Why |
| --- | --- | --- |
| `check: The docs are clear and helpful.` | M3 | Clarity cannot be confirmed; the presence of two named facts can. |
| `observe: Read the section.` | M2's observe | Refused by rule 7: no anchor. Name the place and what is seen. |

## 5. Commands

All print one JSON object per line with `--json`, and plain lines otherwise. `<job>` is the job folder's name. Exit status: 0 success; 1 refused or failed; 2 wrong command line; the halt exit code (section 8) for a halt.

### Lead side

```
super-code packets new <job> [--config NAME]
super-code packets ready <job> [--config NAME]
super-code packets confirm <job> --hash <h> --said "<the person's reply>"
super-code packets start <job> [--only o2 ...]
super-code packets wait <job> [--timeout SECONDS]
super-code packets verify <job>
super-code packets show <job> [--all]
super-code packets stop <job> [--only o2 ...]
```

- **`new`** reads the list of orchestrators the entry flow saved in the job folder, makes `o<n>/` per entry with an empty `job.md` and a `validation.yaml` skeleton whose comments state the format and the rules of 3.3, records each packet (status `written`) with its label, ingests the skills of the `code-planning` purpose, and prints the text of 6.1. It refuses if the job folder has no confirmed brief.
- **`ready`** applies the rules of 3.3 to every packet. With no fault, it fits each `job.md` through the prompt-fitting step (the same code as `super-code prompt`, for the vendor, model and effort of `code-orchestration` in the named config), writes `prompt.md`, records the fitting, and prints the confirmation screen. The hash covers every `job.md`, `prompt.md` and `validation.yaml` of the job. Running it again after an edit fits again only the packets whose `job.md` changed.

  ```
  Job 20261208-json-report: 2 orchestrators.
  o1 "JSON output for report"
     A script runs `ledger report --json` and gets one JSON document holding the same
     accounts and balances as the text table. People who run `ledger report` see no change.
     M1 `ledger report --json` prints one valid JSON document.
        run: cargo run -q -- report --json --file tests/fixtures/three.ledger | jq -e .
     M2 ...
     + 2 negotiable (super-code packets show 20261208-json-report --all)
  o2 "CSV export"
     ...
  Commands above run in this folder with all permissions.
  To confirm: super-code packets confirm 20261208-json-report --hash 3f9a1c07
  ```

- **`confirm`** refuses unless the hash equals the hash of the files now. It records the hash, the time and the person's words, and sets each packet `confirmed`.
- **`start`** refuses while halted, while any packet is unconfirmed, or if the files no longer match the confirmed hash. For each packet it starts `super-code run --purpose code-orchestration --label "<label>" --prompt-file <assembled>` as a detached process (its own process group, output to the store only), with `SUPER_CODE_JOB`, `SUPER_CODE_PACKET` (the packet folder) and `SUPER_CODE_STORE` in its environment, sets the packet `running` with its run id, and prints `{"packet":"o1","run":7,"label":"JSON output for report"}` per packet. `--only` starts some packets (for a restart after a stop).
- **`wait`** blocks until every packet has ended, or until a packet becomes `blocked` that was not blocked when `wait` began. It prints one line per packet with its status, and for a blocked packet the text of 6.4.
- **`verify`** refuses while a packet is `running`. It runs every `run` check of every packet that ended `done` or `done_with_shortfalls` on the current tree, records the results (phase `verify`), and prints the report of 6.5.
- **`show`** prints the screen of `ready` (with `--all`, negotiables included), and after start, each check's latest record.
- **`stop`** sends the stop of `run` (TERM, then KILL) to every running run of the job, including the sub-agents those orchestrators started (found by `run.job`), and sets those packets `stopped`.

### Orchestrator side

The packet comes from `SUPER_CODE_PACKET`; `--packet DIR` overrides it (for the lead and for tests). Each call first checks the validation file against the confirmed hash.

```
super-code check list
super-code check run [ID ...]
super-code check pass <ID> --evidence "<where it was seen and what>"
super-code check fail <N-ID> --reason "<why it cannot be met>"
super-code check block <M-ID> --reason "<why it cannot be met>"
super-code check done
```

- **`list`** prints each check: id, level, kind, check, and its latest record.
- **`run`** runs the `run` checks named (all by default) one after another, records each pass or fail with the exit status and the last 4,000 bytes of output, and prints per check `M2 pass` or `M2 fail: exit 101` followed by the last 30 lines of output, so the agent can fix it.
- **`pass`** records an `observe` check as passed. It refuses a `run` check ("super-code runs this check: super-code check run M2"), and evidence with no anchor (rule 7 of 3.3). If the anchor is a relative path, the path must exist.
- **`fail`** records a negotiable as not met, with its reason. It refuses a must ("fix it, or block it if it cannot be met").
- **`block`** records a must as not meetable, sets the packet `blocked`, and prints the text of 6.3. It refuses a negotiable. After it, every `check` call of that packet and every `super-code run` with that packet in its environment is refused, so a blocked orchestrator cannot keep working through sub-agents.
- **`done`** runs every `run` check again, then refuses (exit 1, text of 6.3) while any must's latest record is not a pass or any negotiable has no record. Otherwise it sets the packet `done`, or `done_with_shortfalls` if a negotiable failed, and prints the text of 6.3.

`super-code run` gains one thing: it records `SUPER_CODE_JOB` and `SUPER_CODE_PACKET` from its environment on the run row, and `run --resume` restores them, so a lead can resume an `unfinished` orchestrator with the same packet.

## 6. Fixed texts, verbatim

`<...>` is filled by the CLI. These texts are never passed through the improver.

### 6.1 To the lead, from `packets new`

```
Write one packet for each orchestrator, in its folder below: job.md, the clear prompt for that orchestrator's part of the brief, and validation.yaml, what correct output of that part looks like. Read these skills first: <SKILL.md paths>. The format and its rules are in the comments of each validation.yaml. Then run `super-code packets ready <job>` and show its output to the person unchanged.
<o1  "label"  path>
<o2  "label"  path>
```

### 6.2 To each orchestrator, after its fitted prompt

The skills preface of `run` comes first, then `prompt.md`, then a blank line, then:

```
## Validation
Your work is checked against <absolute path>/validation.yaml. Read it before you start, and do not change it. The whole request, for context only, is in <absolute path>/brief.md.
- A must is required. If a must fails and you can fix it, fix it and carry on. If it cannot be met, run `super-code check block <ID> --reason "<why>"` and stop.
- A negotiable is nearly a must. Try to meet it. If you cannot, run `super-code check fail <ID> --reason "<why>"` and carry on.
- super-code runs the checks that have a command: `super-code check run`. For each other check, record what you saw: `super-code check pass <ID> --evidence "<path:line, or command and output>"`.
- Your last action is `super-code check done`. If it lists open musts, fix them or block, and run it again.
- If super-code prints a line starting `super-code HALT:`, stop at once and end with that line.
```

About 150 words. It states the two levels and what to do on failure in the owner's terms, and gives the five commands; it says nothing of method.

### 6.3 Printed by `check`

- `done`, refused: `Not done. Open musts: <M2 (fail: exit 101), M4 (no record)>. <N3 has no record.> Fix them, or block a must that cannot be met, then run super-code check done again.`
- `done`, accepted: `Done: all musts pass.<" Negotiables not met: N2.">  End your turn now with a short report of what you changed and why any negotiable was not met.`
- `block`: `Recorded: <M3> cannot be met. Stop now: end your turn with the reason.`

### 6.4 Printed by `packets wait` for a blocked packet

```
<o2> "<label>" is blocked: <M3> <check> Reason: <reason>
The other orchestrators continue. Tell the person. Stop them only if the person says so: super-code packets stop <job>
```

### 6.5 The report of `packets verify` (the lead shows it unchanged)

```
Job 20261208-json-report
o1 "JSON output for report": done
   M1 pass  run by super-code on the final tree
   M2 pass  run by super-code on the final tree
   ...
   N1 not met: no empty-ledger fixture exists and the brief forbids new fixtures
   N2 pass  agent's word: README.md:88 has `ledger report --json`
o2 "CSV export": blocked
   M3 cannot be met: the `csv` crate is a new dependency, which the brief forbids
```

A `run` check that passed during the work but fails here is shown as `FAIL on the final tree (passed during the work)`; the job's status is then `done` but its report says the must fails, and the lead says so first.

## 7. Enforcement rules

1. Nothing starts without a confirmation whose hash matches the files. Any edit after confirmation needs `ready` and `confirm` again.
2. `run` checks are recorded only by the CLI. No agent can record one as passed.
3. An `observe` check needs evidence with an anchor, and a named relative path must exist.
4. A job cannot be `done` while a must's latest record is not a pass, or a negotiable has no record. `check done` runs the commands itself at that moment.
5. A must recorded as blocked sets the packet `blocked`; from then on that packet can record nothing more and start no sub-agent.
6. A negotiable can never stop or fail a job. A failed negotiable makes the status `done_with_shortfalls`, with its reason shown to the person.
7. When an orchestrator's run ends, if its packet is still `running`, the packet becomes `unfinished` (run `completed`) or `failed` (run `failed` or `killed`). The lead is told by `wait`, and may resume it once with `super-code run --resume <run> "You ended without super-code check done. Continue until it succeeds, or block a must that cannot be met."`.
8. The final word is `packets verify`: every `run` check again, on the tree all orchestrators left behind. The report separates proof by command from an agent's word.

Packet statuses: `written`, `confirmed`, `running`, `done`, `done_with_shortfalls`, `blocked`, `unfinished`, `failed`, `stopped`.

**What the person sees in `super-code watch`.** An orchestrator's line gains `job=<job> packet=o2 musts=3/5 negotiables=1/2` (passed of total, by latest record). A packet that is `blocked`, `unfinished` or `failed` keeps a line after its run ends, `packet=o2 packet_status=blocked must=M3 reason="..."`, until `packets verify` has run for its job.

## 8. Where the halt machinery is needed

A halt is for a fault of the workflow that the agent cannot correct in the normal flow; it prints `super-code HALT: <code>: <message>`, exits with the reserved code, and is recorded so that `packets start`, `run` and `check run` refuse until a person clears it. A failed or blocked check is a fault of the work and never halts. A file that fails 3.3 during authoring is a refusal, because the lead fixes it.

| Code | Raised by | When |
| --- | --- | --- |
| `skill-missing` | `packets new`, `run` (exists in `run` as a refusal) | A skill named in the config does not exist. |
| `packet-missing` | `packets start`, `check` | A confirmed packet's folder or file is gone. |
| `validation-changed` | `packets start`, every `check` call | A confirmed `validation.yaml` no longer matches its hash: the rules changed under the work. |
| `prompt-fit-failed` | `packets ready` | The fitting step cannot run (system-1 or the improver fails after its retries). No unfitted prompt is sent in its place. |
| `check-cannot-run` | `check run`, `check done`, `packets verify` | The CLI cannot start `sh` or the working directory is gone. (A command that runs and fails, even with exit 127, is a failed check, not a halt.) |

## 9. Decisions

1. **The lead writes the job and the validation.** It holds the confirmed brief, the person's reasons behind it, and its reading of the code. Rejected: a `code-planning` agent as author. It would start without the conversation, read the codebase again, and add an agent start (minutes and dollars) to every request, for no gain in independence: the lead is not the agent that does the work either. The door stays open: the lead reads the skills of the `code-planning` purpose, so moving authorship to a planning agent later changes who runs, not the skills or the format.
2. **The skill's name is only a config value.** `packets new` ingests whatever skills `code-planning` lists. The format is owned by the CLI and stated in the skeleton's comments, so the flow works with any skill or a renamed one. The default config's `code-planning` skills become `[prompt-validation, code-priorities]`, replacing `code-validation-plan`, its heavier ancestor.
3. **YAML, not the skill's Markdown tables.** Commands contain `|`, which a Markdown table must escape (the skill's own example escapes it) and which agents get wrong; YAML block scalars carry a command as written, and the project already reads YAML strictly. The vocabulary (M/N ids, check, proof, waive only if) is the skill's, so the two stay readable side by side.
4. **Command checks are run by the CLI, never self-reported**, during the work (`check run`, `check done`) and again on the final tree (`packets verify`). An agent's report that tests passed is agreement, not proof; an exit status is proof. Every packet needs at least one `run` must, so every job has at least one fact that no agent's word decides.
5. **Observe checks are self-reported with an anchored evidence, and labelled as an agent's word in the report.** Rejected for the first build: a second agent (`code-validation-bdd`) confirming them. A second agent that agrees is still agreement, and it costs a run per job; honest labelling costs nothing and pushes the lead toward commands. (Open question 3.)
6. **One confirmation, of every packet at once, from a screen the CLI prints**, at the moment the person sees the list of orchestrators. The lead shows it unchanged, so what the person confirms is what is in the files, and the hash binds the two. The screen shows each job line (`good`), each must with its command (the commands run with all permissions, so the person should see them), and only the count of negotiables. Rejected: no confirmation (validation is the contract of the work, and the person is already present); one per orchestrator (more interruptions, no more information).
7. **A blocked must stops only its own orchestrator.** Orchestrators are one per feature, chosen to be independent; a must that cannot be met is usually local (a forbidden dependency, a missing API); stopping the others throws away paid work the person may want. The lead is told at once and asks the person, and one command stops the rest. Rejected: stop all on any block, which is simpler but all-or-nothing.
8. **Fitting happens at `ready`, before confirmation**, so the hash covers the fitted prompt and `start` is instant. Only `job.md` is fitted; the fixed validation text is appended after, so the improver cannot rewrite the rules.
9. **Halts only for faults the agent cannot correct in the flow** (section 8). Faulty files while authoring are refusals, so the lead is not frozen by its own typo.
10. **Attribution by environment.** `SUPER_CODE_PACKET` and `SUPER_CODE_JOB`, set by `start` and inherited by every shell the vendor runs, tie each `check` and each sub-agent run to its packet without the agent passing anything. This works for every vendor whose shell inherits the environment; Codex's `shell_environment_policy` filters only names with KEY, SECRET or TOKEN by default, which these are not. To be proven by one real run per vendor.

## 10. Open questions for the owner

1. **Negotiable semantics.** The skill counts a negotiable failed without a real blocker as an overall FAIL; your words say a failed negotiable is "not the end of the world" and work carries on. Recommended: your words, as designed (`done_with_shortfalls` with the reason shown), and ask the skill's author to align its "Overall" line.
2. **The skill's file section.** `prompt-validation` tells the agent to write Markdown to `$TMPDIR`. Recommended: ask its author to add one line: "If the caller gives a path or a format, use them." Then nothing conflicts.
3. **Independent confirmation of observe musts** by a `code-validation-bdd` agent. Recommended: not in the first build; measure how often observe musts occur and how often `verify` disagrees with the work, then decide.
4. **Orchestrators share one working tree.** A sibling's half-finished edit can fail another's `cargo test`, and that orchestrator may block wrongly. Recommended: for now, scoped commands (guidance) and the final `verify`; next, one git worktree per orchestrator, merged by the lead. This matters more to validation than anything else here.
5. **Negotiables on the confirmation screen.** Recommended: the count only, `--all` on request, to keep the one confirmation short.
6. **`code-validation-tests` and `code-validation-bdd`.** Recommended: in this step they are tools an orchestrator may start (to write the tests its musts name); a request-level validation agent is a later step.

## 11. Left out of the first build

- A system-1 lint of check vagueness. The deterministic rules of 3.3 and the person's confirmation come first; a model's judgement as a gate goes against "deterministic where it can be". It could later add warnings to the screen.
- A baseline run of every `run` check before work, to flag musts that already pass. Useful, but it can add minutes before the person sees the screen.
- A second agent confirming observe checks (open question 3), worktrees (open question 4), order between orchestrators (dependent work belongs in one orchestrator for now), automatic resume of `unfinished` packets, and editing a packet after start (stop it, edit, `ready`, `confirm`, `start --only`).

## 12. Tests

Every piece is tested by running the built binary against the fake vendors of `tests/run/support.rs`, in a new file group `tests/packets/`.

- **Fake orchestrator.** The fake vendor gains one hook: if `$FAKE_STATE/act` exists, it runs that shell script (with the inherited environment) before replaying its stream. A test's script plays the orchestrator: it writes files and calls `super-code check ...`.
- **Rules of 3.3:** one valid file accepted; one test per refusal rule, each asserting the exact message line; all faults of a file listed in one call.
- **`ready`:** fitting called once per changed `job.md` (the fake system-1 answers `{"improve":false,"reasons":[]}`); `prompt.md` written; screen text exact; hash stable for equal files and different after a one-byte edit.
- **`confirm` and `start`:** wrong hash refused; edit after confirm refused; `start` refused while halted; per packet, the fake's `stdin-<n>` holds the skills preface, `prompt.md` and the text of 6.2 verbatim with real paths, and its `env` holds the three variables; `start` returns before the runs end.
- **`check`:** `run` with `true`, `false`, a missing command, `output_has`, `output_lacks` and a timeout; `pass` refused for a `run` check and for evidence without an anchor or with a path that does not exist; `fail` refused on a must, `block` on a negotiable; `done` refused with an open must and accepted after the fix; after `block`, `check` and `run` from that packet refused; a changed `validation.yaml` gives `validation-changed` with the halt line and code.
- **Ends:** a run that ends without `done` makes the packet `unfinished`, a killed one `failed`; `wait` returns early on a block and prints 6.4; `verify` re-runs commands, and a check that passed during work but fails afterwards shows as failed on the final tree; `stop` kills the orchestrator and a sub-agent run started from its environment.
- **`watch`:** the packet fields on a running orchestrator, and a blocked packet's line after its run ended.
- **Real proof:** one small real job per proven vendor (Claude Code, Codex, Antigravity) with cheap models, to prove that the environment reaches the agent's shell and that the agent follows 6.2.

## 13. Build plan for phase 2

1. Store: tables `packet` (job, id, label, dir, status, validation and prompt hashes, confirmed hash, time and words, run id, fitting record) and `check_record` (packet, check id, level, kind, result `pass`/`fail`/`blocked`, evidence, source `cli`/`agent`, phase `work`/`done`/`verify`, run id from the environment, time; append-only, latest wins); columns `job` and `packet` on `run`. Coordinate with the halt table if it is not built by then.
2. The validation reader and the rules of 3.3, as pure functions with unit tests.
3. `packets new`, `ready` (with the entry flow's fitting code) and `confirm`.
4. `packets start`, the environment on `run` and `run --resume`, and the refusal of `run` for a blocked packet.
5. `check list`, `run`, `pass`, `fail`, `block`, `done`, with the command runner (`sh -c`, timeout, output tail).
6. Packet status at run end; `packets wait`, `verify`, `show`, `stop`.
7. The `watch` fields.
8. The halts of section 8, on the agreed halt machinery.
9. The fake vendor's `act` hook and the tests of section 12, then the real runs.
10. README: a short section on packets and validation, and the default config change of decision 2.
