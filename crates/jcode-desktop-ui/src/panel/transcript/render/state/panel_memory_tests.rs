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
            Item::Memory(memory) => Some(memory.row.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn organization_tool_rows_are_restored_after_a_reload() {
    let message = jcode_sdk::HistoryMessage {
        id: None,
        author: None,
        memory: None,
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
        id: None,
        author: None,
        memory: None,
        attachments: Vec::new(),
        timestamp_ms: None,
        response_stats: None,
        role: "tool".into(),
        content: "Remembered.".into(),
        tool: Some(jcode_sdk::HistoryTool {
            ask_receipt: false,
            duration_ms: None,
            is_error: false,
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
    assert!(text.contains("Auto-recalled 2 memories"), "{text}");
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

fn display(value: serde_json::Value) -> Box<jcode_sdk::api::MemoryDisplay> {
    Box::new(serde_json::from_value(value).expect("memory display"))
}

fn injected() -> Box<jcode_sdk::api::MemoryDisplay> {
    display(serde_json::json!({"action": "auto_recalled", "items": [
        {"id": "mem_1", "category": "fact", "content": "the build uses mold",
         "updated_at": "2026-12-05T13:41:09.105246Z"},
        {"id": "mem_2", "category": "preference", "content": "terse replies"}
    ]}))
}

fn live_memory_event() -> ApiEvent {
    ApiEvent::MemoryInjected {
        memory: Some(injected()),
        session_id: "memory-activity".into(),
        count: 2,
        content: MEMORY_BODY.into(),
    }
}

fn recalled() -> Box<jcode_sdk::api::MemoryDisplay> {
    display(
        serde_json::json!({"action": "recalled", "query": "mold", "items": [
            {"id": "mem_1", "category": "fact", "content": "the build uses mold", "relevance": 92},
            {"id": "mem_2", "category": "preference", "content": "terse replies", "relevance": 78}
        ]}),
    )
}

fn saved() -> Box<jcode_sdk::api::MemoryDisplay> {
    display(serde_json::json!({"action": "saved", "items": [
        {"id": "mem_9", "category": "fact", "content": SAVED_NOTE, "scope": "project"}
    ]}))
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
    panel_showing(cx, items, Vec::new())
}

fn panel_showing<'a>(
    cx: &'a mut gpui::TestAppContext,
    items: Vec<Item>,
    displays: Vec<(&str, Box<jcode_sdk::api::MemoryDisplay>)>,
) -> (gpui::Entity<Panel>, &'a mut gpui::VisualTestContext) {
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
        panel.memory_displays.extend(
            displays
                .into_iter()
                .map(|(id, display)| (id.to_owned(), display)),
        );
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
            .sync_with_display(
                &panel.items,
                &rows,
                &panel.expanded_regions,
                &crate::config::display(),
                &panel.codemode_summaries,
                &panel.memory_displays,
            )
            .unwrap_or_default()
            .into_iter()
            .map(|(_, text)| text.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[gpui::test]
fn a_memory_read_renders_its_own_labelled_row(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_showing(
        cx,
        vec![memory_call("call-recall", "recall", RECALL_OUTPUT)],
        vec![("call-recall", recalled())],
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
    let (panel, vcx) = panel_showing(
        cx,
        vec![memory_call("call-save", "remember", SAVE_OUTPUT)],
        vec![("call-save", saved())],
    );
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
    let (panel, vcx) = panel_showing(
        cx,
        vec![
            memory_call("call-recall", "recall", RECALL_OUTPUT),
            memory_call("call-save", "remember", SAVE_OUTPUT),
        ],
        vec![("call-recall", recalled()), ("call-save", saved())],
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
    let message =
        |id: &str,
         input: serde_json::Value,
         output: &str,
         memory: Box<jcode_sdk::api::MemoryDisplay>| jcode_sdk::HistoryMessage {
            id: None,
            author: None,
            memory: Some(memory),
            ask: None,
            attachments: Vec::new(),
            timestamp_ms: None,
            response_stats: None,
            role: "tool".into(),
            content: output.into(),
            tool: Some(jcode_sdk::HistoryTool {
                ask_receipt: false,
                duration_ms: None,
                is_error: false,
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
            recalled(),
        ),
        message(
            "call-save",
            serde_json::json!({
                "action": "remember",
                "category": "fact",
                "content": SAVED_NOTE,
            }),
            SAVE_OUTPUT,
            saved(),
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
                    memory: message.memory.clone(),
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

const MARKDOWN_NOTE: &str = "Release checklist:\n- run `justrust test`\n- read [the docs](https://example.com/docs)\n\n```sh\ncargo fmt --check\n```\n**Never** skip clippy.";

/// D1: a memory's text is Markdown, so the card draws it the way the
/// transcript draws Markdown and copies what it shows.
#[gpui::test]
fn memory_text_renders_as_markdown_not_as_source(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_showing(
        cx,
        vec![memory_call("call-save", "remember", SAVE_OUTPUT)],
        vec![(
            "call-save",
            display(serde_json::json!({"action": "saved", "items": [
                {"id": "mem_9", "category": "preference", "content": MARKDOWN_NOTE}
            ]})),
        )],
    );
    panel.update(vcx, |panel, cx| panel.toggle_line("call-save", cx));
    vcx.run_until_parked();
    let text = document_text(&panel, vcx);
    for shown in [
        "justrust test",
        "the docs",
        "cargo fmt --check",
        "Never skip clippy.",
    ] {
        assert!(text.contains(shown), "{shown} missing from {text}");
    }
    for markup in ["`", "**", "](", "https://example.com", "```"] {
        assert!(!text.contains(markup), "{markup} leaked into {text}");
    }
}

/// D2: entries come from the structured result. A numbered list inside one
/// memory stays one entry and the count is the number of memories.
#[gpui::test]
fn a_numbered_list_inside_one_memory_is_one_entry(cx: &mut gpui::TestAppContext) {
    let output = "Recent memories:\n## Facts\n1. Deploy order:\n1. build\n2. test\n3. ship\n2. Build requires DEVELOPER_DIR\n\n## Preferences\n1. Terse replies";
    let (panel, vcx) = panel_showing(
        cx,
        vec![memory_call("call-recall", "recall", output)],
        vec![(
            "call-recall",
            display(serde_json::json!({"action": "recalled", "items": [
                {"id": "mem_1", "category": "fact", "content": "Deploy order:\n1. build\n2. test\n3. ship"},
                {"id": "mem_2", "category": "fact", "content": "Build requires DEVELOPER_DIR"},
                {"id": "mem_3", "category": "preference", "content": "Terse replies"}
            ]})),
        )],
    );
    let text = document_text(&panel, vcx);
    assert!(text.contains("Recalled 3 memories"), "{text}");
    panel.update(vcx, |panel, cx| panel.toggle_line("call-recall", cx));
    vcx.run_until_parked();
    let text = document_text(&panel, vcx);
    let build = text.find("build").expect("first memory's list");
    let ship = text.find("ship").expect("first memory's list");
    let second = text.find("Build requires").expect("second memory");
    assert!(build < ship && ship < second, "{text}");
}

/// D3: every memory read is a card, including an empty one.
#[gpui::test]
fn search_list_and_an_empty_recall_are_cards(cx: &mut gpui::TestAppContext) {
    let call = |id: &str, action: &str, output: &str| Item::Tool {
        call_id: id.into(),
        name: "memory".into(),
        input: serde_json::json!({"action": action, "query": "Desktop"}).to_string(),
        output: output.into(),
        done: true,
        error: None,
        ask: None,
    };
    let (panel, vcx) = panel_showing(
        cx,
        vec![
            call(
                "search",
                "search",
                "Found 1 memories:\n\n- [fact] Desktop\n  id: mem_1\n\n",
            ),
            call(
                "list",
                "list",
                "Memories (1):\n\n- [fact] Desktop\n  id: mem_1\n\n",
            ),
            call("empty", "recall", "No memories stored yet."),
        ],
        vec![
            (
                "search",
                display(
                    serde_json::json!({"action": "searched", "query": "Desktop", "items": [
                    {"id": "mem_1", "category": "fact", "content": "Desktop"}]}),
                ),
            ),
            (
                "list",
                display(serde_json::json!({"action": "listed", "items": [
                    {"id": "mem_1", "category": "fact", "content": "Desktop"}]})),
            ),
            ("empty", display(serde_json::json!({"action": "recalled"}))),
        ],
    );
    assert!(vcx.debug_bounds("memory-search-card").is_some());
    assert!(vcx.debug_bounds("memory-list-card").is_some());
    assert!(vcx.debug_bounds("memory-recall-card").is_some());
    assert!(vcx.debug_bounds("tool-inline").is_none());
    let text = document_text(&panel, vcx);
    for label in ["Found 1 memory", "Listed 1 memory", "No memories recalled"] {
        assert!(text.contains(label), "{label} missing from {text}");
    }
}

/// A daemon that sends no entries keeps the ordinary tool row: its text is
/// never split into guessed entries.
#[gpui::test]
fn a_memory_call_without_entries_stays_a_tool_row(cx: &mut gpui::TestAppContext) {
    let (_panel, vcx) = panel_with(
        cx,
        vec![memory_call("call-recall", "recall", RECALL_OUTPUT)],
    );
    assert!(vcx.debug_bounds("memory-recall-card").is_none());
    assert!(vcx.debug_bounds("tool-inline").is_some());
}
