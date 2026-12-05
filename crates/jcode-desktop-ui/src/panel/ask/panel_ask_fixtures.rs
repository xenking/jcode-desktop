//! Offline ask cards for screenshots: `JCODE_DESKTOP_SCREENSHOT_TRANSCRIPT=ask-<name>`.
use serde_json::{Value, json};

/// The ask call id the fixture cards carry, so a fixture applet can mount on it.
pub(in crate::panel) const TOOL_CALL: &str = "screenshot-tool";

pub(in crate::panel) fn form_body() -> Value {
    serde_json::from_str(include_str!("ask_form_fixture.json")).expect("ask form fixture")
}

fn option(label: &str, description: &str) -> Value {
    json!({"label": label, "description": description})
}

/// The questions behind `ask-<name>`; the bare `ask` fixture is the original four-section card.
pub(in crate::panel) fn questions(fixture: &str) -> Option<Vec<Value>> {
    let question = |header: &str, text: &str, multi: bool, options: Vec<Value>| json!({"header": header, "question": text, "multi_select": multi, "options": options});
    Some(match fixture {
        "ask-form" => Vec::new(),
        "ask" => (0..4)
            .map(|i| {
                question(
                    &format!("Section {}", i + 1),
                    &format!("Section {}: Which option works best for this project?", i + 1),
                    false,
                    (0..5)
                        .map(|o| {
                            option(
                                &format!("Option {}", o + 1),
                                "A longer description to show how the answer wraps across multiple lines in a compact card.",
                            )
                        })
                        .collect(),
                )
            })
            .collect(),
        "ask-single" | "ask-live" => vec![question(
            "Database",
            "Which database should the new web service use?",
            false,
            vec![
                option("Postgres (Recommended)", "Relational, scalable, rich features"),
                option("SQLite", "Embedded, zero-ops, single node"),
                option("DynamoDB", "Managed NoSQL on AWS"),
            ],
        )],
        "ask-multi" => vec![question(
            "Checks",
            "Which checks should run before the release?",
            true,
            vec![
                option("Unit tests", "Fast, run on every commit"),
                option("Integration tests (Recommended)", "Needs the private daemon and takes about four minutes on this machine"),
                option("Lint", "Clippy and rustfmt"),
                option("Visual review", "Screenshots of the changed cards"),
                option("Load test", "Replays last week's traffic against the staging build"),
            ],
        )],
        "ask-rich" => vec![question(
            "Migration",
            "## Schema change\n\nThe `users` table needs a **non-null** `email`:\n\n```rust\nfn backfill(db: &Db) -> Result<usize> {\n    let rows = db.query(\"SELECT id FROM users WHERE email IS NULL\")?;\n    rows.iter().try_fold(0, |n, row| db.set_email(row.id, placeholder(row.id)).map(|_| n + 1))\n}\n```\n\n| Strategy | Downtime | Risk |\n| --- | --- | --- |\n| Backfill then constrain | none | low |\n| Constrain with default | seconds | medium |\n| Rebuild the table | minutes | high |\n\nSee the [migration guide](https://example.com/migrations) first.",
            false,
            vec![
                option("Backfill then constrain (Recommended)", "Two deploys, no lock\n\n- add the column nullable\n- backfill in batches of `10_000`\n- add the `NOT NULL` constraint"),
                option("Constrain with default", "One deploy, a short table lock while the default is applied to every existing row"),
                option("Rebuild the table", "Copy into a new table and swap, the safest rollback story but the longest window"),
            ],
        )],
        "ask-applet" => vec![question(
            "Rollout",
            "The staging rollout is at 60%. Promote it to production?",
            false,
            vec![
                option("Promote now (Recommended)", "Ship to all regions"),
                option("Hold at 60%", "Wait for the next soak window"),
                option("Roll back", "Return staging to the previous build"),
            ],
        )],
        // A swarm worker's ask reaches this session as an ordinary ask whose
        // question names the worker by the label its coordinator spawned it with.
        "ask-worker" => vec![question(
            "Database",
            "Worker \"schema migration\": Which database should the new web service use?",
            false,
            vec![
                option("Postgres (Recommended)", "Relational, scalable, rich features"),
                option("SQLite", "Embedded, zero-ops, single node"),
            ],
        )],
        "ask-mcp-group" => vec![approval(json!({"receipt_id": "REF-1", "reason": "Preview cleanup"}))],
        "ask-mcp" => vec![approval(json!({"ref": "#release", "dryRun": true, "count": 1}))],
        "ask-computer-use" => vec![json!({
            "header": "Computer use approval",
            "question": "Allow computer use on Studio Mac for Release review?",
            "options": [option("Not now", ""), option("Deny", ""), option("Allow for this session", "")],
            "approval": {
                "server": "Studio Mac",
                "tool": "computer use",
                "arguments": {
                    "Session": "Release review",
                    "Reason": "The agent can share screen contents with the model and use the keyboard, pointer, and clipboard."
                },
                "choices": ["not_now", "deny", "allow_for_session"]
            }
        })],
        // The owner's report: a Slack post whose text is long Russian markdown.
        "ask-mcp-long" => vec![approval(json!({
            "dryRun": true,
            "ref": "@vladislav.tishchenko",
            "text": "## Review summary\n\nThree findings:\n\n- **Blocker:** The missing sort key can duplicate rows.\n- The migration needs a rollback.\n- The tests do not cover ties.\n\nSee the [review thread](https://example.com/review).",
        }))],
        // An ask an attached client (a review hub) opened, not the agent.
        "ask-client" => vec![question(
            "Merge",
            "Batch 1754 is approved. Merge it with merge-chain?",
            false,
            vec![
                option("Go", "Plan and run land-orc-mr-chain for this batch"),
                option("No-go", "Leave the batch unmerged"),
            ],
        )],
        "ask-many" => vec![question(
            "Region",
            "Which region should host the new cluster?",
            false,
            [
                "us-east", "us-west", "eu-west", "eu-central", "ap-south", "ap-northeast", "sa-east",
                "af-south", "me-central", "ca-central", "ap-southeast", "eu-north",
            ]
            .iter()
            .map(|region| option(region, ""))
            .collect(),
        )],
        _ => return None,
    })
}

