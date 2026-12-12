# Prompt research archive, 8 December 2026

This research preceded the current [prompt rules](../src/config/prompt.yaml) and
[delegation audit](policy-evidence.md). The proposed YAML and instructions below
are historical drafts. In particular, a rewrite must preserve prohibitions,
required approvals, read-only scope and budgets exactly.

## How to read the evidence marks

Each finding carries one mark:

- **V**: stated by the vendor for this exact model (a vendor web page, or the vendor's own system prompt read out of the installed CLI).
- **V\***: stated by the vendor, but for the whole family, for another generation, or for a sibling model. It is used here as the best available guidance, not as proof for this model.
- **M-owner**: written in the owner's notes in `super-skills/library/agent-prompting/`. Note that several of these figures repeat Anthropic's published figures word for word (see section 2.1), so they are not always independent evidence.
- **M-study**: measured in a named study.
- **I**: my inference. Treat it as a hypothesis to measure.

## 1. Summary

### Rules that hold for every model

1. **Say the result and the evidence of done; leave the method to the agent.** Every vendor says this for its current models (Anthropic, OpenAI and Google: V/V\*). The FREEHAND study (arXiv 2612.02442, M-study) found that a long prescriptive harness prompt lowered scores and raised cost for frontier models. The Smékal study (arXiv 2608.25399, M-study) found that concrete acceptance cases matter most at low effort and hardly at all at max effort.
2. **Say whether to change things or only report.** OpenAI's Codex instructions sort every request into answer, diagnose, or change (V, read from Codex's own system prompt). Anthropic says Claude may only suggest when asked "can you suggest" (V\*). A prompt that leaves this open is the most common cause of a wrong kind of result.
3. **Tell a headless agent that nobody will answer.** Both Codex's and Antigravity's built-in prompts tell the model to stop and ask when it lacks a user choice, unless the harness marks the run as autonomous (V, read from the installed CLIs). FREEHAND recorded native Codex halting on turn 1 to ask for a file it could have worked around (M-study).
4. **Use "never" and "always" only for true limits, and give reasons.** Fable 5.2 treats "never" as absolute (V). GPT-5.6 "follows prompt contracts closely", and repeated "ask first" rules cause needless approval requests (V\*). Capitals and "CRITICAL" make Claude over-trigger (V\*).
5. **Do not add method, workflow or behaviour rules to a frontier model's prompt.** This is FREEHAND's main finding (M-study), and Anthropic and OpenAI say the same for their top models (V).
6. **Lower-tier models gain from more structure.** In FREEHAND, Claude Sonnet 5.5, GPT-6 Sol and a DeepSeek model each scored 5 to 7 points higher inside their vendor's heavy harness than in the lean one (M-study). The owner's Haiku notes and OpenAI's tier advice say the same (M-owner, V\*).

### How the three families differ

- **Claude (Claude Code).** There is a published prompting guide for each of the four models, with measured snippets (V). Effort changes behaviour a lot. Low and medium effort stop early and skip checks. High effort and above add work that nobody asked for (Sonnet), or extra review rounds (Sonnet, Fable). Prompt text that asks Claude to think harder or less is mostly ignored or harmful; effort controls thinking. Asking Claude to write out its reasoning can trigger a refusal (V).
- **GPT (Codex CLI).** None of the models that this machine's Codex offers is a frontier model. `gpt-6-luna` is the "fast and affordable" tier, and both GPT-5.6 models are marked "Legacy" (V, Codex catalog). So the FREEHAND advice to keep prompts lean applies less here, and a specific prompt helps. One fact matters most for the design: Codex's own instructions for `gpt-6-luna` say "Do not add or run tests unless the user asks you to test or verify implementation" (V). A prompt that wants the change checked must ask for the check.
- **Gemini (Antigravity, `agy`).** Google publishes model cards and thinking-level advice for Gemini 4, but no Gemini 4 prompt-style guide could be found (the one likely page did not render). The Antigravity prompting page says to state negative constraints explicitly, which is the opposite of Anthropic's "say what to do" advice (V\*). Google also says "Think very hard before answering" can help Gemini 3 and 4 (V\*), which is the opposite of the Claude advice. Whether `agy --print` runs in the autonomous mode of its built-in prompt is not documented. If it does not, the built-in prompt tells the model to ask for clarification when unsure (V, from the binary; the mode in print runs is unknown).

### Findings that most affect the design

1. Fixed appended text should be short and keyed by model and effort. A deterministic check should skip it when the prompt already contains it. For frontier models (Opus 5.5, Fable 5.2 at high and above, Gemini 4 Carbon) nothing should be appended except the stop rules that the vendor or owner measured.
2. The improver must only make the goal, the done evidence, the scope and the limits explicit, using the user's own words. It must never add method. A deterministic guard should reject an "improved" prompt that drops any path, identifier or number of the original, or that grows far beyond it.
3. The system-1 model should only report reason codes from a fixed list. The CLI should compute "improve" from the severity of those codes in the config, so that the decision stays deterministic and can be audited.
4. Lower-tier models (Haiku 5.5, `gpt-6-luna`, `gpt-5.6-luna`, Gemini 4 Hydrogen) need different checks from frontier models: one job per prompt, a stated output form, and ordered steps where order matters.

## 2. Per vendor and model

### 2.0 Models in scope

Taken from `cargo run -q -- vendors <vendor>` in this repo, `agy models`, `~/.codex/models_cache.json`, and `.scratch-vendor-runner-report.md`.

