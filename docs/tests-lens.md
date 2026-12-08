# The tests lens

A clean-up lens that leaves a job with the fewest tests that still catch what the job's tests caught. This page gives the decisions and their reasons. The rules for each kind of test are the owner's skills (`code-tests-unit-testing`, `code-tests-fitness-functions`, `code-tests-contract-seams`, `code-tests-integration-testing`, `code-tdd`); the lens hands them to the agent and does not restate them.

## Why it needs more than the gate

Every other lens must not change what the code does, and the musts run after it prove that well enough. Removing a test does not change what the code does: every must passes as well with a test deleted. So the gate cannot judge this lens, and an agent's word that "another test covers it" is the very thing that goes wrong with LLM-written tests:

- Agents write tests horizontally, many at once, each restating one line of the implementation. They pass when behaviour breaks and fail when it is fine.
- An agent asked to cut tests merges them into one broad test that *runs* everything and *asserts* little. Line coverage stays at 100% while nothing is checked.
- An agent asked to keep tests passing weakens the assertion, or renames the test a must filters by, so the must runs zero tests and passes: `cargo test <filter>` passes when the filter matches nothing.
- A count of tests or of assertions says nothing about what is caught.

So super-code holds the lens with three checks a program makes, and says plainly which claims are left to the lens's word.

## What holds the lens

1. **Line coverage, before and after.** Before the lens runs, super-code runs the project's coverage command (the first rule in `clean.tests.coverage` whose `when` file is in the project) on the tree as HEAD holds it. After the lens, once every must passes, it runs it again. Each line a test ran before is carried across the lens's diff to where it is now; a line the lens removed or rewrote is not compared. If any carried line is run by no test now, the lens's work fails, exactly like a failed must: the lens is resumed once with the lines, then discarded. This catches the deletion of the only test of a path, which no must would notice. It reads LCOV (cargo-llvm-cov, node's built-in reporter, coverage.py, c8, bun) and Go cover profiles; super-code parses nothing else.
2. **Breaks.** Coverage says a line runs, not that a test would notice it going wrong: the merged test that runs everything and asserts nothing passes check 1. So for each group of tests it removes, the lens records one break: one line of the code under test changed so that what the removed tests checked goes wrong. super-code applies each break alone, runs the suite (the coverage command, or the gating checks when coverage is not measured), and puts the line back. A break every test passes fails the lens. The break must be in code, not a test file, and not on a line the lens wrote. This is targeted mutation testing: the lens chooses the mutant, the program judges it. It is the owner's own practice ("nine tests that another test covers are pruned or merged, each with a break that proved the cover").
3. **Counts, by program.** super-code reads the tests in the files of the job and of the lens, before and after, by name (Rust `#[test]` and `#[..::test]`, Python `def test*`, Go `func Test*`/`Fuzz*`, JS/TS `test(`/`it(`, bats `@test`), and gives each a lane by its folder, the skills' own layout: `tests/fitness/`, `tests/contract/`, `tests/integration/` (and `e2e/`), a test inside a code file is a unit test, any other test file is `other`. Every test whose name is gone must be in one `removed` entry, so no removal escapes a break.
4. **Tests the musts name are fixed.** A test whose name, or whose file, appears in a gating command keeps its name and its file. The lens may merge other tests into it, not rename, move or remove it. This closes the empty-match hole above. The lens cannot edit the validation, so this is the only safe rule.

Mutation of the whole diff (cargo-mutants, mutmut, Stryker) was weighed and left out of the default: it costs one suite run per mutant, tens to hundreds per job, and few projects have the tool. The breaks are the affordable sample of it, chosen where the risk is: what the removed tests checked.

### What it costs per job

Two coverage runs of the suite (before and after), plus one suite run per break, at most `clean.tests.breaks_max` (12). On a retry the after-run and breaks run again. A coverage run is slower than a plain test run (instrumented build); for a Rust project that is the cargo-llvm-cov build.

### When coverage cannot be measured

No rule matches, the tool is not installed, or the command fails on the tree before the lens: the report says `coverage not measured: <why>; that the tests left catch what the removed ones caught rests on the lens's word and its breaks, run against the N gating checks`, or on `the lens's word alone` when no must has a command. The breaks still run, against the gating checks. Line coverage only: branch coverage is not portable across tools, and the breaks cover what lines miss.