/// The context the client knows without a model: batch link, MRs, heads, approvers.
pub(in crate::panel) fn client_body() -> Value {
    json!({"type":"markdown", "text":"[Batch 1754](https://example.com/batches/1754)\n\n- orc/peon!412 `9f3c2a1b` approved by alice, bob\n- orc/war-pacts!88 `41d07e6c` approved by carol"})
}

/// A decision a client asked earlier in the session, already answered.
pub(in crate::panel) fn client_record() -> jcode_session_types::AskRecord {
    serde_json::from_value(json!({
        "questions": [{"question": "Batch 1748 is approved. Merge it with merge-chain?", "header": "Merge",
            "options": [{"label": "Go"}, {"label": "No-go"}]}],
        "response": {"answers": [{"selected": ["Go"]}], "revision": 0},
        "opened_by": {"client": "Review hub", "key": "merge:1748"},
        "answered_by": "Jcode Desktop on the host machine"
    }))
    .expect("client decision fixture")
}

/// An MCP approval with the five choices available under annotation policy.
fn approval(arguments: Value) -> Value {
    json!({
        "header": "MCP approval",
        "question": format!("Allow MCP tool \"slack_post\" on server \"xdev\" with arguments {arguments}?"),
        "options": [
            option("Deny", "Do not run this call"),
            option("Allow once", "Run this one call only"),
            option("Allow for this session", "Run uses of this tool in this session"),
            option("Always allow this tool", "Run it now; never ask again"),
            option("Always allow every tool on this server", "Run it now; never ask again"),
        ],
        "approval": {
            "server": "xdev",
            "tool": "slack_post",
            "arguments": arguments,
            "choices": ["deny", "allow_once", "allow_for_session", "always_allow_tool", "always_allow_server"],
        },
    })
}

/// Who may answer the fixture card: approvals are approvals.
pub(in crate::panel) fn kind(fixture: &str) -> &'static str {
    match fixture {
        "ask-computer-use" => "computer_use",
        "ask-mcp" | "ask-mcp-long" | "ask-mcp-group" => "mcp_approval",
        _ => "question",
    }
}

/// The applet `ask-applet` mounts on the ask call, as an agent applet snapshot.
pub(in crate::panel) fn applet(session_id: &str) -> jcode_applet_types::AgentApplets {
    serde_json::from_value(json!({"instances": [{
        "id": "rollout", "applet": "jcode.agent",
        "placement": {"kind": "inline", "session_id": session_id,
                      "anchor": {"kind": "tool_call", "call_id": TOOL_CALL}},
        "document": {"revision": 1, "title": "Staging rollout", "state": {},
            "view": {"type": "stack", "gap": "sm", "children": [
                {"type": "progress", "value": 0.6, "label": "60% of traffic on the new build"},
                {"type": "table", "columns": ["Region", "Errors", "p95"],
                 "rows": [["us-east", "0.02%", "118 ms"], ["eu-west", "0.01%", "131 ms"], ["ap-south", "0.04%", "204 ms"]]}
            ]}}
    }]})).expect("fixture applet snapshot")
}

/// An answered ask as history delivers it: with its typed record, or, for
/// `legacy`, only the prose a session saved before records existed.
pub(in crate::panel) fn answered(legacy: bool) -> Vec<super::Item> {
    let questions = vec![
        json!({"question": "Which database should we use for this long-term project, and why?", "options": [{"label": "Postgres (Recommended)"}, {"label": "SQLite"}]}),
        json!({"question": "When should we migrate?", "options": [{"label": "Now"}, {"label": "Later"}]}),
    ];
    let record = json!({"questions": questions, "response": {"answers": [
        {"selected": ["Postgres (Recommended)"], "other": "Keep a backup", "comments": {"Postgres (Recommended)": "Reliable and familiar"}},
        {"selected": ["Later"]},
    ]}});
    let prose = "User answers:\n1. Which database should we use for this long-term project, and why? -> Postgres (Recommended) (comment: Reliable and familiar); Other: Keep a backup\n2. When should we migrate? -> Later\n";
    let message = json!({"role": "tool", "content": prose, "tool": {
        "id": "decision-fixture", "name": "ask", "input": {"questions": questions},
        "ask": if legacy { serde_json::Value::Null } else { record },
    }});
    let messages = serde_json::from_value(message).into_iter().collect();
    super::history_items::build(messages, Vec::new()).0
}
