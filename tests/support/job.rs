//! Provides test jobs from the initial brief to delivery, to support real Git
//! scenarios so that tests can start at the step they exercise.

use std::fs;
use std::path::PathBuf;

use super::Fake;
use super::streams::claude_stream;
use super_code::config::orchestration;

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

pub fn project() -> Fake {
    let fake = project_with_defaults();
    // These scripted vendors exercise other stages without performing inspections.
    edit_table(
        &fake,
        &[("required: [ergonomics, commenting, review]", "required: []")],
    );
    fake
}

pub fn project_with_defaults() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config("default", CONFIG);
    // system-1 finds each job fit for its model as written.
    let fit = r#"{"improve":false,"reasons":[]}"#;
    fake.set("stdout", &claude_stream(fit));
    fs::create_dir_all(fake.job_file("")).expect("job folder");
    fake.write_job("brief.md", "# Brief: the greeting\n\n## Goal\nWrite out.txt. It holds the word hello, and nothing else of the project changes.\n");
    fake.write_job("orchestrators.txt", "label=\"Hello file\"\nlabel=Notes\n");
    fake
}

pub fn written(validation: &str) -> Fake {
    let fake = project();
    fake.packets("new");
    for packet in ["o1", "o2"] {
        fake.write_packet(packet, validation);
    }
    fake
}

pub fn ready(validation: &str) -> Fake {
    let fake = written(validation);
    fake.packets("ready");
    fake
}

pub fn hash_of(screen: &str) -> String {
    screen
        .lines()
        .find(|line| line.starts_with("To start:") || line.starts_with("To confirm:"))
        .and_then(|line| line.split_whitespace().next_back())
        .expect("start or confirmation hash")
        .to_owned()
}

pub fn edit_table(fake: &Fake, edits: &[(&str, &str)]) {
    orchestration::write_default(&fake.work()).unwrap();
    let path = orchestration::path(&fake.work());
    let mut text = fs::read_to_string(&path).expect("table");
    for (from, to) in edits {
        assert!(text.contains(from), "the table has no `{from}`");
        text = text.replace(from, to);
    }
    fs::write(&path, text).expect("table");
}

/// `git` in the project, as a person with no e-mail.
#[track_caller]
pub fn git(fake: &Fake, args: &[&str]) -> String {
    let mut git = super::test_git();
    git.args(args)
        .current_dir(fake.project_file(""))
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "");
    super::stdout(git.into())
}

pub fn commit_base(fake: &Fake) {
    commit_files(fake, &[]);
}

fn commit_files(fake: &Fake, files: &[(&str, &str)]) {
    fake.git("init -q --initial-branch=main");
    for (name, text) in files {
        fake.write(name, text);
        git(fake, &["add", "--", name]);
    }
    fake.commit("kept.txt", "kept\n", "base");
}

/// Run number and private worktree returned by `packets start`.
type Packet = (i64, PathBuf);

pub fn packets_of(printed: &str) -> Vec<Packet> {
    super::events(printed)
        .iter()
        .map(|packet| {
            let run = packet["run"].as_i64().expect("run");
            let tree = packet["tree"].as_str().expect("tree");
            (run, PathBuf::from(tree))
        })
        .collect()
}

/// Commit the base files and leave draft.txt untracked before launching both packets.
pub fn started(validation: &str, files: &[(&str, &str)]) -> (Fake, Vec<Packet>) {
    started_with_mode(validation, files, "ask")
}

pub fn started_with_mode(
    validation: &str,
    files: &[(&str, &str)],
    apply: &str,
) -> (Fake, Vec<Packet>) {
    let fake = written(validation);
    if apply != "ask" {
        edit_table(&fake, &[("apply: ask", &format!("apply: {apply}"))]);
    }
    fake.packets("ready");
    commit_files(&fake, files);
    fake.write("draft.txt", "draft\n");
    let packets = fake.start_job();
    (fake, packets)
}

pub fn as_orchestrator(fake: &Fake, packet: &str, run: i64, args: &[&str]) -> assert_cmd::Command {
    let mut command = fake.in_packet(packet, args);
    command.env("SUPER_CODE_RUN", run.to_string());
    command
}

