//! Memory parity with the TUI: recalled rows in the transcript and the
//! pipeline step in the composer status.
//!
//! Three contracts matter:
//! 1. a live `memory_injected` event adds one collapsed card;
//! 2. history carries the same row, so a reload shows it in place;
//! 3. a `memory` tool call reads as what it did, not as raw arguments.

use super::compaction::{CompactionRow, CompactionState};
use super::{ApiEvent, Item, Panel};

const MEMORY_DETAIL: &str = "# Memory\n\n## Facts\n1. the build uses mold\n<!-- updated_at: 2026-12-05T13:41:09.105246+00:00 -->\n\n## Preferences\n1. terse replies";
const MEMORY_BODY: &str = concat!(
    "auto-recalled 2 memories\n\n# Memory\n\n## Facts\n1. the build uses mold\n",
    "<!-- updated_at: 2026-12-05T13:41:09.105246+00:00 -->\n\n## Preferences\n1. terse replies",
);

const RECALL_OUTPUT: &str = "Found 2 relevant memories for 'mold':\n\n- [fact] the build uses mold\n  id: mem_1 (relevance: 92%)\n\n- [preference] terse replies\n  id: mem_2 (relevance: 78%)\n";
const SAVED_NOTE: &str = "prefers terse replies";
const SAVE_OUTPUT: &str = "Remembered fact (project): \"prefers terse replies\" [id: mem_9]";

