//! Provides a fake vendor CLI on `PATH`, a private run store and the helpers every
//! test target shares, to support tests that drive the built binary with no real
//! vendor and no network so that a test sees exactly what `super-code` passed to
//! the vendor and what it made of the vendor's output.

pub mod database;
pub mod job;
pub mod streams;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;
use tempfile::{TempDir, tempdir};

/// The fake notes its arguments, stdin, directory and environment, then replays
/// the stream, stderr and exit status that the test laid out. `stdout-2` is the
/// stream of its second call, where a test lays one out. `act`, where a test
/// lays one out, is a shell script run in the vendor's directory with the
/// prompt on its stdin: the agent's work. After its stream it sleeps for
/// `sleep` seconds, and then stays for as long as the file `hold` exists, so
/// a test decides when a run ends and does not guess how long it takes.
/// Each call notes its process id, for [`Fake`] to end what is left of it.
const FAKE_VENDOR: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "fake-cli 9.8.7 (test)"; exit 0; fi
if [ "$1" = "models" ]; then cat "$FAKE_STATE/models"; exit 0; fi
echo $$ >> "$FAKE_STATE/pids"
call=$(( $(cat "$FAKE_STATE/calls" 2>/dev/null || echo 0) + 1 ))
echo "$call" > "$FAKE_STATE/calls"
printf '%s\n' "$@" > "$FAKE_STATE/args"
env > "$FAKE_STATE/env"
pwd > "$FAKE_STATE/pwd"
cat > "$FAKE_STATE/stdin"
cp "$FAKE_STATE/args" "$FAKE_STATE/args-$call"
cp "$FAKE_STATE/stdin" "$FAKE_STATE/stdin-$call"
if [ -f "$FAKE_STATE/act" ]; then sh "$FAKE_STATE/act" < "$FAKE_STATE/stdin"; fi
if [ -f "$FAKE_STATE/stdout-$call" ]; then cat "$FAKE_STATE/stdout-$call"; else cat "$FAKE_STATE/stdout"; fi
if [ -f "$FAKE_STATE/stderr" ]; then cat "$FAKE_STATE/stderr" >&2; fi
if [ -f "$FAKE_STATE/sleep" ]; then sleep "$(cat "$FAKE_STATE/sleep")"; fi
while [ -f "$FAKE_STATE/hold" ]; do sleep 0.2; done
if [ -f "$FAKE_STATE/exit" ]; then exit "$(cat "$FAKE_STATE/exit")"; fi
exit 0
"#;

/// One purpose for each vendor, with no skills, so a test names its vendor by
/// purpose and overrides model or effort where it needs to.
const TEST_CONFIG: &str = "\
ask-claude: { vendor: claude, model: haiku, effort: low }
ask-codex: { vendor: codex, model: gpt-5.6-luna, effort: low }
ask-agy: { vendor: agy, model: gemini-4-hydrogen, effort: low }
ask-cursor: { vendor: cursor, model: gpt-5.4-low, effort: low }
ask-copilot: { vendor: copilot, model: gpt-6-luna, effort: low }
";

/// What git sets for a hook to name its repository. A test's own `git` must
/// not inherit them, or it would act on the repository being pushed.
pub const GIT_REPOSITORY_VARIABLES: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
];

/// `git` for a test's own use, deaf to a hook's repository.
pub fn test_git() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    for variable in GIT_REPOSITORY_VARIABLES {
        command.env_remove(variable);
    }
    command
}

/// Prompt notes with no vendor, so a run's prompt goes to the vendor as the
/// test wrote it; the tests of fitting write notes of their own.
pub const NO_PROMPT_NOTES: &str = "vendors: {}\n";

/// A stand-in for `super-skills call <tool>`: it notes each call's arguments,
/// serves a set of skills, one of them a molecule with a second file
/// and a link, and refuses any other tool as the real one does.
const FAKE_SUPER_SKILLS: &str = r#"#!/bin/sh
input=$(cat)
printf '%s\n' "$input" >> "$FAKE_STATE/skills-calls"
version="sha256:abc123def4567890"
case "$2" in
  head) echo "{\"version\":\"$version\",\"names\":[\"design-grill-me\",\"agent-prompt-validation\",\"code-essentials-kit\",\"test-tdd\",\"audit-smells-kit\",\"code-names-and-types\",\"code-simplicity\",\"audit-architecture-kit\",\"test-kinds\",\"code-comments\",\"git-commit\"]}" ;;
  describe) case "$input" in
      *code-essentials-kit*) echo "{\"version\":\"$version\",\"skills\":[{\"skill\":\"code-essentials-kit\",\"files\":[{\"path\":\"rust.md\"}],\"layer\":\"molecule\",\"links\":[\"code-comments\"]}]}" ;;
      *) echo "{\"version\":\"$version\",\"skills\":[{\"files\":[],\"layer\":\"atom\",\"links\":[]}]}" ;;
    esac ;;
  ingest) echo "{\"version\":\"$version\",\"dir\":\"/skills-store/abc123def456\",\"files\":[]}" ;;
  *) echo '{"code":"unknown_tool","message":"no such tool"}'; exit 1 ;;