/// Writes `text` into out.txt of a packet's worktree and has its orchestrator
/// end the job, N1 not met.
pub fn finish(fake: &Fake, packet: &str, work: &Packet, text: &str) {
    finish_in(fake, packet, work, "out.txt", text);
}

fn finish_in(fake: &Fake, packet: &str, (run, tree): &Packet, file: &str, text: &str) {
    let path = tree.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
    fs::write(path, text).expect("work");
    let check = |args: &[&str]| as_orchestrator(fake, packet, *run, args).assert().success();
    check(&["check", "fail", "N1", "--reason", "no notes file"]);
    check(&["check", "done"]);
}

/// The fake vendor's script: `orchestrator` for the clean-up orchestrator,
/// and `agent` for every other run, each with `$prompt` its prompt.
pub fn act(fake: &Fake, orchestrator: &str, agent: &str) {
    let script = format!(
        r#"prompt=$(cat)
case "$prompt" in
  *"You are the clean-up orchestrator of job"*) {orchestrator} ;;
  *) {agent} ;;
esac"#
    );
    fake.set("act", &script);
}

pub fn merged(validation: &str, base: &[(&str, &str)]) -> Fake {
    merged_with_mode(validation, base, "ask")
}

pub fn merged_with_mode(validation: &str, base: &[(&str, &str)], apply: &str) -> Fake {
    let (fake, packets) = started_with_mode(validation, base, apply);
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake
}

pub fn with_remote(fake: &Fake) {
    fake.git("init -q --bare ../remote.git");
    let remote = fake.path("remote.git");
    git(fake, &["remote", "add", "origin", remote.to_str().unwrap()]);
}

pub fn hook(fake: &Fake, script: &str) -> PathBuf {
    let hook = fake.project_file(".git/hooks/pre-commit");
    super::executable(&hook, script);
    hook
}

pub const JOB_TEXT: &str = "Write out.txt with the word hello.\n";

impl Fake {
    /// Git commands with plain, whitespace-separated arguments. Use `git` for paths with spaces.
    #[track_caller]
    pub fn git(&self, args: &str) -> String {
        git(self, &args.split_ascii_whitespace().collect::<Vec<_>>())
    }

    pub fn commit(&self, file: &str, text: &str, message: &str) {
        self.write(file, text);
        git(self, &["add", "--", file]);
        git(self, &["commit", "-qm", message]);
    }

    pub fn job_file(&self, name: &str) -> PathBuf {
        self.project_file(".super-code/jobs/1").join(name)
    }

    pub fn write_job(&self, name: &str, text: &str) {
        fs::write(self.job_file(name), text).expect("job file");
    }

    pub fn read_job(&self, name: &str) -> String {
        fs::read_to_string(self.job_file(name)).expect("job file")
    }

    pub fn write_packet(&self, packet: &str, validation: &str) {
        self.write_job(&format!("{packet}/job.md"), JOB_TEXT);
        self.write_job(&format!("{packet}/validation.yaml"), validation);
    }

    pub fn in_packet(&self, packet: &str, args: &[&str]) -> assert_cmd::Command {
        let mut command = self.super_code(args);
        command.env("SUPER_CODE_PACKET", self.job_file(packet));
        command
    }

    pub fn start_job(&self) -> Vec<Packet> {
        let packets = packets_of(&self.packets("start"));
        self.wait_for_runs_to_end();
        packets
    }

    pub fn merge_work(&self, packets: &[Packet], file: &str, text: &str) -> String {
        assert_eq!(packets.len(), 2, "both orchestrators must start");
        for (id, work) in ["o1", "o2"].iter().zip(packets) {
            finish_in(self, id, work, file, text);
        }
        self.packets("merge")
    }

    #[track_caller]
    pub fn assert_no_trees(&self) {
        assert_eq!(self.git("worktree list").lines().count(), 1);
        assert_eq!(self.git("for-each-ref refs/super-code"), "");
        assert!(!self.path("work-super-code").exists());
    }

    #[track_caller]
    pub fn verify_has(&self, expected: &str) {
        super::assert_has(&self.packets("verify"), &[expected]);
    }

    pub fn deliver(&self, choice: &str) -> String {
        self.stdout_of(&["packets", "finish", "1", choice])
    }
}
