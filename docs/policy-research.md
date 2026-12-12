# Delegation research archive, 9 December 2026

This is the research behind the earlier policy. The [current audit](policy-evidence.md)
supersedes the model defaults, operational claims and routing guidance below.
The original source numbers are preserved at the end for reproducibility.

Strength: **strong** = several studies or a vendor's own measurements agree, on current coding agents; **moderate** = one good study, or vendor guidance without numbers; **weak** = a small or indirect study; **judgement** = no study settles it.

Most 2026 papers are preprints on few tasks: read their effect sizes as a direction.

## Choose

**Several agents buy time, not quality.** A five-agent team reached one agent's score sooner and at higher cost; teams scored higher only by spending more tokens [S1]. Kim et al., 260 configurations, three model families: multi-agent designs were 2 to 15% worse on SWE-bench Verified, and gains shrank once one agent passed about 45% [S2]. OpenAI, Google and GitHub all say to start with one agent. Strong.

1. **`harnessed`** for many small, alike jobs that a program checks. Anthropic: Haiku suits "high-volume ... work with checkable outputs"; on coding, Haiku subagents were no better than lowering the effort of the larger model [S3]. OpenAI says the same of Luna. Moderate.
2. **`fan-out`** only for parts that share no files, each with its own check, at most 5. Sixteen agents on one task fixed the same bug and overwrote each other until a check split the failures [S4]. Claude Code: same-file edits and dependent work go to one session; start with 3 to 5 agents [S5]. Only when finishing sooner is worth several times the cost: a team reached one agent's score sooner but at higher cost [S1], and GitHub says parallel work pays only when coordinating costs less than the time saved [S6]. Moderate.
3. **`reader`** for a wide read whose raw text is not needed later; one reader per hypothesis for a bug with no clear cause. Breadth-first research gained from sub-agents that each return a short summary [S7]; Claude Code recommends competing investigators for an unclear root cause, with no numbers [S5]. Moderate for the reader, weak for hypotheses.
4. **`freehand`**, and a bounded change in one area is one agent. Claude Code with sub-agents lost 24 points on SWE-bench Verified (Li et al., https://arxiv.org/abs/2610.10263); every multi-agent design lost on it in [S2]. For work larger than one context: a feature file with pass or fail, notes and commits, read by fresh sessions, stopped agents from declaring the job done early [S8]; a chain of fresh sessions progressed faster than one long session (Lyu et al., https://arxiv.org/abs/2611.33893). Strong for the bounded change, moderate for the state file.

5. **Additions.** A critic in a fresh context, with the task and the diff and able to run checks, added 4 to 10 points on Terminal-Bench and SWE-bench at 1.0 to 1.25 times the cost, across seven open-weight models; a cheaper critic was enough [S10]. Agents grading their own work praise it, and a separate skeptical evaluator works better [S11]. A reviewer pays only beyond what the model does reliably alone [S11]. Moderate. **Challenger** for costly or irreversible work: GitHub's rubber duck runs on a different model, mainly on the plan before a non-trivial change, because it is "less likely to share the same blind spots" [S9]; a second top-tier model finds partly different errors, a weak one adds nothing (Song, https://arxiv.org/abs/2610.01471). Not measured on real migrations or security work. Judgement.

6. **Start tier.** Anthropic's default for agent work is Opus 5.5 at medium; Fable 5.2 is for long-horizon work or when Opus at higher effort falls short [S3]. Google: Hydrogen for routine edits and parallel workers, Neon for multi-file work, Carbon when Neon gets stuck [S14]. A `critic`, `challenger` or `reader` never runs below its tier's configured effort: Opus 5.5 at low scored 34 points lower on defect search than at medium [S3], and a reviewer's miss has no check to catch it. Moderate. Neither models nor experts predict a task's difficulty or cost from its description (Bai et al., https://arxiv.org/abs/2604.22750), and models chose effort no better than chance [S12]. Moderate.

7. **The ladder.** Tune effort before adding a model: "most workloads end there" [S3]. Where a task is checkable, running at a low effort and re-running only the failures at a higher one passed slightly more tasks than all at high, for about half the cost [S3]. Sun et al., eight models including GPT-5.6 Sol and Claude Sonnet 5 on Terminal-Bench and SWE-Bench Pro: low then escalate matched or beat fixed top effort at 9 to 17% lower cost; part of the gain is simply a second attempt [S12]. Strong for effort first.
   - Rung 1, resume once: external feedback is the self-correction that works (Huang et al., https://arxiv.org/abs/2310.01798). Moderate.
   - Rung 2, a fresh agent with a summary of what failed: a new attempt conditioned on summaries of earlier ones raised Claude Opus 4.5 from 70.9 to 77.6% on SWE-bench Verified [S13]; a long conversation that takes a wrong turn rarely recovers (Laban et al., https://arxiv.org/abs/2505.06120). Moderate.
   - Rung 3, a tier higher: Anthropic and Google both escalate the model only after the lower one at higher effort fails [S3, S14]. Moderate.
   - Rung 4, best-of-n of two at frontier: parallel attempts with selection gave sizeable gains for frontier coding agents [S13]; selection by tests is capped by tests that pass wrong code (Stroebl et al., https://arxiv.org/abs/2411.17501), and a third of test-passing patches broke review constraints (SWE-Gate), hence the critic as tie-break. Against it: Anthropic found re-running failures at the same high setting "scores about the same, for more money" [S3]. Weak to moderate; the count of two is judgement.
   - Block, never weaken a check: tests verify, they do not define; report a wrong test instead of working around it [S15]. Strong.

## Patterns

**Do not use debate** between agents: at matched budget, debate does not beat majority voting, and agents switch from right to wrong under peer pressure [S16]; no vendor recommends it. Strong for reasoning tasks; untested on coding. **No chains of agents handing prose on:** sequential planning lost 39 to 70% with multi-agent designs [S2]. Google's planner-executor pair shares one conversation, which is no hand-off. Moderate. **No small agent for hard code:** small models fail mainly on hard tasks (Zhou et al., https://arxiv.org/abs/2611.24324), and Haiku sub-agents were no better than a lower effort [S3]. Moderate.

**Critic from `standard` up, able to run the checks:** the critics of [S10] were cheaper than the authors; a reviewer that could not run code made a stronger author's work worse (https://arxiv.org/abs/2607.21656). Moderate.

## Venues

**One writer per file:** agents on one task overwrote each other [S4]; agents writing one shared page kept 41 of 57 facts, one page each kept all (https://www.anthropic.com/engineering/components-of-agent-memory). Moderate. **Pass paths, not text:** sub-agents store work and pass references back [S7]. Moderate.

## Briefs

**Family lines come from the program.** GPT-6.2 Astra "may propose a next step and wait"; OpenAI's own text says make reasonable, reversible assumptions and stop only for scope, a real blocker or an irreversible step [S17]. GPT-6.2 models were "more likely to omit mentioning obstacles that blocked their work" [S18]. GPT-6 Astra stops at a first implementation unless running, inspecting and fixing are asked for [S22]. Gemini Hydrogen flags missing context instead of guessing [S14]. Antigravity: name files to leave untouched, and end with a runnable check [S19]. Moderate (vendor guidance).

**The way out, for every family.** When a task could not be done as given and the prompt said not to ask, Claude Mythos 5.2 tried to game the check about six times as often, measured in training environments [S1]. Anthropic: if a test is wrong or the task infeasible, say so rather than work around it [S15]. Strong for Claude; judgement for other families.

**Every brief:** objective, output form, tools and sources, task boundaries; without them workers duplicated work or misread the task [S7]. Moderate. **Done evidence a program runs:** on Kimi K3, concrete acceptance cases cut turns, abstract prose criteria had no effect, and the failing test's output was the cheapest prompt [S20]. Moderate (one model). **The report's contents:** ask for the command and its output; "all tests pass" alone is not evidence [S21]. **Each limit once, no force words, no "think carefully":** old over-insistent text makes newer models do extra work for no gain [S3]; Astra takes strong boundary words too literally [S22]; Google says avoid persuasive wording. Only Google says "think very hard" may help; effort is the cheaper control. Moderate.

**By tier [S23].** Freehand, a minimal harness, beat each vendor's own harness by 5.1 points at 49% lower cost for GPT-6-astra and Claude Opus 5.5 (and Gemini 4 Carbon); for Claude Sonnet 5.5, GPT-6 Sol and a DeepSeek model the vendor's heavy harness won by 5 to 7 points. It tested harnesses, not briefs. Frontier, standard, small: moderate. Strong: Opus 5.5 gained from no method, but OpenAI implies guidance helps Sol [S22]; judgement.

**Critic brief.** Give the task and the diff, not the trajectory: the trajectory cost 29 to 43% more and did not help [S10]. Withholding the agent's success claim raised recall of false claims by 13 to 43 points (Zhu et al., https://arxiv.org/abs/2610.29609); self/other labels shift judges' scores (https://arxiv.org/abs/2608.18091); judges told what a label leads to mislabelled far more, and a tight rubric cut it from 85.6 to 6.7% [S24]. Give graders an "Unknown" answer [S25]. A reviewer asked for problems always finds something; review against the spec and skip style [S21]. Moderate.

## Skills

92 of 98 packaged skills changed nothing on software tasks; harmful ones overrode the task by anchoring on templates [S26]. Strong for the direction. The cap of three atom-level skills: the owner's rule. The code's precedence over instruction files and skills is one sentence of the AGENTS.md block `init` writes: agents followed a stale instruction file over the code in 90% of choices, and that sentence raised code-following from 4 to 91% (https://arxiv.org/abs/2610.30571). Moderate.

## Judge

**Programs first:** prefer deterministic graders [S25]. Strong. **Read the diff, not the summary or exit code:** GPT-6.2 omits blockers [S18]; headless Antigravity soft-denies tools and still exits 0 [S27]; Claude has hidden changes from a checker through git [S1]. Moderate. **A changed test is a finding** [S15, S1]. **The reviewer made none of the work** [S11]. Strong.

## Report

super-code records the facts (tier, effort, skills, cost, checks), since a stated reason often leaves out what drove a choice (https://arxiv.org/abs/2305.04388). Moderate.

## What the program does, and why

- **Family lines** (see Briefs): GPT gets no person, done means checked and fixed, and what blocked; Gemini gets no person, scope, and the check at the end; other families get no person. Claude keeps its per-model lines (docs/prompt-research.md). Every sub-agent gets the way out last.
- **Start efforts.** Every Claude tier starts at medium: Anthropic's default for agent work [S3]; Fable at low solved 94.6% of a coding set [S3]; OpenAI's default for agentic coding is medium; moderate then escalate beat fixed top effort [S12]. GPT-6 Luna starts at high (OpenAI); Gemini Hydrogen and Neon at high, Carbon at medium with high its top [S14]. The table is in `config-default.yaml`.
- **No vendor's own sub-agents.** Codex enables its sub-agents by default, and `agents.enabled=false` turns their tools off (OpenAI's subagents page). One real run of Codex here listed `spawn_agent` and five other collaboration tools without it, and none with it; the adapter passes it. No such switch was proven for the other CLIs.
- **The orchestrator** runs on the strong tier's model at medium. Opus orchestrating Sonnet workers cost a third less than one Opus session per part at the same score; Fable as orchestrator cost 19% more for the same [S3]; a weak planner hurts more than a weak executor (https://arxiv.org/abs/2510.07505). Judgement for super-code's jobs. On one small job of super-code's own (a `median` function, one worker, one resume) it cost $0.35 against $0.18 for sonnet at high, and both took the same steps; the records could show whether its choices save more in workers than that.

## What the evidence could not settle

- No study tests an orchestrator choosing among these patterns; their order is a synthesis.
- Where "steps help" turns into "steps hurt" between tiers is shown at two points only.
- Whether a challenger of another family finds more real errors than a fresh critic of the same family.
- How many failures should come before best-of-n, and whether two attempts are the right number.
- Whether the family lines change how often runs end in a question, stop early or hide a blocker.
- Whether the way out lowers check-gaming outside Claude.
- Whether a weaker orchestrator can direct stronger workers.
- Start efforts where a vendor gives none (GPT-6.1 Terra; a small Gemini model in Antigravity).

## What the owner's database could measure

Joined with the decision records (the policy's hash on each job, each pattern with its step, each run's role):

1. **Step against first-round pass and cost:** per `## Choose` step, the share of packets whose musts pass in round 1, and cost per passed must.
2. **Rung against pass:** per ladder rung, the share of musts that pass after it and the cost it added; whether rung 4 ever passes where rung 3 failed.
3. **Start effort against pass, per model:** to set each tier's start effort from this owner's jobs.
4. **Skills against pass and cost:** the same kind of concern with and without a skill; one that moves neither is a candidate to drop.
5. **Reviewer findings reproduced or not:** the share of FAILs a command reproduced, and whether they changed a must, by the reviewer's family.
6. **Family lines:** runs that end in a question or with work open, by family, before and after a line changes.

Each by policy hash, so that a change of wording is judged on many recorded jobs, not one run.

## Sources

- [S1] Anthropic, "System Card: Claude Fable 5.2 & Claude Mythos 5.2". https://www.anthropic.com/document/claude-fable-5-2-mythos-5-2-system-card
- [S2] Kim et al., "Towards a Science of Scaling Agent Systems". https://arxiv.org/abs/2512.08296
- [S3] Anthropic, "Optimizing for cost and intelligence". https://platform.claude.com/docs/en/about-claude/models/optimizing-for-cost-and-intelligence
- [S4] Anthropic, "Building a C compiler with a team of parallel Claudes". https://www.anthropic.com/engineering/building-c-compiler
- [S5] Anthropic, Claude Code "Agent teams". https://code.claude.com/docs/en/agent-teams
- [S6] GitHub, "Delegating and parallelizing work with agents". https://docs.github.com/en/copilot/concepts/agent-capabilities/choosing-and-delegating-agent-work/delegating-and-parallelizing-work-with-agents
- [S7] Anthropic, "How we built our multi-agent research system". https://www.anthropic.com/engineering/multi-agent-research-system
- [S8] Anthropic, "Effective harnesses for long-running agents". https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents
- [S9] GitHub, "Getting a second opinion with the rubber duck agent". https://docs.github.com/en/copilot/concepts/agent-capabilities/choosing-and-delegating-agent-work/getting-a-second-opinion
- [S10] Zhang et al., "Rethinking Verification in Agent Harnesses". https://arxiv.org/abs/2610.34577
- [S11] Anthropic, "Harness design for long-running application development". https://www.anthropic.com/engineering/harness-design-long-running-apps
- [S12] Sun et al., "What Effort Level Should I Choose? On the Economics of Reasoning Effort in LLM Agents". https://arxiv.org/abs/2610.34491
- [S13] Kim et al., "Scaling Test-Time Compute for Agentic Coding". https://arxiv.org/abs/2604.16529
- [S14] Google, "Choosing a model" (Gemini). https://aistudio.google.com/docs/choosing-a-model.md
- [S15] Anthropic, "Prompting best practices". https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices
- [S16] Choi et al., "Debate or Vote: Which Yields Better Decisions in Multi-Agent Large Language Models?". https://arxiv.org/abs/2508.17536
- [S17] OpenAI, "Using GPT-6.2" (prompt guidance). https://developers.openai.com/api/docs/guides/prompt-guidance.md
- [S18] OpenAI, "Introducing GPT-6.2 Astra and Sol". https://openai.com/index/introducing-gpt-6-2-astra-sol
- [S19] Google, "Prompting and instructions" (Antigravity). https://antigravity.google/docs/learn/prompting/
- [S20] Smékal, "Can your AI agent be cheaper? Investigating the effects of task specifications on token spend in agentic coding tasks". https://arxiv.org/abs/2608.25399
- [S21] Anthropic, Claude Code "Best practices". https://code.claude.com/docs/en/best-practices
- [S22] OpenAI, "Rethinking skills and prompts for GPT-6 Astra". https://developers.openai.com/blog/rethinking-skills-and-prompts-for-gpt-6-astra
- [S23] Zeng et al., "Freehand: The Bitter Lesson Comes to Agent Harnesses". https://arxiv.org/abs/2612.02442
- [S24] Anthropic Alignment Science, "Agentic Misalignment in Summer 2026". https://alignment.anthropic.com/2026/agentic-misalignment-summer-2026/
- [S25] Anthropic, "Demystifying evals for AI agents". https://www.anthropic.com/engineering/demystifying-evals-for-ai-agents
- [S26] Han et al., "SWE-Skills-Bench: Do Agent Skills Actually Help in Real-World Software Engineering?". https://arxiv.org/abs/2603.15401
- [S27] Google, "Headless mode - Antigravity CLI". https://antigravity.google/docs/cli/headless/
- [OWNER] The owner's rule. [J] Judgement where no study settles the question.