esac
"#;

/// What a vendor's session, or a `super-code run` around it, sets in the
/// environment of the commands it runs: a test must not record into the
/// database of the run it is part of.
const HARNESS_VARIABLES: [&str; 12] = [
    "SUPER_CODE_CONFIG",
    "SUPER_CODE_JOB",
    "SUPER_CODE_RUN",
    "SUPER_CODE_PACKET",
    "SUPER_CODE_BASE",
    "CLAUDECODE",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CODEX_THREAD_ID",
    "ANTIGRAVITY_AGENT",
    "SUPER_CODE_DATABASE_URL",
    "SUPER_CODE_PROJECT",
];

pub struct Fake {
    dir: TempDir,
}

impl Drop for Fake {
    /// Ends each fake vendor that is still there, with the processes it
    /// started: one that a test left hanging, or whose `super-code` the test
    /// killed. A vendor is the leader of its own process group.
    fn drop(&mut self) {
        let noted = self.noted("pids").unwrap_or_default();
        for pid in noted.lines().filter(|pid| !pid.is_empty()) {
            let group = format!("-{pid}");
            let _ = std::process::Command::new("kill")
                .args(["-s", "KILL", "--", &group])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

impl Fake {
    /// A fake `binary` that replays the fixture file `fixture`.
    pub fn replaying(binary: &str, fixture: &str) -> Fake {
        let fake = Fake::without_vendor();
        let stream = fs::read_to_string(fixture_path(fixture)).expect("read fixture");
        fake.install(binary);
        fake.set("stdout", &stream);
        fake
    }

    /// Folders and store, but no vendor CLI on `PATH`.
    pub fn without_vendor() -> Fake {
        let dir = tempdir().expect("create tempdir");
        for folder in ["bin", "state", "work", "work/.super-code", "codex-home"] {
            fs::create_dir(dir.path().join(folder)).expect("create folder");
        }
        let fake = Fake { dir };
        let identity = fake.dir.path().file_name().expect("a name");
        if let Some(settings) = database::settings_for_new_fake(&identity.to_string_lossy()) {
            fs::write(fake.project_file(".super-code/database.yaml"), settings)
                .expect("the project's database");
        }
        fake.write_config("default", TEST_CONFIG);
        fake.write_config("prompt", NO_PROMPT_NOTES);
        fake
    }

    pub fn install(&self, binary: &str) {
        self.install_script(binary, FAKE_VENDOR);
    }

    /// Puts a fake `super-skills` on `PATH`.
    pub fn install_super_skills(&self) {
        self.install_script("super-skills", FAKE_SUPER_SKILLS);
    }

    fn install_script(&self, binary: &str, script: &str) {
        let path = self.dir.path().join("bin").join(binary);
        fs::write(&path, script).expect("write fake executable");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("make executable");
    }

    /// The JSON arguments of each call of the fake `super-skills`, in order.
    pub fn skills_calls(&self) -> Vec<Value> {
        events(&self.noted("skills-calls").unwrap_or_default())
    }

    /// Writes `.super-code/config-<name>.yaml` of the project the tests run in.
    pub fn write_config(&self, name: &str, yaml: &str) {
        let path = self.config_path(name);
        fs::write(path, yaml).expect("write config");
    }

    pub fn config_path(&self, name: &str) -> PathBuf {
        self.dir
            .path()
            .join("work/.super-code")
            .join(format!("config-{name}.yaml"))
    }

    /// Lays out one piece of the fake's behaviour: `stdout`, `stderr`, `exit`,
    /// `sleep` or `models`.
    pub fn set(&self, name: &str, contents: &str) {
        fs::write(self.dir.path().join("state").join(name), contents).expect("write state");
    }

    fn noted(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.dir.path().join("state").join(name)).ok()
    }

    /// The arguments the vendor was started with, or `None` if it never was.
    pub fn args(&self) -> Option<Vec<String>> {
        let noted = self.noted("args")?;
        Some(noted.lines().map(str::to_owned).collect())
    }

    /// The arguments and the stdin of the vendor's call number `call`, from 1.
    pub fn call(&self, call: usize) -> (Vec<String>, String) {
        let args = self
            .noted(&format!("args-{call}"))
            .expect("the call was made");
        let stdin = self
            .noted(&format!("stdin-{call}"))
            .expect("the call was made");
        (args.lines().map(str::to_owned).collect(), stdin)
    }

    /// How many times the vendor was started.
    pub fn calls(&self) -> usize {
        let noted = self.noted("calls").unwrap_or_else(|| "0".to_owned());
        noted.trim().parse().expect("a count")
    }

    /// The directory the vendor was started in.
    pub fn vendor_directory(&self) -> PathBuf {
        PathBuf::from(self.noted("pwd").expect("the vendor was started").trim())
    }

    pub fn stdin(&self) -> String {
        self.noted("stdin").expect("the vendor was started")
    }

    pub fn environment(&self) -> String {
        self.noted("env").expect("the vendor was started")
    }

    /// The directory the agent works in, as `super-code` reports it.
    pub fn work(&self) -> PathBuf {
        fs::canonicalize(self.dir.path().join("work")).expect("canonical work folder")
    }

    /// A file of the project the tests run in, by its path from the project's root.
    pub fn project_file(&self, relative: &str) -> PathBuf {
        self.dir.path().join("work").join(relative)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// `super-code` with only the fake vendors and the system tools on `PATH`,
    /// its own store, and a Codex home that holds no real model catalog.
    pub fn super_code(&self, args: &[&str]) -> Command {
        let mut command = Command::cargo_bin("super-code").expect("find super-code binary");
        let path = format!("{}:/usr/bin:/bin", self.dir.path().join("bin").display());
        command.args(args);
        // A test that runs inside an agent's session must not see its marks.
        for variable in HARNESS_VARIABLES {
            command.env_remove(variable);
        }
        // Nor, when a git hook runs the tests, the hook's repository.
        for variable in GIT_REPOSITORY_VARIABLES {
            command.env_remove(variable);
        }
        command
            .current_dir(self.dir.path().join("work"))
            .env("PATH", path)
            .env("FAKE_STATE", self.dir.path().join("state"))
            .env("SUPER_CODE_STORE", self.dir.path().join("store"))
            .env("CODEX_HOME", self.dir.path().join("codex-home"));
        command
    }

    /// Starts `super-code` as [`Fake::super_code`] does and returns at once, so
    /// a test can act while the run is live.
    pub fn spawn_super_code(&self, args: &[&str]) -> std::process::Child {
        self.spawn_with(args, &[])
    }

    /// As [`Fake::spawn_super_code`], with more variables, such as the packet
    /// and run of an orchestrator.
    pub fn spawn_with(&self, args: &[&str], variables: &[(&str, &str)]) -> std::process::Child {
        let path = format!("{}:/usr/bin:/bin", self.dir.path().join("bin").display());
        let mut command = std::process::Command::new(assert_cmd::cargo::cargo_bin("super-code"));
        for variable in HARNESS_VARIABLES.iter().chain(&GIT_REPOSITORY_VARIABLES) {
            command.env_remove(variable);
        }
        command
            .args(args)
            .current_dir(self.dir.path().join("work"))
            .env("PATH", path)
            .env("FAKE_STATE", self.dir.path().join("state"))
            .env("SUPER_CODE_STORE", self.dir.path().join("store"))
            .envs(variables.iter().copied())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start super-code")
    }

    /// Lets every fake vendor that waits on the `hold` file end.
    pub fn release(&self) {
        let _ = fs::remove_file(self.dir.path().join("state/hold"));
    }

    /// Waits until no run of the store is live: the orchestrators that
    /// `packets start` left running have ended, however slowly the machine
    /// started them. A test that goes on before that races them.
    pub fn wait_for_runs_to_end(&self) {
        wait_until("every run of the store ends", || {
            !self
                .stdout_of(&["watch", "--once"])
                .contains("status=running")
        });
    }

    /// The record of run `run`, as `super-code show <run> --json` prints it.
    pub fn record(&self, run: &str) -> Value {
        serde_json::from_str(&self.stdout_of(&["show", run, "--json"])).expect("a JSON record")
    }

    /// Runs `super-code` with `args`, expects it to exit with `code`, and
    /// returns its stderr.
    pub fn refused(&self, args: &[&str], code: i32) -> String {
        let output = self.super_code(args).output().expect("super-code runs");
        let stderr = stderr_of(&output);
        assert_eq!(
            output.status.code(),
            Some(code),
            "super-code {args:?}: {stderr}"
        );
        stderr
    }

    /// Runs `super-code` with `args`, expects success, and returns its stdout.
    pub fn stdout_of(&self, args: &[&str]) -> String {
        let assert = self.super_code(args).assert().success();
        String::from_utf8(assert.get_output().stdout.clone()).expect("utf8 stdout")
    }
}

/// A run that passed its `--timeout` after its vendor had done what the test
/// is about. How long a vendor takes to start depends on the machine, so no
/// one timeout is both short and sure: the run is made in a fresh fake with
/// 1 s, and again with 4, 16 and 64 s while `reached` says the vendor was
/// stopped too early. The last attempt is returned as it is, for the test to
/// judge.
pub fn timed_out(
    make: &dyn Fn() -> Fake,
    purpose: &str,
    reached: &dyn Fn(&Fake, &str) -> bool,
) -> (Fake, std::process::Output) {
    let mut attempt = None;
    for seconds in ["1", "4", "16", "64"] {
        let fake = make();
        let output = fake
            .super_code(&["run", "--purpose", purpose, "--timeout", seconds, "x"])
            .output()
            .expect("super-code runs");
        let early = !reached(&fake, &String::from_utf8_lossy(&output.stdout));
        attempt = Some((fake, output));
        if !early {
            break;
        }
    }
    attempt.expect("an attempt was made")
}

/// Asks `done` every 100 ms until it holds, and fails naming `what` when it
/// has not after 300 s: a loaded machine starts a fake vendor slowly, so a
/// test waits for what it needs, never for a guessed time.
pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed().as_secs() < 300,
            "waited 300 s, and still not: {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

pub fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Each JSON line of a stream.
pub fn events(stream: &str) -> Vec<Value> {
    stream
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect()
}

/// The `type` of each event, in order.
pub fn types(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .map(|event| event["type"].as_str().expect("an event has a type"))
        .collect()
}

/// The one event of this type.
pub fn only<'a>(events: &'a [Value], kind: &str) -> &'a Value {
    let mut found = events.iter().filter(|event| event["type"] == kind);
    let event = found.next().expect("an event of this type");
    assert!(found.next().is_none(), "more than one {kind} event");
    event
}

pub fn stderr_of(output: &std::process::Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf8 stderr")
}

/// The recorded runs, newest first, one line each: the first line of `show`
/// for every run; empty when the store holds none.
pub fn listed_runs(fake: &Fake) -> String {
    let newest = fake
        .super_code(&["show"])
        .output()
        .expect("super-code runs");
    let first = String::from_utf8_lossy(&newest.stdout);
    let Some(count) = first
        .split_whitespace()
        .find_map(|field| field.strip_prefix("run="))
        .and_then(|run| run.parse::<i64>().ok())
    else {
        return String::new();
    };
    (1..=count)
        .rev()
        .filter_map(|run| {
            let shown = fake.super_code(&["show", &run.to_string()]).output().ok()?;
            let text = String::from_utf8_lossy(&shown.stdout).into_owned();
            text.lines().next().map(|line| format!("{line}\n"))
        })
        .collect()
}

/// `run --purpose <purpose> --fit-prompt improve <prompt>`: the prompt the
/// run was given, None when it was refused before it started, and stderr.
pub fn fitted_run(fake: &Fake, purpose: &str, prompt: &str) -> (Option<String>, String) {
    let output = fake
        .super_code(&[
            "run",
            "--purpose",
            purpose,
            "--fit-prompt",
            "improve",
            prompt,
        ])
        .output()
        .expect("run super-code");
    let stream = String::from_utf8_lossy(&output.stdout).into_owned();
    let given = events(&stream)
        .iter()
        .find(|event| event["type"] == "started")
        .map(|started| {
            let record = fake.record(&started["run"].to_string());
            record["prompt"].as_str().expect("prompt").to_owned()
        });
    (given, stderr_of(&output))
}
