//! Provides a job at each of its stages — a brief, written packets, made ready,
//! started in git, finished and merged — to support the tests of the job's path
//! so that each test starts where its story starts and walks on from there.

use std::fs;
use std::path::PathBuf;

use super::Fake;
use super::streams::claude_stream;

/// Every purpose a job uses, on the fake Claude.
pub const CONFIG: &str = "\
code-orchestration: { vendor: claude, model: sonnet, effort: high }
system-1: { vendor: claude, model: haiku, effort: low }
ask-claude: { vendor: claude, model: haiku, effort: low }
tier-small: { vendor: claude, model: haiku, effort: low }
tier-standard: { vendor: claude, model: sonnet, effort: medium }
tier-strong: { vendor: claude, model: opus, effort: high }
tier-frontier: { vendor: claude, model: fable, effort: high }
code-clean-orchestration: { vendor: claude, model: sonnet, effort: high }
";

/// One must that a command decides and one negotiable that the orchestrator judges.
pub const VALIDATION: &str = "\
version: 1
good: The file `out.txt` says hello.
must:
  - id: M1
    check: \"`out.txt` holds the word hello.\"
    run: grep -q hello out.txt
negotiable:
  - id: N1
    check: \"`notes.md` names the file.\"
    observe: \"`notes.md` has a line naming `out.txt`.\"
";

/// A project with a fake Claude, a brief and two orchestrators, "Hello file"
/// and "Notes".
pub fn project() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config("default", CONFIG);
    // system-1 finds each job fit for its model as written.
    fake.set(
        "stdout",
        &claude_stream(r#"{"improve":false,"reasons":[]}"#),
    );
    let job = fake.project_file(".super-code/jobs/1");
    fs::create_dir_all(&job).expect("job folder");
    fs::write(
        job.join("brief.md"),
        "# Brief: the greeting\n\n## Goal\nWrite out.txt. It holds the word hello, and nothing else of the project changes.\n",
    )
    .expect("brief");
    fs::write(
        job.join("orchestrators.txt"),
        "label=\"Hello file\"\nlabel=Notes\n",
    )
    .expect("list");
    fake
}

/// The project with both packets written as `validation` says.
pub fn written(validation: &str) -> Fake {
    let fake = project();
    fake.stdout_of(&["packets", "new", "1"]);
    for packet in ["o1", "o2"] {
        let dir = fake.project_file(&format!(".super-code/jobs/1/{packet}"));
        fs::write(dir.join("job.md"), "Write out.txt with the word hello.\n").expect("job");
        fs::write(dir.join("validation.yaml"), validation).expect("validation");
    }
    fake
}

/// The project with both packets made ready: with no approval asked, what
/// `ready` showed is what `start` starts.
pub fn ready(validation: &str) -> Fake {
    let fake = written(validation);
    fake.stdout_of(&["packets", "ready", "1"]);
    fake
}

/// The hash on the screen of `packets ready`: on its start line, or on its
/// confirm line when the table asks the person.
pub fn hash_of(screen: &str) -> String {
    let line = screen
        .lines()
        .find(|line| line.starts_with("To start:") || line.starts_with("To confirm:"))
        .expect("a start or confirm line");
    line.rsplit(' ').next().expect("a hash").to_owned()
}

/// Replaces each `from` of the project's orchestration table with its `to`,
/// writing the table first if no command has.
pub fn edit_table(fake: &Fake, edits: &[(&str, &str)]) {
    let path = fake.config_path("orchestration");
    if !path.is_file() {
        // Any command that reads the table writes it when it is missing.
        fake.super_code(&["config", "check"])
            .output()
            .expect("config check");
    }
    let mut text = fs::read_to_string(&path).expect("table");
    for (from, to) in edits {
        assert!(text.contains(from), "the table has no `{from}`");
        text = text.replace(from, to);
    }
    fs::write(&path, text).expect("table");
}

/// `git` in the project, as a person with no e-mail.
pub fn git(fake: &Fake, args: &[&str]) -> String {
    let output = super::test_git()
        .args(args)
        .current_dir(fake.project_file(""))
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "")
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Makes the project a repository whose one commit holds `kept.txt`.
pub fn commit_base(fake: &Fake) {
    commit_files(fake, &[]);
}

fn commit_files(fake: &Fake, files: &[(&str, &str)]) {
    git(fake, &["init", "-q", "--initial-branch=main"]);
    for (name, text) in files {
        fs::write(fake.project_file(name), text).expect("a file of the base");
        git(fake, &["add", "--", name]);
    }
    fs::write(fake.project_file("kept.txt"), "kept\n").expect("kept");
    git(fake, &["add", "kept.txt"]);
    git(fake, &["commit", "-q", "-m", "base"]);
}

