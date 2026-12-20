use super::*;
use serde_json::json;

fn page(messages: serde_json::Value, before: Option<&str>, offset: usize) -> BoundedHistoryPage {
    BoundedHistoryPage {
        messages: serde_json::from_value(messages).unwrap(),
        images: vec![],
        before: before.map(str::to_owned),
        prompt_offset: Some(offset),
    }
}

#[gpui::test]
fn clean_tail_with_no_visible_rows_continues_without_another_gesture(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("hidden-tail".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        panel.set_clean_chat(Some(true), cx);
        let gap = |cursor: &str| {
            let tool = json!({"name":"read","id":cursor,"input":{}});
            page(
                json!([{"role":"tool","content":"large","tool":tool}]),
                Some(cursor),
                48,
            )
        };
        panel.load_bounded_history(gap("first"), cx);
        assert_eq!(panel.rail_index(&panel.transcript_render_rows()).len(), 48);
        panel.receive_history_page(Ok(gap("second")), false, cx);
        let earlier = page(json!([{"role":"user","content":"earlier"}]), None, 0);
        panel.receive_history_page(Ok(earlier), false, cx);
        assert_eq!(panel.transcript_render_rows().len(), 1);
        assert!(!panel.history_paging.as_ref().unwrap().in_flight);
    });
    let cursors: Vec<_> = commands
        .try_iter()
        .filter_map(|cmd| match cmd {
            Command::GetHistoryPage { before, .. } => before,
            _ => None,
        })
        .collect();
    assert_eq!(cursors, ["first", "second"]);
}

#[gpui::test]
fn clean_to_full_only_fetches_once_and_keeps_live_suffix(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("hydrate-view".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        panel.set_clean_chat(Some(true), cx);
        let prompt = json!({"id":"u","role":"user","content":"prompt"});
        let reply = json!({"id":"a","role":"assistant","content":"answer"});
        panel.load_history_view(page(json!([prompt, reply]), None, 0), Some(true), cx);
        assert!(panel.rail_bookmarks.toggle(0));
        panel.set_clean_chat(Some(false), cx);
        panel.sync_history_view();
        assert_eq!(
            panel.history_view_loading(),
            Some("Loading full transcript…")
        );
        panel.items.push(Item::User("new".into()));
        let tool = json!({"name":"read","id":"t","input":{}});
        let result = json!({"role":"tool","content":"result","tool":tool});
        let live = json!({"role":"user","content":"new"});
        let full = page(json!([prompt, result, reply, live]), None, 0);
        panel.receive_history_page(Ok(full), false, cx);
        assert!(panel.history_view_loading().is_none());
        assert!(panel.rail_bookmarks.contains(0));
        assert_eq!(panel.items.len(), 4);
        assert!(matches!(&panel.items[1],Item::Tool {name,..} if name=="read"));
        assert!(matches!(&panel.items[3],Item::User(text) if text=="new"));
        panel.set_clean_chat(Some(true), cx);
        assert_eq!(panel.transcript_render_rows().len(), 3);
    });
    assert_eq!(
        commands
            .try_iter()
            .filter(|cmd| matches!(
                cmd,
                Command::GetHistoryPage {
                    before: None,
                    clean_chat: false,
                    ..
                }
            ))
            .count(),
        1
    );
}

#[test]
fn switching_finds_the_anchor_before_a_long_live_turn_and_stops_on_stalled_cursors() {
    let anchor = json!({"id":"a","role":"assistant","content":"ok"});
    let live = json!({"id":"b","role":"user","content":"new"});
    let chat = page(json!([anchor]), None, 0);
    let mut view = HistoryView::new(true, &chat.messages);
    view.prepend(1);
    assert!(view.start(false, false, true));
    let latest = || Ok(page(json!([live]), Some("earlier"), 1));
    assert!(view.finish(latest(), true, 2).is_none());
    assert_eq!(view.continuation().as_deref(), Some("earlier"));
    assert!(view.finish(latest(), true, 2).is_none());
    assert!(view.continuation().is_none());
    assert!(!view.start(false, false, true));
    assert!(!view.start(true, false, true));
    assert!(view.start(false, false, true));
    assert!(view.finish(latest(), true, 2).is_none());
    let (loaded, n, _) = view.finish(Ok(chat), true, 2).unwrap();
    assert_eq!(n, 1);
    assert_eq!(loaded.messages[0].id.as_deref(), Some("a"));
    assert!(view.notice().is_none());
    assert!(!HistoryView::new(true, &[]).start(false, false, true));
}

#[gpui::test]
fn clean_chat_skips_only_tool_attachments(cx: &mut gpui::TestAppContext) {
    let panel = cx.new(|cx| {
        Panel::new(
            "media".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    panel.update(cx, |panel, cx| {
        let mut image =
            TranscriptImage::new("image/png".into(), "jcode-lazy:img_user".into(), None);
        image.source = jcode_sdk::RenderedImageSource::UserInput;
        image.anchor = Some(jcode_sdk::RenderedImageAnchor::UserPrompt { ordinal: 0 });
        let mut tool = image.clone();
        tool.source = jcode_sdk::RenderedImageSource::ToolResult {
            tool_name: "read".into(),
        };
        tool.anchor = Some(jcode_sdk::RenderedImageAnchor::ToolCall {
            id: "read-result".into(),
        });
        *panel.items = vec![
            Item::User("prompt".into()),
            Item::Image(image),
            Item::Image(tool),
        ];
        panel.set_clean_chat(Some(true), cx);
        let indices = |panel: &Panel| {
            panel
                .transcript_render_rows()
                .into_iter()
                .map(|row| row.index)
                .collect::<Vec<_>>()
        };
        assert_eq!(indices(panel), [0, 1]);
        panel.set_clean_chat(Some(false), cx);
        assert_eq!(indices(panel), [0, 1, 2]);
    });
}

#[gpui::test]
fn clean_switch_during_live_reply_anchors_before_a_hidden_tool(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("live-switch".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        panel.set_clean_chat(Some(false), cx);
        let prompt = json!({"id":"u","role":"user","content":"prompt"});
        let preface = json!({"id":"a","role":"assistant","content":"Checking."});
        let tool = json!({"id":"t","role":"tool","content":"result","tool":{"name":"read","id":"t","input":{}}});
        let raw = page(json!([prompt, preface, tool]), Some("raw-earlier"), 10);
        panel.load_history_view(raw, Some(false), cx);
        panel.items.push(Item::Assistant("Finished.".into()));
        panel.set_clean_chat(Some(true), cx);
        panel.sync_history_view();
        assert_eq!(panel.history_view_loading(), Some("Loading conversation…"));
        let live = json!({"id":"live","role":"assistant","content":"Finished."});
        let clean = page(json!([prompt,preface,live]), Some("clean:earlier"), 10);
        panel.receive_history_page(Ok(clean), true, cx);
        assert!(panel.history_view_loading().is_none());
        assert_eq!(panel.items.len(),3);
        assert!(matches!(&panel.items[2],Item::Assistant(text) if text=="Finished."));
        let paging = panel.history_paging.as_ref().unwrap();
        assert!(paging.clean());
        assert_eq!(paging.cursor.as_deref(),Some("clean:earlier"));
    });
    assert_eq!(
        commands
            .try_iter()
            .filter(|command| matches!(command, Command::GetHistoryPage { .. }))
            .count(),
        1
    );
}