fn memory_rows(items: &[Item]) -> Vec<CompactionRow> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Memory(row) => Some(row.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn organization_tool_rows_are_restored_after_a_reload() {
    let message = jcode_sdk::HistoryMessage {
        attachments: Vec::new(),
        timestamp_ms: None,
        response_stats: None,
        role: "memory".into(),
        content: MEMORY_BODY.into(),
        tool: None,
        ask: None,
    };
    let (items, _) = crate::panel::history_items::build(vec![message], Vec::new());
    let rows = memory_rows(&items);
    assert_eq!(rows.len(), 1, "one stored injection, one row: {items:?}");
    assert_eq!(rows[0].label(), "auto-recalled 2 memories");
    assert!(!rows[0].state.is_expanded(false));
    assert_eq!(rows[0].detail(), Some(MEMORY_DETAIL));
}

#[test]
fn stored_memory_tool_calls_survive_a_reload() {
    let message = jcode_sdk::HistoryMessage {
        attachments: Vec::new(),
        timestamp_ms: None,
        response_stats: None,
        role: "tool".into(),
        content: "Remembered.".into(),
        tool: Some(jcode_sdk::HistoryTool {
            duration_ms: None,
            codemode: None,
            id: "call-memory".into(),
            name: "memory".into(),
            input: serde_json::json!({"action": "remember", "content": "keep replies terse"}),
            ask: None,
        }),
        ask: None,
    };
    let (items, _) = crate::panel::history_items::build(vec![message], Vec::new());
    assert!(
        matches!(&items[..], [Item::Tool { name, done: true, .. }] if name == "memory"),
        "{items:?}"
    );
}

#[test]
fn memory_tool_summaries_name_the_action_like_the_tui() {
    assert_eq!(
        super::memory_tool_summary(r#"{"action":"remember","content":"keep replies terse"}"#),
        "remember: keep replies terse"
    );
    assert_eq!(
        super::memory_tool_summary(r#"{"action":"recall","query":"mold"}"#),
        "recall 'mold'"
    );
    assert_eq!(
        super::memory_tool_summary(r#"{"action":"recall"}"#),
        "recall (recent)"
    );
    assert_eq!(
        super::memory_tool_summary(r#"{"action":"forget","id":"mem_123"}"#),
        "forget mem_123"
    );
    assert_eq!(
        super::memory_tool_summary(r#"{"action":"list","scope":"global"}"#),
        "list memories"
    );
    // The TUI words apply to aliased provider names too.
    assert_eq!(
        super::tool_row_summary(
            "functions.memory",
            r#"{"action":"search","query":"socket"}"#
        ),
        "search 'socket'"
    );
}

#[gpui::test]
fn a_live_memory_event_starts_with_a_collapsed_card(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = memory_panel(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(&live_memory_event(), cx);
    });
    panel.read_with(vcx, |panel, _| {
        let rows = memory_rows(&panel.items);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label(), "auto-recalled 2 memories");
        assert!(rows[0].has_detail());
    });
    let text = document_text(&panel, vcx);
    assert!(text.contains("Recalled 2 memories"), "{text}");
    assert!(!text.contains("the build uses mold"), "{text}");
}

#[gpui::test]
fn clicking_an_automatic_memory_row_can_hide_and_reveal_content(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = memory_panel(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(&live_memory_event(), cx);
    });
    vcx.run_until_parked();

    let row = vcx
        .debug_bounds("memory-divider")
        .expect("the memory row paints");
    vcx.simulate_click(row.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let expanded_text = document_text(&panel, vcx);
    assert!(expanded_text.contains("the build uses mold"));
    assert!(!expanded_text.contains("updated_at"));
    assert!(!expanded_text.contains("## Facts"));
    assert!(vcx.debug_bounds("memory-updated-at").is_some());

    vcx.simulate_click(row.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(!document_text(&panel, vcx).contains("the build uses mold"));

    panel.read_with(vcx, |panel, _| {
        let rows = memory_rows(&panel.items);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, CompactionState::Collapsed);
    });
}

#[gpui::test]
fn a_failed_memory_write_without_a_live_error_does_not_paint_as_saved(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = panel_with(
        cx,
        vec![memory_call(
            "failed-save",
            "remember",
            "Error: invalid memory category",
        )],
    );
    assert!(vcx.debug_bounds("memory-save-card").is_none());
    assert!(!document_text(&panel, vcx).contains("saved (fact)"));
}

#[gpui::test]
fn memory_activity_names_the_pipeline_step_until_output_starts(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = memory_panel(cx);
    panel.update(vcx, |panel, cx| {
        panel.status = "running".into();
        panel.apply(
            &ApiEvent::MemoryActivity {
                session_id: "memory-activity".into(),
                activity: jcode_sdk::api::MemoryActivitySnapshot {
                    state: jcode_sdk::api::MemoryState::FoundRelevant { count: 3 },
                    state_age_ms: 10,
                    pipeline: None,
                },
            },
            cx,
        );
    });
    assert_eq!(
        panel.read_with(vcx, |panel, _| panel.status_line()),
        "Found 3 memories"
    );

    panel.update(vcx, |panel, cx| {
        panel.status = "streaming".into();
        cx.notify();
    });
    assert_eq!(
        panel.read_with(vcx, |panel, _| panel.status_line()),
        "Responding",
        "model output takes over from the memory step"
    );

    panel.update(vcx, |panel, cx| {
        panel.status = "running".into();
        panel.apply(
            &ApiEvent::MemoryActivity {
                session_id: "memory-activity".into(),
                activity: jcode_sdk::api::MemoryActivitySnapshot {
                    state: jcode_sdk::api::MemoryState::Idle,
                    state_age_ms: 0,
                    pipeline: None,
                },
            },
            cx,
        );
    });
    assert_eq!(
        panel.read_with(vcx, |panel, _| panel.status_line()),
        "Working",
        "an idle snapshot stops claiming memory work"
    );
}

fn live_memory_event() -> ApiEvent {
    ApiEvent::MemoryInjected {
        session_id: "memory-activity".into(),
        count: 2,
        content: MEMORY_BODY.into(),
    }
}

fn memory_panel(
    cx: &mut gpui::TestAppContext,
) -> (gpui::Entity<Panel>, &mut gpui::VisualTestContext) {
    cx.update(|cx| crate::bind_workspace_keys(cx));
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("memory-activity", cx);
        workspace
    });
    vcx.run_until_parked();
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .expect("panel exists");
    (panel, vcx)
}

fn memory_call(call_id: &str, action: &str, output: &str) -> Item {
    let input = match action {
        "recall" => serde_json::json!({"action": "recall", "query": "mold"}),
        _ => serde_json::json!({
            "action": "remember",
            "category": "fact",
            "content": SAVED_NOTE,
        }),
    };
    Item::Tool {
        call_id: call_id.into(),
        name: "memory".into(),
        input: input.to_string(),
        output: output.into(),
        done: true,
        error: None,
        ask: None,
    }
}

fn panel_with(
    cx: &mut gpui::TestAppContext,
    items: Vec<Item>,
) -> (gpui::Entity<Panel>, &mut gpui::VisualTestContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "memory-rows".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = items;
        panel.stick_to_bottom = false;
        panel
    });
    vcx.run_until_parked();
    (panel, vcx)
}

