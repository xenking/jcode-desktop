use super::*;
use crate::harness::PromptPreviewPage;

fn user(content: &str) -> jcode_sdk::HistoryMessage {
    serde_json::from_value(serde_json::json!({"role": "user", "content": content})).unwrap()
}

fn previews(from: usize, limit: usize, total: usize) -> PromptPreviewPage {
    PromptPreviewPage {
        total,
        previews: (from..(from + limit).min(total))
            .map(|ordinal| jcode_sdk::PromptPreview {
                ordinal,
                text: format!("old request {ordinal}"),
                truncated: false,
                ask: false,
            })
            .collect(),
    }
}

#[gpui::test]
fn every_unloaded_marker_gets_its_real_prompt_without_paging_history(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("rail".into(), None, None, bridge, cx));
    // 300 owner turns before the loaded tail of one.
    panel.update(cx, |panel, cx| {
        panel.load_bounded_history(
            crate::harness::BoundedHistoryPage {
                messages: vec![user("newest")],
                images: vec![],
                before: Some("cursor".into()),
                prompt_offset: Some(300),
            },
            cx,
        )
    });
    let mut sent = Vec::new();
    while let Ok(command) = commands.try_recv() {
        match command {
            Command::GetPromptPreviews {
                session_id,
                generation,
                from,
                limit,
            } => {
                assert_eq!(session_id, "rail");
                sent.push((generation, from, limit));
            }
            Command::GetHistoryPage { .. } => panic!("hover text must not page history"),
            _ => {}
        }
    }
    assert_eq!(sent.iter().map(|s| s.1).collect::<Vec<_>>(), [0, 128, 256]);
    panel.update(cx, |panel, cx| {
        assert!(panel.unloaded_rail_prompt(0).is_none());
        for &(generation, from, limit) in &sent {
            panel.load_rail_prompts(generation, from, Ok(previews(from, limit, 301)), cx);
        }
        let rows = panel.transcript_render_rows();
        let index = panel.rail_index(&rows);
        // Assert the actual card text, not just the cache feeding it.
        for ordinal in [0, 150, 299] {
            assert_eq!(
                panel.rail_preview(&index, ordinal).prompt,
                format!("old request {ordinal}")
            );
        }
    });
    assert!(
        commands.try_recv().is_err(),
        "cached windows are not re-sent"
    );
}

#[gpui::test]
fn answers_from_before_a_rewind_are_dropped(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("rail".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        assert!(panel.unloaded_rail_prompt(3).is_none());
        let Ok(Command::GetPromptPreviews {
            generation, from, ..
        }) = commands.try_recv()
        else {
            panic!("hover requests its window")
        };
        panel.reset_rail_prompts();
        panel.load_rail_prompts(generation, from, Ok(previews(0, 10, 10)), cx);
        assert!(panel.unloaded_rail_prompt(3).is_none());
    });
}
