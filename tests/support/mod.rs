//! Provides an isolated CLI, private run store and replayable vendors, to support
//! command tests so that no real vendor or personal configuration is needed.

pub mod database;
pub mod job;
pub mod streams;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;
use tempfile::{TempDir, tempdir};

/// Record each invocation separately. An optional `act` script receives the prompt,
/// `stdout-N` overrides one reply, and `hold` keeps the vendor live until release.
const FAKE_VENDOR: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "fake-cli 9.8.7 (test)"; exit 0; fi
if [ "$1" = "models" ]; then cat "$FAKE_STATE/models"; exit 0; fi
call=1
while true; do
  export FAKE_CALL="$FAKE_STATE/call-$call"
  if [ ! -d "$FAKE_CALL" ] && mkdir "$FAKE_CALL" 2>/dev/null; then break; fi
  [ -d "$FAKE_CALL" ] || exit 1
  call=$((call + 1))
done
echo $$ >> "$FAKE_STATE/pids"
printf '%s\n' "$@" > "$FAKE_CALL/args"
env > "$FAKE_CALL/env"
pwd > "$FAKE_CALL/pwd"
cat > "$FAKE_CALL/stdin"
if [ -f "$FAKE_STATE/act" ]; then sh "$FAKE_STATE/act" < "$FAKE_CALL/stdin"; fi
if [ -f "$FAKE_STATE/stdout-$call" ]; then cat "$FAKE_STATE/stdout-$call"; else cat "$FAKE_STATE/stdout"; fi
if [ -f "$FAKE_STATE/stderr" ]; then cat "$FAKE_STATE/stderr" >&2; fi
if [ -f "$FAKE_STATE/sleep" ]; then sleep "$(cat "$FAKE_STATE/sleep")"; fi
while [ -f "$FAKE_STATE/hold" ]; do sleep 0.2; done
if [ -f "$FAKE_STATE/exit" ]; then exit "$(cat "$FAKE_STATE/exit")"; fi
exit 0
"#;

const TEST_CONFIG: &str = "\
ask-claude: { vendor: claude, model: haiku, effort: low }
ask-codex: { vendor: codex, model: gpt-5.6-luna, effort: low }
ask-agy: { vendor: agy, model: gemini-4-hydrogen, effort: low }
ask-cursor: { vendor: cursor, model: gpt-5.4-low, effort: low }
ask-copilot: { vendor: copilot, model: gpt-6-luna, effort: low }
";

/// Drop hook variables so Git never acts on the repository being pushed.
pub const GIT_REPOSITORY_VARIABLES: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
];

pub fn test_git() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    for variable in GIT_REPOSITORY_VARIABLES {
        command.env_remove(variable);
    }
    command
}

pub const NO_PROMPT_NOTES: &str = "vendors: {}\n";

/// A single multi-file skill links to code-comments. The rest have no dependencies.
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
  ingest)
    dir=/skills-store/abc123def456
    if [ -f "$FAKE_STATE/git-commit/SKILL.md" ]; then dir=$FAKE_STATE; fi
    echo "{\"version\":\"$version\",\"dir\":\"$dir\",\"files\":[]}" ;;
  *) echo '{"code":"unknown_tool","message":"no such tool"}'; exit 1 ;;
esac
"#;

// Test jobs never inherit another job's SUPER_CODE_* settings or vendor session.
const VENDOR_SESSION: [&str; 7] = [
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CODEX_THREAD_ID",
    "ANTIGRAVITY_AGENT",
    "ANTIGRAVITY_CONVERSATION_ID",
];

fn executable(path: &Path, script: &str) {
    fs::write(path, script).expect("write fake executable");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("make executable");
}

pub struct Fake {
    dir: TempDir,
}

