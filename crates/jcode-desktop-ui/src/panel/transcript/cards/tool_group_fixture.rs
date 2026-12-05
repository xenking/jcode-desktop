use jcode_sdk::api::CodemodeSummary;
use jcode_sdk::{HistoryMessage, HistoryTool};
use serde_json::{Value, json};

pub(in crate::panel) fn history() -> Vec<HistoryMessage> {
    let tool = |id: &str, name: &str, input: Value, output: &str, receipts: Option<Value>| {
        let codemode = receipts.map(|calls| {
            Box::new(
                serde_json::from_value::<CodemodeSummary>(json!({
                    "codemode_status": "success",
                    "codemode_calls": calls,
                }))
                .expect("fixture receipts"),
            )
        });
        HistoryMessage {
            memory: None,
            role: "tool".into(),
            content: output.into(),
            timestamp_ms: Some(1_796_482_000_000),
            tool: Some(HistoryTool {
                id: id.into(),
                name: name.into(),
                input,
                duration_ms: Some(1_400),
                codemode,
                ask: None,
            }),
            attachments: Vec::new(),
            response_stats: None,
            ask: None,
        }
    };
    vec![
        tool(
            "group-codemode",
            "codemode",
            json!({"intent":"Run the release checks", "code":"return await tools.bash({command: 'cargo check'})"}),
            "Checks finished.",
            Some(json!([
                {"tool":"swarm", "action":"spawn", "target":"horse", "status":"success", "duration_ms":600},
                {"tool":"todo", "status":"success", "duration_ms":200},
                {"tool":"bash", "preview":"cargo", "status":"error", "duration_ms":2100, "diagnostic":"Tool returned an error"}
            ])),
        ),
        tool(
            "group-batch",
            "batch",
            json!({"tool_calls":[{"tool":"read"}, {"tool":"bash"}]}),
            "1 succeeded, 1 failed",
            Some(json!([
                {"tool":"read", "preview":"README.md", "status":"success", "duration_ms":1200},
                {"tool":"bash", "preview":"cargo", "status":"error", "duration_ms":1800, "diagnostic":"Tool returned an error"}
            ])),
        ),
        tool(
            "group-read-1",
            "read",
            json!({"file_path":"README.md"}),
            "# Example",
            None,
        ),
        tool(
            "group-read-2",
            "read",
            json!({"file_path":"crates/model/src/lib.rs"}),
            "pub mod view;",
            None,
        ),
        tool(
            "group-read-3",
            "read",
            json!({"file_path":"crates/model/src/view.rs"}),
            "pub struct View;",
            None,
        ),
    ]
}
