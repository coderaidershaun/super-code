//! Provides fixture replays for the five vendor CLIs, to support a common event stream
//! so that each tool result and resumed conversation stays attached to its source.

use std::fs;

use crate::support::{Fake, events, fixture_path, only, stdout, types};
use serde_json::{Value, json};
use super_code::vendors::VendorName::Agy;

const PROMPT: &str = "Reply with the single word ok";

pub(super) fn tools(vendor: &str) -> Fake {
    let binary = match vendor {
        "cursor" => "cursor-agent",
        other => other,
    };
    Fake::replaying(binary, &format!("{vendor}_tool.jsonl"))
}

impl Fake {
    pub(super) fn model_run(&self, vendor: &str, model: &str, effort: &str) -> assert_cmd::Command {
        let mut run = self.super_code(&["run", "--purpose", &format!("ask-{vendor}")]);
        run.args(["--model", model, "--effort", effort, PROMPT]);
        run
    }

    #[track_caller]
    pub(super) fn assert_raw(&self, fixture: &str, stderr: &str) {
        let raw = events(&self.stdout_of(&["show", "1", "--raw"]));
        let fixture = fs::read_to_string(fixture_path(fixture)).unwrap();
        assert_eq!(raw.len(), fixture.lines().count() + stderr.lines().count());
        for (channel, expected) in [("stdout", fixture.as_str()), ("stderr", stderr)] {
            let lines = raw.iter().filter(|line| line["stream"] == channel);
            let actual = lines
                .map(|line| line["line"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(actual, expected.lines().collect::<Vec<_>>(), "{channel}");
        }
    }
}

#[track_caller]
pub(super) fn option<'a>(args: &'a [String], flag: &str) -> &'a str {
    let pair = args.windows(2).find(|pair| pair[0] == flag);
    &pair.unwrap_or_else(|| panic!("{flag} missing in {args:?}"))[1]
}

#[track_caller]
fn assert_args(actual: &[String], flags: &str, tail: &[&str]) {
    let expected = flags.split_whitespace().chain(tail.iter().copied());
    assert_eq!(actual, expected.collect::<Vec<_>>());
}

fn replay(vendor: &str, model: &str, effort: &str) -> (Fake, Vec<String>, Vec<Value>) {
    let fake = tools(vendor);
    let mut run = fake.model_run(vendor, model, effort);
    run.env("CLAUDE_CODE_EFFORT_LEVEL", "max");
    let stream = events(&stdout(run));
    let args = fake.args().expect("vendor ran");
    assert_eq!(stream[0]["vendor"], vendor);
    assert_eq!(stream[0]["run"], 1);
    assert_eq!(stream[0]["cwd"], json!(fake.work()));
    let result = only(&stream, "result");
    assert_eq!(result["status"], "completed");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["session_id"], only(&stream, "session")["session_id"]);
    let calls = stream
        .windows(2)
        .filter(|pair| pair[0]["type"] == "tool_call");
    for pair in calls {
        assert_eq!(pair[1]["type"], "tool_result");
        assert!(pair[0]["id"].is_string());
        assert_eq!(pair[0]["id"], pair[1]["id"]);
    }
    (fake, args, stream)
}

fn resume(fake: &Fake) -> Vec<String> {
    let stream = fake.stdout_of(&["run", "--resume", "1", "second"]);
    assert_eq!(only(&events(&stream), "started")["resumed_from"], 1);
    fake.args().expect("vendor resumed")
}

pub(super) const TWO_TOOLS: &str =
    "started session tool_call tool_result tool_call tool_result text result";

#[test]
fn claude_bypasses_permissions_and_charges_only_the_increment_on_resume() {
    let (fake, args, stream) = replay("claude", "haiku", "low");
    let session = "00000000-0000-4000-8000-000000000101";
    let expected = "-p --output-format stream-json --verbose --dangerously-skip-permissions \
                    --model haiku --effort low";
    assert_args(&args, expected, &[]);
    assert_eq!(fake.stdin(), PROMPT);
    assert!(!fake.environment().contains("CLAUDE_CODE_EFFORT_LEVEL"));
    assert_eq!(types(&stream).join(" "), TWO_TOOLS);
    let init = json!({"type":"session","session_id":session,"model":"claude-haiku-5-5"});
    assert_eq!(stream[1], init);
    assert_eq!(stream[2]["name"], "Write");
    assert_eq!(stream[2]["input"]["file_path"], "/work/hello.txt");
    assert_eq!(stream[5]["output"], "hi");
    assert_eq!(stream[5]["is_error"], false);
    let result = only(&stream, "result");
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["cost_usd"], 0.00428915);
    assert_eq!(result["usage"]["cache_read_tokens"], 63345);
    assert!(result["duration_ms"].is_u64());
    let args = resume(&fake);
    assert_eq!(option(&args, "--resume"), session);
    assert_eq!(option(&args, "--model"), "haiku");
    let costs = fake.query::<f64>("SELECT cost_usd FROM run ORDER BY id");
    assert_eq!(costs, [0.00428915, 0.0]);
    let change = ["run", "--vendor", "codex", "--resume", "1", "x"];
    fake.rejects(&change, "run 1 was made with claude");
    fake.rejects(&["run", "--resume", "99", "x"], "run 99 is not in");
}