impl Drop for Fake {
    // Fake vendors lead their process groups. A killed test run can leave one alive.
    fn drop(&mut self) {
        let pids = self.noted("pids").unwrap_or_default();
        for pid in pids.lines().filter_map(|line| line.parse::<u32>().ok()) {
            let group = format!("-{pid}");
            let _ = std::process::Command::new("kill")
                .args(["-s", "KILL", "--", &group])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

impl Fake {
    pub fn replaying(binary: &str, fixture: &str) -> Fake {
        let fake = Fake::without_vendor();
        fake.install(binary);
        fs::copy(fixture_path(fixture), fake.path("state/stdout")).expect("replay fixture");
        fake
    }

    pub fn without_vendor() -> Fake {
        let dir = tempdir().expect("create tempdir");
        for folder in ["bin", "state", "work", "work/.super-code", "codex-home"] {
            fs::create_dir(dir.path().join(folder)).expect("create folder");
        }
        let fake = Fake { dir };
        let identity = fake.dir.path().file_name().expect("a name");
        if let Some(settings) = database::settings_for_new_fake(&identity.to_string_lossy()) {
            fake.write(".super-code/database.yaml", settings);
        }
        fake.write_config("default", TEST_CONFIG);
        fake.write_config("prompt", NO_PROMPT_NOTES);
        fake
    }

    pub fn install(&self, binary: &str) {
        self.install_script(binary, FAKE_VENDOR);
    }

    pub fn install_super_skills(&self) {
        self.install_script("super-skills", FAKE_SUPER_SKILLS);
    }

    /// Structured decisions and cleanup inspections read the installed
    /// rulebooks. Use distinct contents to check which reached the vendor.
    pub fn install_inline_skills(&self) {
        self.install_super_skills();
        for name in [
            "code-names-and-types",
            "code-simplicity",
            "code-comments",
            "git-commit",
        ] {
            fs::create_dir_all(self.path(&format!("state/{name}"))).unwrap();
            self.set(&format!("{name}/SKILL.md"), &format!("Rule from {name}"));
        }
    }

    pub fn install_script(&self, binary: &str, script: &str) {
        executable(&self.path("bin").join(binary), script);
    }

    pub fn skills_calls(&self) -> Vec<Value> {
        events(&self.noted("skills-calls").unwrap_or_default())
    }

    pub fn write_config(&self, name: &str, yaml: &str) {
        fs::write(self.config_path(name), yaml).expect("write config");
    }

    pub fn config_path(&self, name: &str) -> PathBuf {
        super_code::config::Configs::of(&self.work()).path(name)
    }

    pub fn set(&self, name: &str, contents: &str) {
        fs::write(self.path("state").join(name), contents).expect("write state");
    }

    fn noted(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path("state").join(name)).ok()
    }

    #[track_caller]
    pub fn read_state(&self, name: &str) -> String {
        self.noted(name)
            .unwrap_or_else(|| panic!("no vendor state for {name}"))
    }

    pub fn args(&self) -> Option<Vec<String>> {
        let last = self.calls();
        (last > 0).then(|| self.call(last).0)
    }

    /// The arguments and the stdin of the vendor's call number `call`, from 1.
    pub fn call(&self, call: usize) -> (Vec<String>, String) {
        let args = self.read_state(&format!("call-{call}/args"));
        let stdin = self.read_state(&format!("call-{call}/stdin"));
        (args.lines().map(str::to_owned).collect(), stdin)
    }

    pub fn calls(&self) -> usize {
        self.noted("pids").unwrap_or_default().lines().count()
    }

    pub fn vendor_directory(&self) -> PathBuf {
        let pwd = self.read_state(&format!("call-{}/pwd", self.calls()));
        PathBuf::from(pwd.trim())
    }

    pub fn stdin(&self) -> String {
        self.read_state(&format!("call-{}/stdin", self.calls()))
    }

    pub fn environment(&self) -> String {
        self.read_state(&format!("call-{}/env", self.calls()))
    }

    /// The directory the agent works in, as `super-code` reports it.
    pub fn work(&self) -> PathBuf {
        fs::canonicalize(self.path("work")).expect("canonical work folder")
    }

    pub fn project_file(&self, relative: &str) -> PathBuf {
        self.path("work").join(relative)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn command(&self, args: &[&str]) -> std::process::Command {
        let mut command = std::process::Command::new(assert_cmd::cargo::cargo_bin("super-code"));
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        for (name, _) in std::env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"SUPER_CODE_") {
                command.env_remove(name);
            }
        }
        for variable in VENDOR_SESSION.iter().chain(&GIT_REPOSITORY_VARIABLES) {
            command.env_remove(variable);
        }
        command
            .args(args)
            .current_dir(self.path("work"))
            .env("PATH", path)
            .env("FAKE_STATE", self.path("state"))
            .env("SUPER_CODE_STORE", self.path("store"))
            .env("CODEX_HOME", self.path("codex-home"));
        command
    }

    pub fn super_code(&self, args: &[&str]) -> Command {
        self.command(args).into()
    }

    pub fn spawn_super_code(&self, args: &[&str]) -> std::process::Child {
        self.spawn_with(args, &[])
    }

    pub fn spawn_with(&self, args: &[&str], variables: &[(&str, &str)]) -> std::process::Child {
        use std::process::Stdio;
        self.command(args)
            .envs(variables.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start super-code")
    }

    #[track_caller]
    pub fn write(&self, relative: &str, contents: impl AsRef<[u8]>) {
        fs::write(self.project_file(relative), contents)
            .unwrap_or_else(|error| panic!("write {relative}: {error}"));
    }

    #[track_caller]
    pub fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.project_file(relative))
            .unwrap_or_else(|error| panic!("read {relative}: {error}"))
    }