/// Each packet's orchestrator run and worktree, from what `packets start` printed.
pub fn packets_of(printed: &str) -> Vec<(i64, PathBuf)> {
    printed
        .lines()
        .map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).expect("json");
            let run = line["run"].as_i64().expect("run");
            (run, PathBuf::from(line["tree"].as_str().expect("tree")))
        })
        .collect()
}

/// A started job, `validation` the checks of both packets, in a repository
/// whose one commit holds `kept.txt` and the `files` given, with `draft.txt`
/// not yet committed; returns each packet's orchestrator run and worktree once
/// the fake orchestrators have ended.
pub fn started(validation: &str, files: &[(&str, &str)]) -> (Fake, Vec<(i64, PathBuf)>) {
    started_with_mode(validation, files, "ask")
}

/// Choose the delivery mode before review, just as a project does.
pub fn started_with_mode(
    validation: &str,
    files: &[(&str, &str)],
    apply: &str,
) -> (Fake, Vec<(i64, PathBuf)>) {
    let fake = written(validation);
    if apply != "ask" {
        edit_table(&fake, &[("apply: ask", &format!("apply: {apply}"))]);
    }
    fake.stdout_of(&["packets", "ready", "1"]);
    commit_files(&fake, files);
    fs::write(fake.project_file("draft.txt"), "draft\n").expect("draft");
    let printed = fake.stdout_of(&["packets", "start", "1"]);
    // What a test does next must not depend on how soon the orchestrators end.
    fake.wait_for_runs_to_end();
    (fake, packets_of(&printed))
}

/// `super-code` as the orchestrator of packet `packet`, run `run`.
pub fn as_orchestrator(fake: &Fake, packet: &str, run: i64, args: &[&str]) -> assert_cmd::Command {
    let mut command = fake.super_code(args);
    command
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(&format!(".super-code/jobs/1/{packet}")),
        )
        .env("SUPER_CODE_RUN", run.to_string());
    command
}

/// Writes `text` into out.txt of a packet's worktree and has its orchestrator
/// end the job, N1 not met.
pub fn finish(fake: &Fake, packet: &str, work: &(i64, PathBuf), text: &str) {
    finish_in(fake, packet, work, "out.txt", text);
}

/// As [`finish`], with the work written into `file`, whose folder is made.
pub fn finish_in(fake: &Fake, packet: &str, (run, tree): &(i64, PathBuf), file: &str, text: &str) {
    let path = tree.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
    fs::write(path, text).expect("work");
    as_orchestrator(
        fake,
        packet,
        *run,
        &["check", "fail", "N1", "--reason", "no notes file"],
    )
    .assert()
    .success();
    as_orchestrator(fake, packet, *run, &["check", "done"])
        .assert()
        .success();
}

/// The fake vendor's script: `orchestrator` for the clean-up orchestrator,
/// and `agent` for every other run, each with `$prompt` its prompt.
pub fn act(fake: &Fake, orchestrator: &str, agent: &str) {
    fake.set(
        "act",
        &format!(
            "prompt=$(cat)\ncase \"$prompt\" in\n  *\"You are the clean-up orchestrator of job\"*)\n{orchestrator}\n    ;;\n  *)\n{agent}\n    ;;\nesac\n"
        ),
    );
}

/// A job whose both packets wrote `hello\n` to out.txt and are merged, ready
/// for `verify`, the files `base` in its first commit.
pub fn merged(validation: &str, base: &[(&str, &str)]) -> Fake {
    merged_with_mode(validation, base, "ask")
}

pub fn merged_with_mode(validation: &str, base: &[(&str, &str)], apply: &str) -> Fake {
    let (fake, packets) = started_with_mode(validation, base, apply);
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    fake
}

/// A bare repository beside the project, as its `origin`.
pub fn with_remote(fake: &Fake) -> PathBuf {
    let remote = fake.path("remote.git");
    let made = super::test_git()
        .args(["init", "-q", "--bare"])
        .arg(&remote)
        .status()
        .expect("git");
    assert!(made.success());
    git(
        fake,
        &["remote", "add", "origin", remote.to_str().expect("utf8")],
    );
    remote
}

/// Makes `path` a pre-commit hook of the project with `script`.
pub fn hook(fake: &Fake, script: &str) -> PathBuf {
    let hook = fake.project_file(".git/hooks/pre-commit");
    fs::write(&hook, script).expect("hook");
    let mut permissions = fs::metadata(&hook).expect("hook").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(&hook, permissions).expect("executable");
    hook
}