/// The text a drag selection or Ctrl-C would reach, built from the same items
/// and disclosure state the transcript paints.
fn document_text(panel: &gpui::Entity<Panel>, vcx: &mut gpui::VisualTestContext) -> String {
    panel.read_with(&*vcx, |panel, _| {
        let rows = panel.transcript_render_rows();
        let mut cache = super::text_document::TranscriptTextDocument::default();
        cache
            .sync(&panel.items, &rows, &panel.expanded_regions)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, text)| text.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[gpui::test]
fn a_memory_read_renders_its_own_labelled_row(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(
        cx,
        vec![memory_call("call-recall", "recall", RECALL_OUTPUT)],
    );
    vcx.debug_bounds("memory-recall-card")
        .expect("a memory read paints its own row");
    let text = document_text(&panel, vcx);
    assert!(text.contains("Recalled 2 memories"), "{text}");
    assert!(!text.contains("the build uses mold"), "{text}");
    assert!(!text.contains("terse replies"), "{text}");
    assert!(
        !text.contains("mem_1"),
        "memory ids stay behind the disclosure: {text}"
    );
}

#[gpui::test]
fn a_memory_write_renders_its_own_labelled_row(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(cx, vec![memory_call("call-save", "remember", SAVE_OUTPUT)]);
    vcx.debug_bounds("memory-save-card")
        .expect("a memory write paints its own row");
    let text = document_text(&panel, vcx);
    assert!(text.contains("Saved"), "{text}");
    assert!(!text.contains(SAVED_NOTE), "{text}");
    assert!(
        !text.contains("mem_9"),
        "memory ids stay behind the disclosure: {text}"
    );
}

#[gpui::test]
fn a_read_and_a_write_in_one_turn_are_two_rows(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(
        cx,
        vec![
            memory_call("call-recall", "recall", RECALL_OUTPUT),
            memory_call("call-save", "remember", SAVE_OUTPUT),
        ],
    );
    panel.read_with(vcx, |panel, _| {
        assert_eq!(panel.test_transcript_row_count(), 2, "two calls, two rows");
    });
    vcx.debug_bounds("memory-recall-card")
        .expect("the read row paints beside the write");
    vcx.debug_bounds("memory-save-card")
        .expect("the write row paints beside the read");
    let text = document_text(&panel, vcx);
    let read_at = text.find("Recalled 2 memories").expect("read label");
    let write_at = text.find("Saved").expect("write label");
    assert!(read_at < write_at, "rows keep their order: {text}");
}

#[gpui::test]
fn restored_memory_calls_paint_the_same_rows_as_live_events(cx: &mut gpui::TestAppContext) {
    let message = |id: &str, input: serde_json::Value, output: &str| jcode_sdk::HistoryMessage {
        ask: None,
        attachments: Vec::new(),
        timestamp_ms: None,
        response_stats: None,
        role: "tool".into(),
        content: output.into(),
        tool: Some(jcode_sdk::HistoryTool {
            duration_ms: None,
            codemode: None,
            id: id.into(),
            name: "memory".into(),
            input,
            ask: None,
        }),
    };
    let messages = vec![
        message(
            "call-recall",
            serde_json::json!({"action": "recall", "query": "mold"}),
            RECALL_OUTPUT,
        ),
        message(
            "call-save",
            serde_json::json!({
                "action": "remember",
                "category": "fact",
                "content": SAVED_NOTE,
            }),
            SAVE_OUTPUT,
        ),
    ];
    let (live, vcx) = panel_with(cx, Vec::new());
    live.update(vcx, |panel, cx| {
        for message in &messages {
            let tool = message.tool.as_ref().unwrap();
            let session_id = panel.session_id.clone();
            panel.apply(
                &ApiEvent::ToolStart {
                    session_id: session_id.clone(),
                    call_id: tool.id.clone(),
                    name: tool.name.clone(),
                },
                cx,
            );
            panel.apply(
                &ApiEvent::ToolInputDelta {
                    session_id: session_id.clone(),
                    call_id: tool.id.clone(),
                    delta: tool.input.to_string(),
                },
                cx,
            );
            panel.apply(
                &ApiEvent::ToolDone {
                    session_id,
                    call_id: tool.id.clone(),
                    name: tool.name.clone(),
                    output: message.content.clone(),
                    error: None,
                    codemode: None,
                    ask: None,
                },
                cx,
            );
        }
    });
    vcx.run_until_parked();
    vcx.debug_bounds("memory-recall-card").expect("live recall");
    vcx.debug_bounds("memory-save-card").expect("live save");
    let live_text = document_text(&live, vcx);

    let (panel, vcx) = panel_with(cx, Vec::new());
    panel.update(vcx, |panel, cx| {
        panel.load_history_body(messages, Vec::new(), cx);
    });
    vcx.run_until_parked();
    vcx.debug_bounds("memory-recall-card")
        .expect("a restored memory read keeps its row");
    vcx.debug_bounds("memory-save-card")
        .expect("a restored memory write keeps its row");
    let text = document_text(&panel, vcx);
    assert!(text.contains("Recalled 2 memories"), "{text}");
    assert!(text.contains("Saved"), "{text}");
    assert_eq!(text, live_text);
}
