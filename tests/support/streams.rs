//! Provides the vendor streams a test lays out for one answer, to support tests of
//! decisions, fitting and orchestration so that each test writes the answer it needs
//! and not the stream of the vendor that carries it.

use serde_json::{Value, json};

/// The lines of `lines`, one JSON value each, ending each with a newline.
fn joined<const N: usize>(lines: [Value; N]) -> String {
    lines.map(|line| line.to_string() + "\n").concat()
}

/// The stream of a Claude run whose result is `answer`.
pub fn claude_stream(answer: &str) -> String {
    let id = "00000000-0000-4000-8000-000000000101";
    joined([
        json!({"type":"system","subtype":"init","session_id":id,"model":"claude-haiku-5-5"}),
        json!({"type":"result","subtype":"success","is_error":false,"result":answer,
            "session_id":id,"structured_output":serde_json::from_str::<Value>(answer).ok()}),
    ])
}

/// The stream of an Antigravity run whose last message is `answer`.
pub fn agy_stream(answer: &str) -> String {
    let id = "c0ffee00-0000-4000-8000-000000000001";
    joined([
        json!({"event":"init","conversation_id":id,"init":{"model":"gemini-4-hydrogen"}}),
        json!({"event":"step_update","step_update":{"conversation_id":id,"step_index":1,
            "state":"DONE","step_type":"agent_response","text_delta":answer}}),
        json!({"event":"result","result":{"conversation_id":id,"status":"SUCCESS",
            "response":answer,"num_turns":1}}),
    ])
}

/// The stream of a Codex run whose last message is `answer`.
pub fn codex_stream(answer: &str) -> String {
    joined([
        json!({"type":"thread.started","thread_id":"00000000-0000-4000-8000-000000000105"}),
        json!({"type":"turn.started"}),
        json!({"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":answer}}),
        json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}),
    ])
}