| Vendor | Model id (aliases) | Efforts | Tier (vendor's words) |
| --- | --- | --- | --- |
| claude | `claude-haiku-5-5` (`haiku`) | low to max | Small, fast |
| claude | `claude-sonnet-5-5` (`sonnet`) | low to max | Middle |
| claude | `claude-opus-5-5` (`opus`, `opusplan`) | low to max | Frontier |
| claude | `claude-fable-5-2` (`fable`) | low to max | Above Opus; costs most |
| codex | `gpt-6-luna` | low to max | "Fast and affordable model for easier tasks" |
| codex | `gpt-5.6-terra` | low to max, and `ultra` | "Legacy balanced model for agentic coding" |
| codex | `gpt-5.6-luna` | low to max | "Legacy fast model for simpler tasks" |
| codex | `gpt-reserve` | low to max | "Fast and affordable agentic coding model" (hidden in the picker) |
| codex | `codex-auto-review` | low to max | "Automatic approval review model for Codex"; not a task model |
| agy | `gemini-4-carbon` | low, medium, high | "Our strongest reasoning model" |
| agy | `gemini-4-neon` | low to xhigh | "Frontier-level intelligence with fast end-to-end task completion"; between Hydrogen and Carbon |
| agy | `gemini-4-hydrogen` | low to xhigh | "Default general-purpose model for everyday coding" |
| agy | `gemini-pro-orchestrator` (Carbon plans), `-neon` (Neon plans), `-argon` | none | Planner hands execution to Hydrogen |
| agy | `claude-opus-5-5`, `claude-sonnet-5-5` | low, medium, high | Claude models inside the Antigravity harness |

Facts about this list that the owner should know:

- OpenAI's model catalog says: "On December 2, 2026, Codex removed GPT-5.6 Sol and GPT-5.6 Terra from the model picker for most users" (https://learn.chatgpt.com/docs/models). This machine's catalog still lists `gpt-5.6-terra`, hidden and marked "Legacy". (Update, 2026-12-09: from December 23 Codex switches GPT-5.6 Sol to GPT-6.2 Sol and GPT-5.6 Terra to GPT-6.1 Terra; `code-clean-audit` is no longer a purpose.)
- OpenAI's published GPT-6 family is GPT-6 Astra (top), GPT-6.1 or 6.2 Sol, and GPT-6 Luna (https://openai.com/index/practical-guide-building-gpt-6/). This machine's Codex offers neither Astra nor Sol. (Update, 2026-12-09: OpenAI's current models are GPT-6.2 Astra, GPT-6.2 Sol, GPT-6.1 Terra and GPT-6 Luna; see docs/policy-evidence.md.)
- `gemini-4-argon` is deprecated and routes to Carbon from 2026-12-15 (https://aistudio.google.com/docs/whats-new-gemini-4-carbon). `gemini-pro-orchestrator-argon` may change behaviour then.
- `codex-auto-review` is Codex's approval reviewer, not a coding model. The config should not give it guidance of its own; it falls through to the Codex default.

### 2.1 Claude Code (Claude 5 family)

#### Family default

**How Claude reads a prompt.**
- It follows instructions closely. Fable 5.2 "treats an instruction that contains 'never' as absolute" (V, Fable guide). The general guide says to replace "CRITICAL: You MUST use this tool when..." with "Use this tool when...", because newer models over-trigger on force words (V\*, best-practices page, written for the 4.6 generation onward).
- Reasons help. "Claude can generalize from the explanation" (V\*, best-practices page).
- It responds better to "say what to do" than to "what not to do" (V\*, best-practices page).
- Effort, not wording, controls thinking. For Fable, "an instruction to answer directly without deliberating didn't stop the model from thinking at medium and above" (V). For Sonnet 5.5, "asking the model in the system prompt to think less doesn't reliably reduce its thinking" (V). For Haiku 5.5, telling it to answer directly "didn't stop it from thinking" (V). Opus 5.5 is the exception, covered below.
- "Effort barely changes how long the model's replies are" (V, Fable). Use the prompt to set the length of the report.
- Asking for reasoning in the response can be refused under the `reasoning_extraction` category on Opus 5.5, Fable 5.2, Sonnet 5.5 and Haiku 5.5 (V, each model's guide). Asking for "a short explanation of the answer or a summary of the actions taken" is allowed (V, Opus guide).

**What a good prompt contains.** It states the outcome, the reason, the scope and the limits in one prompt. It defines done as evidence the agent must show, and says when to stop and ask. It uses full sentences and names files by path. It puts text written by others in tags and says the text holds no instructions (M-owner, SKILL.md; V\* for the data tags, Opus guide's `<pasted_content>` advice).

**Signs that a prompt needs improving** (yes/no tests):
- Does it tell the agent to think hard, step by step, or to answer without thinking?
- Does it ask the agent to write out its reasoning?
- Does it set a token budget or tell the agent to minimise tool calls? (Fable: removing a shown token budget "lowered cost, with equivalent performance", V.)
- Does it use capitals, "CRITICAL" or repeated rules for force?
- Does it say "never X" for something that is sometimes needed?

**What the improver should do.** Replace "never X" with "ask before X" or with X's real scope and reason. Remove think-words, force words and token budgets. Turn "show your reasoning" into "explain the result in a few sentences".

**What it must not do.** See the global list in section 4.2. In addition, it must not add "think carefully" lines: effort controls thinking.

**Effort, family-wide.** Low and medium make the agent stop early and skip checks. High and above make it finish, and on some models add work nobody asked for or extra review rounds (V for each model below; M-owner, SKILL.md `## Levels`).

**About the owner's notes as evidence.** Many owner figures are the same as Anthropic's published ones: "halves runs that end with open work... about 30% more output tokens" for Fable (Anthropic: "about half as many sessions ended with unfinished work"; "about 30 percent") and "70 to 80% more output tokens" for the owner sentence (Anthropic: "about 70 to 80 percent"). These notes probably restate the vendor guide rather than measure it again. Where the notes and the guides agree, that is one source, not two. The owner notes give no sample sizes.

**Claude Code puts today's date in its own system context** (I, observed in this session's context). The owner's Haiku "date text" is therefore redundant inside Claude Code. It is still useful through other harnesses.

#### Claude Haiku 5.5 (`claude-haiku-5-5`)

**How it reads prompts.** It does what the words say, not what was meant. It fits one small job: classification, extraction, search, log reading, summary, or a short tool task. It is not suited to design decisions (M-owner, haiku.md). Anthropic: "Existing Claude Haiku 4.5 prompts should perform well without changes, unless they ask the model to write its reasoning in the response" (V, https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-haiku-5-5).

**What a good prompt contains.** One job; the exact form of the answer (fields, or one example in `<example>` tags); file paths to read rather than pasted text; ordered steps where order matters (M-owner). It contains no blanket "always search" rule. Anthropic measured that such a rule "made the model search on half of the prompts that needed no search" with no gain (V). Its narrower search nudge added searches on "only 0–3 percent" of prompts that needed none (V).

**Signs that a prompt needs improving:**
- Does it ask for more than one separate job?
- Does it ask for an answer without saying its form?
- Does it ask for a design decision or a judgment where a mistake is hard to see? (This is advice to route the work to a higher tier; rewording cannot fix it.)
- Does it depend on facts that change (versions, prices, rules) without asking the agent to check them?

**What the improver should do.** Split nothing (that would change the task), but put the jobs in an ordered list when there are several. State the answer's form if the user implied one. Add a line to check changing facts, but only where the task depends on them.

**By effort:**
- **low**: "With a long coding-agent system prompt at low effort, it sometimes stops early and hands the task back to the user" (V). Claude Code's system prompt is long. "At low and medium effort, Claude Haiku 5.5 sometimes reports a code change as done without running a check" (V). Append the check text and the finish text (V, M-owner). The owner adds the finish text only "IF task has more than a few steps". Because Claude Code's long system prompt is the stated trigger, this draft appends it always at low (I).
- **medium**: the vendor's default and recommended start ("Start with medium for most work, including agentic coding", V, https://platform.claude.com/docs/en/build-with-claude/effort). Going from low to medium "roughly halved" early stopping and "more than doubled the output tokens" (V). Append the check text (V, M-owner).
- **high**: nothing to append. The owner uses this level "when agent must obey each rule of brief exactly" (M-owner).
- **xhigh, max**: nothing to append. The owner says Sonnet at a lower level does this work better for the same cost (M-owner; no vendor evidence either way). The system-1 model can report this as advice.

**Sources and strength.** Vendor guide for this model (strong). Owner notes (agree with the vendor; no sample sizes). No independent study tested Haiku 5.5.

#### Claude Sonnet 5.5 (`claude-sonnet-5-5`)

**How it reads prompts** (V, https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-sonnet-5-5):
- "On agentic coding tasks at low and medium effort, the model sometimes checks in before the work is done."
- It "tends to add tests, documentation, and small supporting files ... even when you don't ask for them" at every effort level, and more at higher effort.
- At xhigh and max it "can start its own rounds of review and verification, sometimes with subagents". The vendor's line against this "cut session cost by about a third, with no change in quality" at max.
- It "can start building a presentation, report, or video when you only wanted ideas."
- At low it "sometimes reports a change as done without running a check that exercises it."

**What a good prompt contains.** Exact scope: the files the agent owns and what it leaves alone (M-owner). A clear done condition. For ideas-only tasks, an explicit "give them and stop".

**Signs that a prompt needs improving:**
- Does it ask for code changes without naming the files or area the agent may change?
- Does it ask for ideas, options or a plan without saying not to build anything?
- Does it rely on facts that change without asking to check them?

**What the improver should do.** Name the scope in the user's terms when the user implied it (for example "the parser" becomes "the parser module" only if the prompt already names it). Add the ideas-only line when the user asked only for ideas or a plan.

**By effort.** Default effort is high; "for agentic coding and multistep tool use, start at medium for well-specified tasks and move to high for harder or longer ones" (V, What's new page).
- **low**: append the finish text, the check text and the stop text.
- **medium**: append the finish text and the stop text.
- **high**: append the stop text.
- **xhigh, max**: append the stop text and the review-once text.

**Conflict with the owner's notes.** The owner adds the stop text only at high and above. Anthropic says the extra work happens "at every effort level". This draft follows the vendor and appends the stop text at every level. This should be measured: the stop text costs about 55 input tokens per run.

**FREEHAND.** Sonnet 5.5 scored 41.6% on Terminal-Bench 4 inside Claude Code against 34.9% in the lean harness (M-study). Sonnet still gains from the harness's structure, so adding short, scoped stop rules fits the evidence.

#### Claude Opus 5.5 (`claude-opus-5-5`)

**How it reads prompts** (V, https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-opus-5-5):
- It "tends to get to work quickly, and on loosely specified tasks it helps to tell the model to look through the relevant sources before acting."
- It is "responsive to instructions that name the specific kinds of early stop you want it to avoid."
- In unattended loops, a text-only end of turn is a common early stop. The vendor gives a long standing instruction naming four kinds of stop. It costs "somewhat more tool calls and output tokens per task".
- It is "highly responsive to information about elapsed time" (a line such as `elapsed 340s / 1200s`).
- It "tends to think more per turn than Claude Opus 5, especially at xhigh and max". "To get less thinking, lower the effort level first."
- For UI work, "avoid a generic AI look" does nothing; name each pattern you do not want.

**What a good prompt contains.** The outcome and its evidence ("the tests pass", "the command prints X"). Each stop that is allowed, named. For work across many apps or folders, an instruction to look at all of them before acting (V; M-owner).

**Signs that a prompt needs improving:**
- Is the task loosely specified and spread over several places, with no instruction to look before acting?
- Does a UI task ask for "no generic look" without naming the patterns to avoid?
- Does it list many method steps? (Minor for Opus. FREEHAND: Opus 5.5 scored 61.9% in the lean harness against 54.9% in Claude Code on Terminal-Bench 4, M-study.)

**What the improver should do.** Make the evidence of done explicit. Do not add steps.

**By effort.** Default is medium; "Claude Opus 5.5 at medium matches or exceeds Claude Opus 5 at high" (V).
- **low**: "Answer directly without deliberating" can reduce thinking further, but "measure quality when you add it" (V). The owner uses it only for a trivial task with one answer (M-owner). It is not a fixed append; the improver may add it only at low and only for a one-answer question.
- **all levels**: append the stops text. The owner writes "Agent that works for many minutes with no person: stops text at each level" (M-owner), and every `super-code` run is unattended. The owner's per-level table (stops text at low and medium, at high only for long tasks, nothing at xhigh and max) applies when a person is present. This is the one fixed text this draft adds to a frontier model, and it should be measured.
- **xhigh, max**: "Reserve xhigh and max for work where you've measured a quality gain" (V).

**Must not do.** It must not add "treat that answer as done": the vendor says to leave it out "for long analyses or multi-step agentic tasks" (V).

#### Claude Fable 5.2 (`claude-fable-5-2`)

**How it reads prompts** (V, https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-fable-5-2):
- It treats "never" as absolute. Write "ask for approval before deleting files" instead.
- It follows hard style limits closely; "one instruction per sentence, in 20 words or fewer" makes its prose choppy.
- A rule that listed "sending messages to people outside this conversation" as needing approval made it hold back "about half of its routine requests".
- It "pays close attention to who owns the code". The sentence "You are the owner and long-term maintainer of this codebase" raised the merging of duplicate code from under 10% of runs to about 75%, at "about 70 to 80 percent" more output tokens, with changes nobody asked for. A "no drive-by refactors" rule in the same prompt did not cancel it.
- At xhigh and max it uses subagents to review its own work. A standing "delegate" line should be removed.
- Remove a shown token budget, "answer directly" lines, and "treat that answer as done" lines.

**What a good prompt contains.** The outcome and acceptance evidence, not steps ("Agent finds method. Steps make it worse", M-owner). Narrow stop conditions ("stop if the migration fails", not "stop at first error"). Each action that needs approval, named, and routine actions that need none (M-owner, V).

**Signs that a prompt needs improving:**
- Does it give a step-by-step method rather than an outcome? (Major for Fable.)
- Does it set a hard style limit on each sentence?
- Does it tell the agent to always delegate or use subagents?
- Does it both make the agent the owner of the code and ask for minimal change?
- Does it ask the agent to treat earlier answers as done?
- Does it ask for security testing or biology research? (Advice: Fable runs cyber and bio classifiers. Opus 5.5 allows "finding vulnerabilities in source code", V.)

**What the improver should do.** Replace step lists with the outcome they serve, keeping every step that the user made a requirement (for example "use the existing migration tool"). Remove standing delegation, style limits and budgets. It must not add the ownership sentence.

**By effort.** Default is high; "You get most of the capability gain when using high effort" (V).
- **low, medium**: append the finish text. "About half as many sessions ended with unfinished work", at about 30% more output tokens (V; M-owner repeats it).
- **high, xhigh, max**: append nothing (V, M-owner).

**No independent study tested Fable 5.2.**

### 2.2 Codex CLI (GPT models)

#### Family default

**What the model already receives.** Codex sends each model a long built-in prompt, stored in `~/.codex/models_cache.json` under `model_messages.instructions_template`. `gpt-5.6-terra`, `gpt-5.6-luna` and `gpt-reserve` get the same GPT-5 text. `gpt-6-luna` gets a GPT-6 text. Both texts were read for this report (V, harness text). They say:

- GPT-5 text: requests are sorted. "Answer, explain, review, or report status" and "Diagnose" do not authorise changes ("Do not implement the fix unless the user asks for a fix"). "Change or build: implement the requested change, verify it in proportion to risk". "If completion requires ... a missing user choice that would materially change the result, stop the current turn, report the blocker, and request direction."
- GPT-6 text (`gpt-6-luna`): "bias towards action"; "The user gets very frustrated when you stop and ask"; "Do not add or run tests unless the user asks you to test or verify implementation."
- Both: the user's instruction takes precedence over skills; the agent preserves a dirty worktree, and it does not run destructive git commands unless asked.

So a prompt to Codex must say plainly which kind of request it is. For `gpt-6-luna`, it must ask for the check if a check is wanted.

**How GPT models read a prompt** (V\*, https://developers.openai.com/api/docs/guides/prompt-guidance-gpt-5p6.md, written for GPT-5.6 Sol and "the GPT-5.6 family"):
- "GPT-5-class models follow prompt contracts closely, so conflicting rules can create more instability than missing detail."
- "Use ALWAYS, NEVER, must, and only for true invariants."
- "Repeating instructions such as 'ask first,' 'do not mutate,' or 'wait for approval' can cause unnecessary approval requests for safe, expected actions."
- Leaner system prompts gave "roughly 10–15%" better scores, "41–66%" fewer tokens and "33–67%" lower cost in internal coding-agent evals, which OpenAI calls "directional".
- "Describe the destination rather than prescribing every step."
- GPT-5.6 "tends to be more concise by default". A bare "Be concise" "can sometimes make responses too brief".
- "Before raising effort", check whether the prompt is missing "a success criterion, dependency rule, tool-routing rule, or verification loop."
- In pro mode, do not ask the model to "think harder" (V\*). No OpenAI page says a "think step by step" line helps or hurts in Codex.

**Tier advice** (V\*, GPT-6 family): "Guidance that helps Sol or Luna may overconstrain GPT-6 Astra" (https://developers.openai.com/blog/rethinking-skills-and-prompts-for-gpt-6-astra). Luna is for "focused tasks at scale and everyday, repeated work with a clear goal" (https://openai.com/index/practical-guide-building-gpt-6/). "Previous models needed encouragement to run tests and check their work. GPT-6 Astra does that on its own" (blog). Lower tiers therefore still need the check named.

**FREEHAND and Codex** (M-study, arXiv 2612.02442, 2026-12-01):
- With the Codex system prompt swapped into the lean harness, one benign biology task was refused on turn 1 in 10 of 10 runs, against 10 of 10 passes without it. The passage does not name the model; the paper's other ablations use GPT-6 Astra.
- Native Codex halted on turn 1 in 3 of 3 runs to ask for a PDF that returned HTTP 403, when public data could have been used.
- GPT-6 Sol, a lower tier, scored 34.9% inside Codex against 29.2% in the lean harness.
- These results are about Codex's system prompt, not about user prompts. None of the models this machine offers was tested.

**What a good prompt contains.** The kind of request (change, or only report). The destination and the success criteria. The check to run and what it must show. What may proceed without asking (OpenAI: "Set decision boundaries", V\*). The form of the final report if it matters.

**Signs that a prompt needs improving:**
- Does it repeat "ask first", "wait for approval" or "do not change anything" for ordinary work inside the task's scope?
- Does it say only "be concise" or "keep it short", with no stated length?
- Does it tell the model to think harder or step by step?
- (Global tests also apply: mode unclear, no done evidence, expects a reply.)

**What the improver should do.** State the request type in one sentence using the user's verb. State the success criterion that the user's goal implies. Remove repeated approval rules for in-scope work, and keep one statement of any real limit.

**Fixed text.** Every Codex run gets the headless text (section 3.3, `headless_codex`, about 65 tokens). Basis: the Codex built-in prompt's "stop the current turn ... request direction" rule (V), FREEHAND's recorded halt (M-study), and OpenAI's own GPT-6.2 completion snippet, which tells the model to make "reasonable, reversible assumptions" and stop only for scope change, a blocker or an irreversible action (V\*, https://developers.openai.com/api/docs/guides/prompt-guidance). Whether it lowers the rate of runs that end in a question is not measured (I).

**By effort** (V\*, GPT-6 family guide): "Low: Routine tasks, such as extracting facts or making small edits." "Medium: Work requiring judgment." "High: Difficult debugging, deeper analysis, or careful review." "Extra high / Max: Test where supported when High falls short." "Higher reasoning effort can help the model stick with a long-running task through the final checks" (V\*, Codex guide for GPT-6.2). No OpenAI page says how the prompt text should change with effort.
- **low**: the Smékal study found that removing concrete acceptance cases cost 20.1% more turns at low effort, 4.5% at high and 2.1% at max (M-study, one model, Kimi K3). This draft adds a minor check at low for all vendors: does a behaviour change lack a concrete example of input and expected result? (I, from that study.)

#### `gpt-6-luna`

- Tier: "Fast and affordable model for easier tasks" (V, catalog). OpenAI's catalog says Luna "starts at High" effort; this machine's catalog gives `default_reasoning_level: medium`. The sources conflict, and `super-code` states the effort anyway.
- Its Codex prompt says not to run tests unless asked (V). **Sign:** Does the prompt ask for a code change without asking for any check of it? (Major.) **Fixed text:** `verify_codex` (about 30 tokens). This is a policy choice for the owner: it reverses a default that OpenAI set in the harness. It does not add a requirement to the product; it asks for evidence of the user's own requirement.
- As a lower tier, it gains from one job per prompt and a stated output form (V\* tier advice; M-study FREEHAND lower-tier result for GPT-6 Sol; I for Luna itself).

#### `gpt-5.6-terra`, `gpt-5.6-luna`, `gpt-reserve`

- These share the GPT-5 built-in prompt (V, catalog). It tells the model to "verify it in proportion to risk" on change requests, so no verify text is needed.
- GPT-5.6 guide applies (V\*). It gives no Terra- or Luna-specific advice. `gpt-reserve` is in no OpenAI page that was found; it uses the Codex default.
- `gpt-5.6-luna` is the fast tier, so it gets the same lower-tier checks as `gpt-6-luna` (I).
- `gpt-5.6-terra` with `ultra`: "Maximum reasoning with automatic task delegation" (V, catalog). `super-code` cannot request `ultra`, so no entry is needed.

### 2.3 Antigravity (`agy`, Gemini 4)

#### Family default

**What the model already receives** (V, template text read from the installed binary `~/.local/bin/agy` with `strings`):
- The user's request is wrapped in `<USER_REQUEST>` tags.
- In autonomous mode: "The USER is not available to respond to questions or requests for approval. Work autonomously." and "If you're unsure about details, make your best judgement rather than asking the user."
- Otherwise: "If you're unsure about the user's intent, ask for clarification rather than making assumptions."
- Which branch `agy --print --dangerously-skip-permissions` uses is not documented (unknown). The headless docs say "There is no interactive prompt in headless mode" (V, https://antigravity.google/docs/cli/headless/). The headless text is therefore appended to every `agy` run (I). It repeats the binary's own autonomous wording, so it cannot conflict with the harness.

**How Gemini reads a prompt:**
- "Good prompting is clear technical writing. State the goal, constraints, and definition of done up front." A task prompt has four parts: goal, scope and inputs, constraints, and verification. "State negative constraints explicitly." "Show one concrete example for custom formats." "End prompts with a runnable check." (V\*, https://antigravity.google/docs/learn/prompting/; no model named.)
- Be "precise and direct". Use one delimiter style. Put constraints, persona and output format at the start, put long context first, and put the question at the very end. (V\*, Gemini 3 section of https://aistudio.google.com/docs/prompting-strategies.)
- "It's generally not necessary to have the model outline, plan, or detail reasoning steps in the returned response itself." "Think very hard before answering" "can improve performance, though at the cost of extra thinking tokens" (V\*, Gemini 3 and 4 series). This is the opposite of the Claude advice, so the think-words check is not applied to Gemini.
- Remove `temperature`, `top_p` and `top_k`; Gemini 4 ignores them (V). This does not affect `agy` prompts.
- Standing conventions belong in `AGENTS.md`, `GEMINI.md` or `.agents/rules/*.md`, not in each prompt (V\*, Antigravity rules page).

**Conflict across vendors.** Antigravity says "State negative constraints explicitly". Anthropic says to say what to do instead of what not to do. The owner's general checklist follows Anthropic. The config therefore keeps negative-constraint checks out of the `agy` entries.

**Signs that a prompt needs improving:**
- Does it ask for a custom output format without one example?
- Does it ask the agent to write out its reasoning or plan in the answer? (Minor; it wastes output.)
- (Global tests apply, and "no done evidence" matters most: "End prompts with a runnable check", V\*.)

**What the improver should do.** Put the constraints and the output format first and the task last, when the prompt includes long context. Turn the user's done condition into a runnable check if the user named a command.

**By effort** (V, AI Studio model pages):
- Neon and Hydrogen: low is "still capable on agentic tasks"; medium is for interactive coding; high is the API default and "recommended default for most tasks, including complex coding, agentic execution"; xhigh is for "hard, multi-step" problems where high falls short.
- Carbon: medium is the default and is "recommended for most tasks"; at low, "quality can drop on hard tasks"; high is the top.
- Antigravity's own docs show Medium as the default for Neon and Hydrogen, which conflicts with the API default of high (V, both). `super-code` always states the effort, so this does not matter for lookup.
- No Google page says how prompt text should change with thinking level.

#### `gemini-4-carbon`

- Tier: strongest reasoning, "built for sustained agentic workflows", "multi-hour background runs" (V). "Runs deeper build-and-verify loops ... checking fixes against tests" (V, vendor claim).
- FREEHAND: Carbon scored 57.1% in the lean harness against 49.5% in Gemini CLI on Terminal-Bench 4 (M-study). Treat it as a frontier model: keep the prompt lean, and give no steps (minor check).

#### `gemini-4-neon`

- Tier: frontier, between Hydrogen and Carbon; for "multi-file refactoring, repository-wide debugging" (V). It "reduces agentic overreach and under-service" (V, vendor claim, no number).
- No prompt-style evidence beyond the family default.

#### `gemini-4-hydrogen`

- Tier: everyday coding, "parallel worker subagents" (V). It "cuts fabricated claims by more than 5x compared to Gemini 3.8 Flash by flagging missing context instead of guessing" (V, vendor claim). In a headless run, flagging missing context can end the run with a question, so the headless text matters most here (I).
- xhigh "can cause overthinking on simpler prompts" (V). This is advice to lower the effort, not a reason to reword.
- As a lower tier, it gets the one-job check (I, from FREEHAND's lower-tier result for other vendors).

#### Orchestrator models

- Each message "starts with a read-only planning phase"; the planner hands execution to Hydrogen and takes control back on friction, for example "a verification step that fails twice" (V, https://antigravity.google/docs/models/).
- The planner writes the method, so the prompt should give the goal, the scope and the check, and no steps (I). `--effort` does not apply.

#### Claude models inside `agy`

- `claude-opus-5-5` and `claude-sonnet-5-5` are the Claude models inside Antigravity's harness. The Claude model guidance applies to the model, and the `agy` headless text applies to the harness (I). No source tested this pairing.

## 3. Proposed `config-prompt.yaml`

(Update, 2026-12-09: the shipped file now keys the lines that hold for a model family, GPT, Gemini or Claude, by the model id under `families`, so that they reach the model through every vendor's CLI. `headless_codex` and `headless_agy` became one `no_person` text, `verify_codex` is part of `done_gpt`, and every sub-agent gets `outlet` last. The draft below is the earlier design; docs/policy-evidence.md gives the evidence for the change.)

### 3.1 Shape and resolution rules

The file has five top-level keys: `version`, `texts` (fixed append texts by id), `default` (applies to every lookup), `vendors`, and `severity` (what each severity means).

Each layer may set:
- `checks`: a map from check id to `[severity, yes/no test]`. Only this field goes to the system-1 model.
- `guide`: short prose for the improver about how the model reads prompts.
- `never`: a map from id to a short rule the improver must not break, in addition to the fixed global rules.
- `append`: a list of `texts` ids to append, in order.

**Lookup of (vendor, model, effort), step by step. It never fails.**

1. **Vendor.** Lowercase it. If it is a key of `vendors`, use it. Otherwise use only `default`, with `append: []`, and record the resolution as `default`.
2. **Model.** Lowercase it and trim it. Remove a trailing `[1m]`. For `agy`, if the id ends in `-low`, `-medium`, `-high`, `-xhigh` or `-max`, remove that suffix; if no effort was given, use the suffix as the effort. Map the result through the vendor's `aliases`. If it is then a key of the vendor's `models`, use that entry. Otherwise use no model entry; the vendor default applies.
3. **Effort.** Lowercase it. An effort that a layer does not list adds nothing from that layer.
4. **Layers, merged in this order:** `default.base`, `default.effort[e]`, `vendor.base`, `vendor.effort[e]`, then the model's `like` target (that vendor's `base` and that model's `base` only, never its `effort` or `append`), then `model.base`, then `model.effort[e]`.
5. **Merging.** `checks` and `never` merge by key; a later layer replaces a key, and `null` removes it. `guide` strings are joined in layer order with one space. `append` is replaced by the latest layer that sets it.
6. **Result.** The lookup returns the merged `checks`, `guide`, `never` and `append`, plus a `resolved` string such as `claude/claude-opus-5-5/high`, `codex/(default)/low` or `default`. `super-code` should store `resolved` with the run.

**Appending fixed text.** It is appended after improvement and before the skills preface, separated by a blank line. Each text is skipped if the prompt already contains its first sentence exactly, so a text is never added twice. For Claude Code, `--append-system-prompt` is an alternative, which Anthropic recommends for its stop instruction ("at the end of the system prompt from the first request", V). Whether Codex has an equal flag was not checked.

**Cost.** The system-1 call receives only `checks` and the prompt. A resolved entry has 10 to 17 checks of about 20 tokens each: about 250 to 350 tokens plus the fixed system-1 instruction. `guide` and `never` go only to the improver.

### 3.2 Severity

- `major`: if any major check fires, the prompt needs improving.
- `minor`: reported, and fixed if the improver runs anyway; it does not trigger improvement alone.
- `advice`: reported to the caller (for example "use a different model or effort"); it never triggers improvement, and the improver does not act on it.

### 3.3 Draft content

```yaml
version: 1

severity:
  major: "triggers improvement"
  minor: "fixed only when improvement runs for a major reason"
  advice: "reported to the caller; never triggers or changes the prompt"

texts:
  check: >-
    Before you report, run a real check of your result: run the test or the
    command, or read the file that you wrote. Report what you ran and what it
    showed. If you could not check something, say so.
  finish_haiku: >-
    Work until every item of the task is done. A partial result with a list of
    what is left is not a finished task. Stop before the end only if you need a
    decision or an approval that this task does not give.
  finish_sonnet: >-
    Keep working until everything in this task is done and checked. Do not stop
    to ask whether to continue. Stop early only for a decision or an approval
    that this task does not give.
  scope_stop: >-
    When the work in this task is done and checked, stop and report. Add nothing
    that the task does not ask for: no extra tests, documents, or clean-up. If
    you see other work that is worth doing, name it in your report.
  review_once: >-
    Check your work one time. Do not start extra rounds of review, and do not
    start reviewer sub-agents, unless this task asks for them.
  stops_opus: >-
    This run has no person to answer you. Do not stop to ask whether to
    continue, to report progress, to offer options, or because the task is
    large. Stop only when the acceptance evidence passes, or when you need a
    decision or an approval that this task does not give.
  finish_fable: >-
    Do not end your turn while work that this task asks for is still open. Work
    through ordinary obstacles such as errors, timeouts, and empty results: find
    the cause and try another way. Stop before the end only when you need a
    decision or an approval that this task does not give, or when something was
    blocked on purpose. Ask for approval before each action that this task says
    needs approval.
  headless_codex: >-
    No person will answer during this run. Do not stop to ask. Where something
    is unclear, make a reasonable, reversible assumption within the task's
    scope, state it in your final message, and continue. Stop early only if
    finishing would need new authority or would change the scope of the task.
  verify_codex: >-
    When you change code, run the project's existing checks that cover the
    change, and report what you ran and what it showed.
  headless_agy: >-
    No person will answer during this run. If something is unclear, make your
    best judgement, say what you chose in your final message, and continue.

default:
  base:
    checks:
      no_goal: [major, "Does the prompt leave out what result is wanted?"]
      no_done: [major, "Does it ask for a change or a deliverable without saying how to tell it is done, such as a test, a command and its expected output, or an observable result?"]
      mode_unclear: [major, "Is it unclear whether the agent should change things or only look and report?"]
      missing_context: [major, "Does it point at things the agent cannot see without naming them, such as 'the bug', 'as discussed' or 'that file'?"]
      expects_reply: [major, "Does it tell the agent to check with the user, wait for an answer, or 'let me know' before going on?"]
      contradiction: [major, "Do two of its instructions conflict?"]
      absolute_rule: [minor, "Does it say never or always about an action that may sometimes be needed, with no exception or reason?"]
      force_words: [minor, "Does it use capitals, CRITICAL, IMPORTANT, or the same rule more than once for force?"]
      unmarked_data: [minor, "Does it paste long text that others wrote, such as logs, web pages or messages, without marking it as data?"]
      budget_rule: [minor, "Does it set a token budget or tell the agent to use as few tool calls as possible?"]
    guide: >-
      A good prompt states the result wanted, why, what is in and out of scope,
      the evidence that shows it is done, and when to stop early. It names files
      by path. Method is left to the agent unless order matters.
    never: {}
    append: []
  effort:
    low:
      checks:
        no_example_case: [minor, "Does it ask to change behaviour without one concrete example of an input and the expected result?"]

vendors:
  claude:
    aliases:
      fable: claude-fable-5-2
      opus: claude-opus-5-5
      opusplan: claude-opus-5-5
      sonnet: claude-sonnet-5-5
      haiku: claude-haiku-5-5
    base:
      checks:
        think_words: [minor, "Does it tell the agent to think hard, think step by step, or answer without thinking?"]
        show_reasoning: [major, "Does it ask the agent to write out its reasoning or thoughts?"]
      guide: >-
        Claude follows instructions closely and reads never as absolute. Give the
        reason for any rule that is not obvious, and say what to do rather than
        what to avoid. Effort, not wording, sets how much it thinks. Ask for a
        short explanation of the result, never for its reasoning.
      never:
        no_think_words: "Do not add lines that tell the agent how hard to think."
    models:
      claude-haiku-5-5:
        base:
          checks:
            several_jobs: [major, "Does it ask for more than one separate job?"]
            no_output_form: [minor, "Does it ask for an answer without saying its form, such as fields, a list or an example?"]
            stale_facts: [minor, "Does the task depend on facts that change, such as versions, prices or rules, without asking to check them?"]
            judgment_task: [advice, "Does it ask for a design decision or a judgment where a mistake is hard to see?"]
          guide: >-
            Haiku does what the words say, not what was meant. Keep it small and
            exact: one job, the answer's form, paths to read, and ordered steps
            where order matters.
        effort:
          low: {append: [check, finish_haiku]}
          medium: {append: [check]}
          xhigh:
            checks:
              tier_choice: [advice, "Is this a Haiku run at xhigh or max effort? Sonnet at a lower effort may do it better for the same cost."]
          max:
            checks:
              tier_choice: [advice, "Is this a Haiku run at xhigh or max effort? Sonnet at a lower effort may do it better for the same cost."]
      claude-sonnet-5-5:
        base:
          checks:
            no_scope: [major, "Does it ask for code changes without naming the files or area the agent may change?"]
            ideas_unmarked: [major, "Does it ask for ideas, options or a plan without saying not to build anything?"]
            stale_facts: [minor, "Does the task depend on facts that change, such as versions, prices or rules, without asking to check them?"]
          guide: >-
            Sonnet adds tests, documents and files nobody asked for, and may start
            building when only ideas were wanted. State the scope exactly. For
            ideas or a plan, say to give them and stop.
          append: [scope_stop]
        effort:
          low: {append: [finish_sonnet, check, scope_stop]}
          medium: {append: [finish_sonnet, scope_stop]}
          xhigh: {append: [scope_stop, review_once]}
          max: {append: [scope_stop, review_once]}
      claude-opus-5-5:
        base:
          checks:
            look_first: [minor, "Is the task spread over several places or loosely specified, with no instruction to look through the relevant sources before acting?"]
            vague_ui: [minor, "Does a visual or UI task ask for 'no generic look' without naming the patterns to avoid?"]
            method_list: [minor, "Does it prescribe a list of method steps where the user's goal would do?"]
          guide: >-
            Opus gets to work quickly and obeys named stops. Define done as
            evidence. Do not add steps or "treat that answer as done".
          append: [stops_opus]
      claude-fable-5-2:
        base:
          checks:
            method_list: [major, "Does it prescribe a list of method steps where the user's goal would do?"]
            style_limit: [minor, "Does it set a hard limit on each sentence, such as a word count?"]
            standing_delegation: [minor, "Does it tell the agent to always delegate or always use subagents?"]
            owner_and_minimal: [minor, "Does it both make the agent the owner of the code and ask for minimal change?"]
            treat_done: [minor, "Does it tell the agent to treat earlier answers as done?"]
            refusal_risk: [advice, "Does it ask for security testing, exploit work or biology research?"]
          guide: >-
            Fable finds its own method; steps make it worse. Give the outcome,
            the acceptance evidence, narrow stop conditions, and each action that
            needs approval. Never as a rule is absolute to it: write ask before.
          never:
            no_owner_sentence: "Do not add a sentence that makes the agent the owner or maintainer of the code."
        effort:
          low: {append: [finish_fable]}
          medium: {append: [finish_fable]}

  codex:
    aliases: {}
    base:
      checks:
        approval_heavy: [major, "Does it repeat 'ask first', 'wait for approval' or 'do not change anything' for ordinary work inside the task?"]
        bare_concise: [minor, "Does it say only 'be concise' or 'keep it short', with no stated length?"]
        think_words: [minor, "Does it tell the agent to think harder or think step by step?"]
      guide: >-
        GPT reads the prompt as a contract; conflicting rules hurt more than gaps.
        Say whether to change or only report, give the destination and success
        criteria rather than steps, and say what may proceed without asking. Use
        must or never only for true limits.
      append: [headless_codex]
    models:
      gpt-6-luna:
        base:
          checks:
            no_verify: [major, "Does it ask for a code change without asking the agent to run any check of it?"]
            several_jobs: [minor, "Does it ask for more than one separate job?"]
            no_output_form: [minor, "Does it ask for an answer without saying its form?"]
          guide: >-
            Luna is the fast tier for focused tasks with a clear goal; a specific
            prompt helps it. Its Codex instructions say not to run tests unless
            asked, so the prompt must ask for the check it wants.
          append: [headless_codex, verify_codex]
      gpt-5.6-luna:
        base:
          checks:
            several_jobs: [minor, "Does it ask for more than one separate job?"]
            no_output_form: [minor, "Does it ask for an answer without saying its form?"]
          guide: "Legacy fast tier: one focused job with a clear goal and a stated output form."
      gpt-5.6-terra:
        base:
          guide: "Legacy balanced tier. Lean prompts did better than long ones on GPT-5.6."
      # gpt-reserve and codex-auto-review: no evidence; they use the Codex default.

  agy:
    aliases: {}
    base:
      checks:
        format_no_example: [minor, "Does it ask for a custom output format without one example?"]
        reasoning_in_answer: [minor, "Does it ask the agent to write out its reasoning or plan in the answer?"]
      guide: >-
        Gemini wants precise, direct prompts: constraints and output format at
        the start, long context next, the task last. State negative constraints
        explicitly. End with a runnable check.
      append: [headless_agy]
    models:
      gemini-4-carbon:
        base:
          checks:
            method_list: [minor, "Does it prescribe a list of method steps where the user's goal would do?"]
          guide: "Carbon is the strongest tier and runs its own build-and-verify loops; keep the prompt lean."
      gemini-4-neon:
        base:
          guide: "Neon is the frontier middle tier for multi-file work."
      gemini-4-hydrogen:
        base:
          checks:
            several_jobs: [minor, "Does it ask for more than one separate job?"]
          guide: "Hydrogen is the everyday tier; it flags missing context rather than guessing, so name what it needs."
        effort:
          xhigh:
            checks:
              overthink: [advice, "Is this a simple, single-step task? xhigh can overthink it."]
      gemini-pro-orchestrator:
        base: &orchestrator
          checks:
            method_list: [minor, "Does it prescribe a list of method steps where the user's goal would do?"]
          guide: "A planner writes the method; give the goal, the scope and the check, not steps."
      gemini-pro-orchestrator-neon: {base: *orchestrator}
      gemini-pro-orchestrator-argon: {base: *orchestrator}
      claude-opus-5-5:
        like: claude/claude-opus-5-5
        base: {append: [headless_agy, stops_opus]}
      claude-sonnet-5-5:
        like: claude/claude-sonnet-5-5
        base: {append: [headless_agy, scope_stop]}
```

Approximate costs of the fixed texts, in input tokens per run: `check` 50, `finish_haiku` 55, `finish_sonnet` 45, `scope_stop` 55, `review_once` 30, `stops_opus` 65, `finish_fable` 90, `headless_codex` 65, `verify_codex` 30, `headless_agy` 35. The output effects that were measured: `finish_fable` about +30% output tokens (V); Haiku from low to medium effort more than doubled output (V, an effort change, not a text); `stops_opus` "somewhat more tool calls and output tokens" (V); `review_once` at Sonnet max cut session cost by about a third (V). The others are not measured.

**Unknown vendor.** The lookup returns `default` only (the global checks and `guide`, no `never` additions, `append: []`) with `resolved: default`. Nothing is appended, because nothing is known about that harness.

**Unknown model of a known vendor.** The vendor default applies, including its `append` (for example `headless_codex` for any Codex model). `resolved` reads `codex/(default)/medium`.

## 4. System-1 decision and improver instruction

### 4.1 JSON Schema for the system-1 decision

`super-code` should build the `enum` for each call from the ids in the resolved `checks`, so that the small model can only name checks that apply.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "PromptCheck",
  "type": "object",
  "additionalProperties": false,
  "required": ["improve", "reasons"],
  "properties": {
    "improve": {
      "type": "boolean",
      "description": "True if at least one major check applies."
    },
    "reasons": {
      "type": "array",
      "uniqueItems": true,
      "maxItems": 6,
      "items": {
        "type": "string",
        "enum": ["no_goal", "no_done", "mode_unclear", "missing_context", "expects_reply", "contradiction", "absolute_rule", "force_words", "unmarked_data", "budget_rule", "no_example_case", "think_words", "show_reasoning", "several_jobs", "no_output_form", "stale_facts", "judgment_task", "tier_choice", "no_scope", "ideas_unmarked", "look_first", "vague_ui", "method_list", "style_limit", "standing_delegation", "owner_and_minimal", "treat_done", "refusal_risk", "approval_heavy", "bare_concise", "no_verify", "format_no_example", "reasoning_in_answer", "overthink"]
      }
    }
  }
}
```

The full list above is the union over the draft file. `super-code` should then:
1. Drop any reason not in the resolved checks.
2. Compute `improve` itself as "any remaining reason is `major`", and log a disagreement with the model's own boolean. The model's boolean is kept only for that audit.
3. Pass `advice` reasons to the caller as warnings.

Proposed fixed instruction for the system-1 model (about 90 tokens, plus the checks):

> You check a task prompt that will be sent to a coding agent which runs with no person to answer it. Below are checks, each an id and a yes/no question. Answer each question from the prompt's text alone. List the id of every check whose answer is yes. Do not guess about files or facts you cannot see. Set improve to true only if a listed id is marked major. Reply only with JSON that matches the schema.

### 4.2 Fixed instruction for the improver

Given the resolved `guide`, `never`, the fired checks with their questions, and the original prompt:

> You rewrite a task prompt for a coding agent that runs with no person to answer it. The guidance describes how the receiving model reads prompts. Fix only the findings listed.
>
> Keep every fact, requirement, constraint, name, path, command, number and scope limit of the original, in the user's words where possible. Do not add a requirement, feature, file, test to write, dependency or limit that the user did not state. Do not remove a safety or approval limit. Do not add method or steps unless the guidance says this model needs them and the order comes from the user. Do not add the fixed texts that super-code appends.
>
> You may: state the goal and the evidence of done in terms the user already gave; say whether to change things or only report, when the user's words show which; mark pasted text as data; replace "never X" with "ask before X" when X is sometimes needed; remove force words, repetition, thinking instructions and token budgets; turn a question to the user into an assumption the agent must state.
>
> If a finding cannot be fixed without inventing facts, leave it and list it as unresolved. Keep the result short: no longer than needed to fix the findings.
>
> Reply with JSON: `{"prompt": string, "changes": [string], "unresolved": [string]}`.

**Deterministic guard after the improver** (I). `super-code` should keep the original prompt and record the reason if any of these is true:
- A path, URL, backticked token or number in the original is missing from the improved prompt.
- The improved prompt is longer than twice the original plus 150 words.
- The improved prompt contains one of the fixed `texts`.

`super-code` should store the original prompt, the reasons, the improved prompt and the guard result with each run, so the effect can be measured from the store.

## 5. What could not be established, and what to measure

### Not established

- **Gemini 4 prompt style.** No official Gemini 4 prompt-writing guide was found. The Carbon "Developer guide" (https://aistudio.google.com/learn/gemini-4-carbon-developer-guide) returned an empty app shell. The Gemini rules in this file come from Antigravity's model-neutral page and a Gemini 3 section.
- **Whether `agy --print` runs as autonomous.** The binary holds both branches. The headless text is appended on the inference that it does not, or that a second statement does no harm.
- **`gpt-reserve`, and Terra or Luna specifically.** No OpenAI page names `gpt-reserve`. The GPT-5.6 guide is written for Sol and "the GPT-5.6 family". No OpenAI page gives prompt advice by reasoning effort.
- **The default effort of `gpt-6-luna`.** OpenAI's catalog says High; the local catalog says medium.
- **Effort effects on prompt text for GPT and Gemini.** The only effort-by-prompt measurement found is Smékal's, on Kimi K3, which is none of these models.
- **FREEHAND's scope.** It changed the vendor system prompt and the tools together, and it did not test user prompts. Its ALE drop was significant (p = 0.016) but its Terminal-Bench 4 drop was not (p = 0.428), per the paper's appendix summary. It did not test Haiku 5.5, Fable 5.2, any Luna model, Neon or Hydrogen. The 10-of-10 refusal passage does not name the model. It is a single preprint, written by the authors of the harness it favours.
- **The owner's notes.** They give no sample sizes, and several figures repeat Anthropic's. Their independent weight is unclear.
- **Claude models inside `agy`.** Nothing tested whether Claude guidance carries over to Antigravity's harness.

### Contradictions with the owner's notes

- **Sonnet stop text.** Anthropic says Sonnet 5.5 adds unrequested work "at every effort level"; the owner adds the stop text only at high and above. This draft follows Anthropic.
- **Haiku finish text at low.** The owner adds it only for longer tasks. Anthropic ties early stopping to "a long coding-agent system prompt at low effort", which Claude Code always has. This draft appends it at low always.
- **Opus stops text by level.** The owner's table drops it at xhigh and max, but the owner's unattended rule adds it "at each level". `super-code` runs are unattended, so this draft appends it at every level.
- **Negative constraints.** The owner's general rule ("say what to do, not what to avoid") matches Anthropic but not Antigravity, which says to state negative constraints. It should not be applied to `agy` prompts.
- **Date text.** Claude Code already supplies the date, so the owner's Haiku date text is redundant there.
- **Tier names.** The owner names the model tiers `low`, `medium`, `high` and `xhigh`, the same words as the effort levels. The config keys models by id to avoid that collision.

### Worth measuring with `super-code`'s own store

1. For each (model, effort) with an `append`: the same fixed task set with and without it. Measure the share of runs that end with work still open, the share that end in a question, and output tokens and cost. Start with `stops_opus`, `scope_stop` at Sonnet medium, and `headless_codex`.
2. For `gpt-6-luna`: how often it runs any check when the prompt does not ask for one, with and without `verify_codex`.
3. For `agy --print`: a deliberately ambiguous prompt, run 10 times with and without `headless_agy`. Count runs that end in a question.
4. System-1 accuracy: label 100 real prompts by hand, and measure the false-positive rate of `improve` per model. A false positive costs an improver call and risks a worse prompt.
5. Improver harm: on prompts that system-1 passed, run the original and a forced "improved" version. If the improved version does worse on frontier models, the improver is adding method.
6. Haiku at xhigh or max against Sonnet at low or medium on the same tasks, to test the owner's routing claim.

## Sources

Vendor, Anthropic (all read 2026-12-08; written for the named Claude 5 models):
- https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-fable-5-2.md
- https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-opus-5-5.md
- https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-sonnet-5-5
- https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-haiku-5-5
- https://platform.claude.com/docs/en/build-with-claude/effort
- https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices.md (current models, with some sections written for the 4.6 generation)
- https://platform.claude.com/docs/en/models/sonnet-5-5/whats-new-sonnet-5-5.md, and the migration guides for Sonnet 5.5, Haiku 5.5 and Opus 5.5 under https://platform.claude.com/docs/en/models/

Vendor, OpenAI:
- `~/.codex/models_cache.json`, `model_messages.instructions_template` for each model (the Codex built-in prompt; GPT-5 text for the 5.6 models and `gpt-reserve`, GPT-6 text for `gpt-6-luna`)
- https://developers.openai.com/api/docs/guides/prompt-guidance-gpt-5p6.md (GPT-5.6 Sol and family)
- https://developers.openai.com/api/docs/guides/prompt-guidance (GPT-6.2 Astra and Sol)
- https://developers.openai.com/blog/rethinking-skills-and-prompts-for-gpt-6-astra (GPT-6 Astra)
- https://openai.com/index/practical-guide-building-gpt-6/ (GPT-6 family, dated 2026-10-02)
- https://learn.chatgpt.com/guides/prompting-gpt-6-2-astra.md, https://learn.chatgpt.com/docs/prompting, https://learn.chatgpt.com/docs/models

Vendor, Google:
- Template text in the installed binary `~/.local/bin/agy` (version 1.5.26), read with `strings`
- https://antigravity.google/docs/learn/prompting/, https://antigravity.google/docs/cli/headless/, https://antigravity.google/docs/cli/modes/, https://antigravity.google/docs/models/, https://antigravity.google/docs/rules/
- https://aistudio.google.com/docs/whats-new-gemini-4-neon, https://aistudio.google.com/docs/whats-new-gemini-4-carbon, https://aistudio.google.com/docs/whats-new-gemini-4-hydrogen, https://aistudio.google.com/docs/choosing-a-model, https://aistudio.google.com/docs/thinking, https://aistudio.google.com/docs/prompting-strategies (Gemini 3 section)
- https://antigravity.google/blog/gemini-4-neon-in-google-antigravity (2026-11-18)
- Third-party, not relied on: https://promptessor.com/blog/gemini-4-neon-prompting-guide

Owner:
- super-skills `library/agent-prompting/`: SKILL.md, haiku.md, sonnet.md, opus.md, fable.md

Studies:
- Zeng et al., "Freehand: The Bitter Lesson Comes to Agent Harnesses", arXiv 2612.02442, 2026-12-01 (preprint)
- Smékal, "Can your AI agent be cheaper? Investigating the effects of task specifications on token spend in agentic coding tasks", arXiv 2608.25399, 2026-08-26 (preprint; Kimi K3 only)
- Gloaguen et al., "Evaluating AGENTS.md", arXiv 2602.11988, v3 2026-09-29 (Sonnet 4.5, GPT-5.2, GPT-5.1 mini, Qwen3-30B; context files did not raise success and cost over 20% more)

Local:
- the runner build report (not in the repo); `cargo run -q -- vendors claude|codex|agy`; `agy models`