#[test]
fn codex_separates_cached_input_and_resumes_in_the_original_workspace() {
    let (fake, args, stream) = replay("codex", "gpt-5.6-luna", "xhigh");
    let session = "00000000-0000-4000-8000-000000000103";
    let expected = "exec --json --dangerously-bypass-approvals-and-sandbox --skip-git-repo-check \
                    -c agents.enabled=false -m gpt-5.6-luna -c model_reasoning_effort=\"xhigh\" -C";
    assert_args(&args, expected, &[fake.work().to_str().unwrap(), "-"]);
    assert_eq!(fake.stdin(), PROMPT);
    let order = "started session text tool_call tool_result text result";
    assert_eq!(types(&stream).join(" "), order);
    assert_eq!(stream[3]["name"], "file_change");
    assert_eq!(stream[3]["input"]["changes"][0]["path"], "/work/hello.txt");
    let result = only(&stream, "result");
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["session_id"], session);
    assert_eq!(result["cost_usd"], Value::Null);
    let usage = json!({
        "input_tokens":14223,"output_tokens":100,"cache_read_tokens":13824,
        "cache_write_tokens":0,"reasoning_tokens":14
    });
    assert_eq!(result["usage"], usage);
    let args = resume(&fake);
    assert_eq!(args[..2], ["exec", "resume"]);
    assert_eq!(args[args.len() - 2..], [session, "-"]);
    assert!(!args.iter().any(|arg| arg == "-C"));
}

#[test]
fn codex_runs_shell_in_given_folder_and_preserves_errors_and_raw_streams() {
    let fake = Fake::replaying("codex", "codex_shell.jsonl");
    let stderr = "Reading additional input from stdin...\n";
    fake.set("stderr", stderr);
    let elsewhere = fake.path("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let cwd = elsewhere.canonicalize().unwrap();
    let mut run = fake.super_code(&["run", "--purpose", "ask-codex", "--cwd"]);
    run.arg(&cwd).arg(PROMPT);
    let shell = events(&stdout(run));
    assert_eq!(option(&fake.args().unwrap(), "-C"), cwd.to_str().unwrap());
    assert_eq!(fake.vendor_directory(), cwd);
    let pwd = format!("PWD={}", cwd.display());
    assert!(fake.environment().contains(&pwd));
    let call = only(&shell, "tool_call");
    assert_eq!(call["name"], "command_execution");
    let cmd = call["input"]["command"].as_str().unwrap();
    assert!(cmd.contains("cat hello.txt"), "{cmd}");
    let failed = only(&shell, "tool_result");
    assert_eq!(failed["is_error"], true);
    assert!(failed["output"].as_str().unwrap().starts_with("hi\n"));
    fake.assert_raw("codex_shell.jsonl", stderr);
}

#[test]
fn prompts_from_stdin_and_file_preserve_lines_while_blank_input_starts_nothing() {
    let fake = tools("claude");
    let run = || fake.super_code(&["run", "--purpose", "ask-claude"]);
    run().write_stdin("  \n").assert().failure();
    assert_eq!(fake.args(), None);
    let prompt = "a prompt\non two lines";
    run().write_stdin(prompt).assert().success();
    assert_eq!(fake.stdin(), prompt);
    fake.write("prompt.md", "a prompt in a file");
    let file = ["--prompt-file", "prompt.md"];
    run().args(file).assert().success();
    assert_eq!(fake.stdin(), "a prompt in a file");
}

#[test]
fn agy_hides_the_prompt_and_only_passes_effort_for_a_base_model() {
    let (fake, args, stream) = replay("agy", "gemini-4-hydrogen", "high");
    assert_eq!(args[0], format!("--print={PROMPT}"));
    let flags = "--output-format stream-json --dangerously-skip-permissions \
                 --model gemini-4-hydrogen --effort high";
    assert_args(&args[1..], flags, &[]);
    assert_eq!(fake.stdin(), "");
    assert_eq!(stream[0]["command"][0], "agy");
    assert_eq!(stream[0]["command"][1], "--print=<prompt>");
    assert_eq!(types(&stream).join(" "), TWO_TOOLS);
    assert_eq!(stream[1]["model"], "gemini-4-hydrogen");
    assert_eq!(stream[2]["name"], "write_file");
    assert_eq!(stream[4]["input"]["CommandLine"], "ls /nonexistent-dir-xyz");
    let output = stream[5]["output"].as_str().unwrap();
    assert!(output.contains("exited with code 1"));
    assert_eq!(only(&stream, "text")["text"], "done");
    let result = only(&stream, "result");
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["usage"]["reasoning_tokens"], 108);
    assert_eq!(result["usage"]["cache_write_tokens"], Value::Null);
    let id = "00000000-0000-4000-8000-000000000106";
    assert_eq!(option(&resume(&fake), "--conversation"), id);
    let (_, args, _) = replay("agy", "gemini-4-hydrogen-low", "low");
    assert_eq!(option(&args, "--model"), "gemini-4-hydrogen-low");
    assert!(!args.iter().any(|arg| arg == "--effort"));
}