    #[track_caller]
    pub fn query<T: rusqlite::types::FromSql>(&self, sql: &str) -> Vec<T> {
        let store = rusqlite::Connection::open(self.path("store/runs.db")).expect("store");
        store
            .prepare(sql)
            .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
            .unwrap_or_else(|error| panic!("{sql}: {error}"))
    }

    #[track_caller]
    pub fn rejects(&self, args: &[&str], reason: &str) {
        assert_has(&self.refused(args, 1), &[reason]);
    }

    pub fn packets(&self, action: &str) -> String {
        self.stdout_of(&["packets", action, "1"])
    }

    pub fn release(&self) {
        let _ = fs::remove_file(self.path("state/hold"));
    }

    pub fn wait_for_runs_to_end(&self) {
        wait_until("every run of the store ends", || {
            let watch = self.stdout_of(&["watch", "--once"]);
            !watch.contains("status=running")
        });
    }

    pub fn record(&self, run: &str) -> Value {
        serde_json::from_str(&self.stdout_of(&["show", run, "--json"])).expect("a JSON record")
    }

    #[track_caller]
    pub fn refused(&self, args: &[&str], code: i32) -> String {
        stderr_of(self.super_code(args).assert().code(code).get_output())
    }

    #[track_caller]
    pub fn stdout_of(&self, args: &[&str]) -> String {
        stdout(self.super_code(args))
    }
}

#[track_caller]
pub fn stdout(mut command: Command) -> String {
    let result = command.assert().success();
    String::from_utf8(result.get_output().stdout.clone()).expect("utf8 stdout")
}

#[track_caller]
pub fn rejected(mut command: Command, reason: &str) {
    assert_has(&stderr_of(command.assert().code(1).get_output()), &[reason]);
}

/// Retry with a longer timeout only if startup latency prevented the vendor reaching the scenario.
pub fn timed_out(
    make: &dyn Fn() -> Fake,
    purpose: &str,
    reached: &dyn Fn(&Fake, &str) -> bool,
) -> (Fake, std::process::Output) {
    for seconds in ["1", "4", "16", "64"] {
        let fake = make();
        let output = fake
            .super_code(&["run", "--purpose", purpose, "--timeout", seconds, "x"])
            .output()
            .expect("super-code runs");
        if reached(&fake, &String::from_utf8_lossy(&output.stdout)) {
            return (fake, output);
        }
    }
    panic!("vendor never reached {purpose} before timeout")
}

#[track_caller]
pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed().as_secs() < 300,
            "timed out awaiting {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

pub fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn events(stream: &str) -> Vec<Value> {
    stream
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect()
}

pub fn types(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .map(|event| event["type"].as_str().expect("an event has a type"))
        .collect()
}

pub fn only<'a>(events: &'a [Value], kind: &str) -> &'a Value {
    let mut found = events.iter().filter(|event| event["type"] == kind);
    let event = found.next().expect("an event of this type");
    assert!(found.next().is_none(), "more than one {kind} event");
    event
}

#[track_caller]
pub fn assert_has(text: &str, fragments: &[&str]) {
    for fragment in fragments {
        assert!(text.contains(fragment), "missing {fragment:?} in:\n{text}");
    }
}

pub fn stderr_of(output: &std::process::Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf8 stderr")
}

/// Run summaries, newest first. A malformed `show` must never pass as an empty store.
pub fn listed_runs(fake: &Fake) -> String {
    let newest = fake.super_code(&["show", "--json"]).output().expect("show");
    if !newest.status.success() {
        assert_has(&stderr_of(&newest), &["no run is recorded"]);
        return String::new();
    }
    let row: Value = serde_json::from_slice(&newest.stdout).unwrap();
    let mut runs = String::new();
    for id in (1..=row["run"].as_i64().unwrap()).rev() {
        let text = fake.stdout_of(&["show", &id.to_string()]);
        runs.push_str(text.lines().next().expect("summary line"));
        runs.push('\n');
    }
    runs
}

/// `run --purpose <purpose> --fit-prompt improve <prompt>`: the prompt the
/// run was given, None when it was refused before it started, and stderr.
pub fn fitted_run(fake: &Fake, purpose: &str, prompt: &str) -> (Option<String>, String) {
    let mut run = fake.super_code(&["run", "--purpose", purpose, "--fit-prompt", "improve"]);
    let output = run.arg(prompt).output().expect("run super-code");
    let given = events(&String::from_utf8_lossy(&output.stdout))
        .iter()
        .find(|event| event["type"] == "started")
        .map(|started| {
            let record = fake.record(&started["run"].to_string());
            record["prompt"].as_str().expect("prompt").to_owned()
        });
    (given, stderr_of(&output))
}