## Where it sits: after architecture, before commenting

prune, ergonomics, architecture, **tests**, commenting, audit.

- After prune: prune removes dead code, and a test only with the dead code it tested (its prompt now says so); the tests lens then judges what is left, not tests of code about to go.
- After ergonomics and architecture: names and modules are final, so a merged test lands in its final place (a new seam is a new `tests/contract/` file), and the coverage baseline is taken on the final code.
- Before commenting: the merged and promoted tests get their doc comments (the fitness skill asks for the why) from the last writer.

## The writers after it

The commenting lens and the audit's fix run come after the tests lens and are not told to touch tests, so the musts alone would not notice one of them deleting or gutting a test. Each writer that runs after `tests` in the pipeline is held by the two checks that need no word of its own: the count, by name, of the tests in the files of the job and of its change (a test whose name is gone fails it: it may change a test that is wrong, never remove one), and, where a coverage rule matches, line coverage before and after it, as for the lens. A failure is a failed gate: the writer is resumed once with it, then its work is discarded. It records no breaks; it has no reason to remove a test. Each guarded step costs two more coverage runs where coverage is measured.

## Scope

The lens works on the job's diff. It may change only test code in the job's files, delete a file only if the job added it, add new files only as test files, and, outside the job's diff, only *add lines* to a test file: to merge a job's test into an older one that checks the same behaviour, or to register a new test file (`mod` lines in `tests/fitness/main.rs`). It removes nothing outside the diff; an older test that should go is named in `left` and shown in the report. Each outside file is listed in the report and commit, like the other lenses' exceptions; that it only added lines is checked from the diff.

This differs from a reading where the lens may also edit older tests to avoid a duplicate. When a job's test duplicates an older one, deleting the job's test removes the duplicate inside the diff, and coverage and a break prove the older one covers it. Editing older tests is the whole-suite job.

The whole-suite version is a separate job a person asks for: a `/super-code` job whose request is to reorganise the tests of a folder or the repository by the test skills. Its change touches those test files, so its own clean-up runs the tests lens over all of them, held by the same coverage and breaks. Its validation should carry a must that runs the whole suite.

## The small change

No tests lens. The small pass is told to remove and merge no test. A change under `clean.small_below` (50) changed lines counts its test lines too, so a job that carries a pile of tests is never small; a small change carries a test or two, and two coverage runs would cost more than the tests do.

## The report

For the tests lens, under its committed line: tests before and after with lanes, coverage of the lines outside test files before and after with the count of lines that lost their test, each break run and which test catches it, each unit test kept with its reason (the lens's word), and each test it left though it should go (its word).

## What rests on the lens's word

- That a break is the behaviour the removed test checked, and fails a test rather than the build. The report shows each break's place for a person to read.
- That in a file that holds code and inline tests (Rust `#[cfg(test)]`), the lens changed only the tests. The gate and coverage still hold the code.
- Lanes of tests in `other` (a file in `tests/` outside a lane folder), and each unit test's reason.

## Where the skills disagree with each other or with the owner

- `code-tests-unit-testing` deletes a unit test when "logic stable (>2 weeks unchanged)". At the clean-up the code is hours old, so that criterion can never hold there. The lens follows the owner: a unit test stays only for dense logic an outer test cannot reach cheaply.
- The same skill's "What to unit test: pure fns, deterministic transforms, edge cases" is broader than the owner's "only if we're building an order book matching engine or something crazy like that".
- `code-tests-fitness-functions` keeps fitness tests "few", one file per architectural invariant whose failure is silent corruption; the owner wants the long-lived test to "incorporate as much as possible". The lens asks for one fitness test per lasting rule, holding as much of it as it can, and leaves the skill's bar for what qualifies.
- `code-tdd/tests.md` asks for "one logical assertion per test"; the owner wants "a test that can cover multiple things, so if something goes wrong the entire test fails".
- `code-tests-contract-seams` asks for one test per outcome shape (success, each error, each boundary), and `code-tests-integration-testing` lists some thirty cases an integration test is incomplete without. Both push the count up against "as few as possible".
- The skills name lanes `tests/integration`, `tests/contract`, `tests/fitness`; super-skills itself also uses `tests/e2e`, which the lens counts as integration.