#[test]
fn cursor_uses_workspace_and_maps_both_native_and_mcp_tools() {
    let (fake, args, stream) = replay("cursor", "gpt-5.4-high", "high");
    let flags = "-p --output-format stream-json --force --trust --approve-mcps \
                 --sandbox disabled --workspace";
    let cwd = fake.work();
    let workspace = cwd.to_str().unwrap();
    let tail = [workspace, "--model", "gpt-5.4-high", "--", PROMPT];
    assert_args(&args, flags, &tail);
    let expected = "started session text tool_call tool_result tool_call tool_result text result";
    assert_eq!(types(&stream).join(" "), expected);
    assert_eq!(stream[3]["name"], "readToolCall");
    assert_eq!(stream[3]["input"], json!({"path":"README.md"}));
    assert_eq!(stream[4]["is_error"], false);
    assert_eq!(stream[5]["name"], "mcp_lookup");
    assert_eq!(stream[6]["is_error"], true);
    let result = only(&stream, "result");
    assert_eq!(result["model"], "GPT-5.4 High");
    assert_eq!(result["usage"]["input_tokens"], 7);
    assert_eq!(result["usage"]["cache_write_tokens"], 39331);
    let id = "00000000-0000-4000-8000-000000000107";
    assert_eq!(option(&resume(&fake), "--resume"), id);
}

#[test]
fn copilot_uses_whole_messages_and_keeps_missing_token_counts_unknown() {
    let (fake, args, stream) = replay("copilot", "claude-haiku-5.5", "max");
    assert_eq!(args[0], format!("--prompt={PROMPT}"));
    let flags = "--output-format=json --allow-all --no-ask-user --no-color -C";
    let cwd = fake.work();
    let model = "--model=claude-haiku-5.5";
    let tail = [cwd.to_str().unwrap(), model, "--effort=max"];
    assert_args(&args[1..], flags, &tail);
    assert_eq!(types(&stream).join(" "), TWO_TOOLS);
    assert_eq!(stream[2]["name"], "bash");
    assert_eq!(stream[3]["output"], "seed");
    assert_eq!(stream[5]["is_error"], true);
    let result = only(&stream, "result");
    let id = "00000000-0000-4000-8000-000000000109";
    assert_eq!(result["final_message"], "DONE");
    assert_eq!(result["session_id"], id);
    assert_eq!(result["model"], "claude-haiku-5.5");
    assert_eq!(result["usage"]["input_tokens"], Value::Null);
    assert!(resume(&fake).contains(&format!("--resume={id}")));
}

#[test]
fn agy_reports_native_delegation_and_tool_errors_even_when_the_step_says_done() {
    let fake = tools("agy");
    let child = json!({"subagents":[{"role":"reader","conversation_id":"child"}]});
    let done = json!({
        "step_index":8,"state":"DONE","step_type":"tool",
        "tool_info":{"name":"run_command","error":{"type":"denied","message":"Not allowed"}}
    });
    let stream = [
        json!({"step_index":7,"state":"ACTIVE","step_type":"subagent","subagent_info":child}),
        json!({"step_index":7,"state":"DONE","step_type":"subagent","subagent_info":child}),
        done.clone(),
        done,
    ]
    .map(|step| json!({"event":"step_update","step_update":step}).to_string())
    .join("\n");
    let result = json!({"event":"result","result":{"status":"SUCCESS","response":"finished"}});
    fake.set("stdout", &format!("{stream}\n{result}\n"));
    let agy = events(&fake.stdout_of(&["run", "--purpose", "ask-agy", PROMPT]));
    let order = "started tool_call tool_result tool_call tool_result result";
    assert_eq!(types(&agy).join(" "), order);
    let names = Agy.vendor().facts().subagent_tools;
    assert!(names.contains(&agy[1]["name"].as_str().expect("subagent name")));
    assert_eq!(agy[1]["input"], child);
    assert_eq!(agy[2]["output"], child.to_string());
    assert_eq!(agy[3]["name"], "run_command");
    assert_eq!(agy[4]["is_error"], true);
    assert_eq!(agy[4]["output"], "Not allowed");
}
