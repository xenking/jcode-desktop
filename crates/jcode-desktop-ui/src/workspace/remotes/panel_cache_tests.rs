//! Count real Panel renders, not a surrogate cache implementation.
use super::*;
use crate::render_stats::test_renders;

fn count(panel: &gpui::Entity<Panel>) -> usize {
    test_renders::count(panel.entity_id())
}

#[gpui::test]
fn panel_cache_reuses_transcript_on_workspace_notifications(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("cached-panel", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    vcx.run_until_parked();
    // Settle camera and focus invalidations before measuring chrome-only work.
    for _ in 0..3 {
        workspace.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    let before = count(&panel);
    assert!(before > 0);
    for _ in 0..20 {
        workspace.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    assert_eq!(
        count(&panel),
        before,
        "chrome redraws must reuse the real transcript subtree"
    );
    panel.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(
        count(&panel) > before,
        "panel notifications must invalidate the cached subtree"
    );
}

#[gpui::test]
fn panel_cache_preserves_streaming_and_resize(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("cache-stream", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    vcx.run_until_parked();
    let before = count(&panel);
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &jcode_sdk::ApiEvent::TextDelta {
                message_id: None,
                session_id: "cache-stream".into(),
                text: "A visible streaming response".into(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(
        count(&panel) > before,
        "streaming must invalidate cached content"
    );
    let before = count(&panel);
    vcx.simulate_resize(gpui::size(px(900.), px(700.)));
    vcx.run_until_parked();
    assert!(
        count(&panel) > before,
        "resizing must relayout cached content"
    );
}

#[gpui::test]
fn panel_cache_descendant_composer_notifications_remain_live(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("cache-input", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    vcx.run_until_parked();
    vcx.update(|window, cx| window.focus(&panel.read(cx).input_focus_handle(cx), cx));
    vcx.run_until_parked();
    let before = count(&panel);
    vcx.simulate_keystrokes("cache");
    vcx.simulate_keystrokes("space");
    vcx.simulate_keystrokes("invalidation");
    vcx.run_until_parked();
    assert!(
        count(&panel) > before,
        "a descendant composer change must invalidate its cached parent"
    );
    assert_eq!(
        panel.read_with(vcx, |panel, cx| panel.snapshot(cx).draft.content),
        "cache invalidation"
    );
}

#[gpui::test]
fn typing_pauses_do_not_repaint_the_panel_while_the_caret_is_solid(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("caret-solid", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    vcx.run_until_parked();
    vcx.update(|window, cx| window.focus(&panel.read(cx).input_focus_handle(cx), cx));
    vcx.simulate_keystrokes("h i");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.simulate_next_frame(cx));
    vcx.run_until_parked();
    // A typing pause shorter than the solid caret phase. The caret is fully
    // opaque, so every composer frame here would re-render the whole chat
    // panel for nothing and compete with the next keystroke.
    let before = count(&panel);
    for _ in 0..12 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(34));
        vcx.run_until_parked();
    }
    assert!(
        count(&panel) - before <= 1,
        "solid caret repainted the panel {} times between keystrokes",
        count(&panel) - before
    );
    let input = panel.read_with(vcx, |panel, _| panel.input.clone());
    let before = count(&panel);
    let input_before = count_id(input.entity_id());
    for _ in 0..30 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(34));
        vcx.run_until_parked();
    }
    assert!(
        count_id(input.entity_id()) > input_before + 10,
        "caret breathing must keep animating"
    );
    assert!(
        count(&panel) - before <= 1,
        "caret breathing rebuilt the panel {} times",
        count(&panel) - before
    );
}

fn count_id(id: gpui::EntityId) -> usize {
    test_renders::count(id)
}

#[gpui::test]
fn focus_moves_and_new_panels_do_not_rerender_other_panels(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        for name in ["p0", "p1", "p2", "p3"] {
            workspace.push_test_panel(name, cx);
        }
        workspace
    });
    let panels: Vec<_> = (0..4)
        .map(|i| workspace.read_with(vcx, |w, _| w.test_panel(i).unwrap()))
        .collect();
    vcx.run_until_parked();
    for _ in 0..3 {
        workspace.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    let before: Vec<_> = panels.iter().map(count).collect();
    workspace.update_in(vcx, |w, window, cx| w.focus_left(&FocusLeft, window, cx));
    vcx.run_until_parked();
    let after: Vec<_> = panels.iter().map(count).collect();
    assert_eq!(
        after, before,
        "moving focus must reuse every panel's render"
    );
    workspace.update(vcx, |w, cx| w.push_test_panel("p4", cx));
    vcx.run_until_parked();
    let after: Vec<_> = panels.iter().map(count).collect();
    assert_eq!(after, before, "opening a panel must not rebuild the others");
}

#[gpui::test]
fn camera_pan_frames_skip_offscreen_panels(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        for name in ["p0", "p1", "p2", "p3"] {
            workspace.push_test_panel(name, cx);
        }
        workspace
    });
    let panels: Vec<_> = (0..4)
        .map(|i| workspace.read_with(vcx, |w, _| w.test_panel(i).unwrap()))
        .collect();
    vcx.run_until_parked();
    for _ in 0..3 {
        workspace.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    let before: Vec<_> = panels.iter().map(count).collect();
    for step in 0..10 {
        workspace.update(vcx, |w, cx| {
            let row = w.active_row;
            w.camera_target[row] = step as f32 * 13.0;
            w.camera_x[row] = step as f32 * 13.0;
            w.camera_started[row] = None;
            w.camera_dirty[row] = false;
            cx.notify();
        });
        vcx.run_until_parked();
    }
    let after: Vec<_> = panels.iter().map(count).collect();
    // Moving the camera changes every panel's bounds, so on-screen panels
    // are drawn again. Panels outside the viewport must not be built at all.
    let untouched = before.iter().zip(&after).filter(|(b, a)| b == a).count();
    assert!(
        untouched >= 1,
        "off-screen panels were rebuilt on every camera frame: {before:?} -> {after:?}"
    );
}

#[gpui::test]
fn panel_rebuilds_reuse_transcript_derived_data_until_items_change(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("derived", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel
            .items
            .extend((0..50).map(|n| crate::panel::Item::Assistant(format!("message {n}"))));
        cx.notify();
    });
    vcx.run_until_parked();
    let rows = |vcx: &mut gpui::VisualTestContext| {
        panel.read_with(vcx, |panel, _| panel.test_transcript_rows_ptr())
    };
    let before = rows(vcx);
    assert!(before.is_some());
    for _ in 0..5 {
        panel.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    assert_eq!(
        rows(vcx),
        before,
        "unchanged transcript must reuse its rows"
    );
    panel.update(vcx, |panel, cx| {
        panel
            .items
            .push(crate::panel::Item::Assistant("one more".into()));
        cx.notify();
    });
    vcx.run_until_parked();
    assert_ne!(
        rows(vcx),
        before,
        "a transcript change must rebuild its rows"
    );
    assert_eq!(
        panel.read_with(vcx, |panel, _| panel.test_transcript_row_count()),
        51
    );
}

#[gpui::test]
fn large_transcript_stream_keeps_one_live_row_and_reuses_settled_cache(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("large-cache-stream", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.items.clear();
        panel.items.extend(
            (0..4_800).map(|n| crate::panel::Item::Assistant(format!("Settled message {n}"))),
        );
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(
        panel.read_with(vcx, |p, _| p.test_transcript_row_count()),
        4_800
    );
    for index in 0..200 {
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &jcode_sdk::ApiEvent::TextDelta {
                    message_id: None,
                    session_id: "large-cache-stream".into(),
                    text: format!("chunk {index} "),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert_eq!(panel.read_with(vcx, |p, _| p.items.len()), 4_800);
        assert_eq!(
            panel.read_with(vcx, |p, _| p.test_transcript_row_count()),
            4_801
        );
        if index % 25 == 0 {
            let before = panel.read_with(vcx, |p, _| p.test_transcript_rows_ptr());
            panel.update(vcx, |_, cx| cx.notify());
            vcx.run_until_parked();
            assert_eq!(
                panel.read_with(vcx, |p, _| p.test_transcript_rows_ptr()),
                before
            );
        }
    }
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &jcode_desktop_harness::synthetic_turn_done("large-cache-stream"),
            cx,
        );
    });
    vcx.run_until_parked();
    panel.read_with(vcx, |p, _| {
        assert_eq!(p.items.len(), 4_802);
        assert!(
            matches!(&p.items[4_800], crate::panel::Item::Assistant(text)
                if text.starts_with("chunk 0 ") && text.ends_with("chunk 199 ")),
            "the streamed reply settles once"
        );
        assert!(
            matches!(&p.items[4_801], crate::panel::Item::ResponseStats(stats)
                if stats.at_ms.is_some() && stats.input_tokens.is_none()),
            "a reply without usage keeps its timestamp"
        );
        assert_eq!(p.test_transcript_row_count(), 4_801);
    });
    panel.update(vcx, |panel, cx| {
        panel.items.clear();
        panel
            .items
            .push(crate::panel::Item::Assistant("replacement".into()));
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(
        panel.read_with(vcx, |p, _| p.test_transcript_row_count()),
        1
    );
}

/// Renders of `name` recorded by `render_stats` on this test's thread.
fn view_renders(name: &str) -> u64 {
    crate::render_stats::snapshot()
        .into_iter()
        .find(|(view, _)| *view == name)
        .map_or(0, |(_, stat)| stat.renders)
}

#[gpui::test]
fn working_session_animation_ticks_do_not_rebuild_workspace_or_panel(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("working-ticks", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.status = "running_tools".into();
        cx.notify();
    });
    vcx.run_until_parked();
    for _ in 0..3 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(34));
        vcx.run_until_parked();
    }
    let workspace_before = view_renders("Workspace");
    let panel_before = view_renders("Panel");
    let ring_before = view_renders("TabOutline");
    let spinner_before = view_renders("Spinner");
    for _ in 0..30 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(17));
        vcx.run_until_parked();
    }
    let workspace = view_renders("Workspace") - workspace_before;
    let panel = view_renders("Panel") - panel_before;
    let ring = view_renders("TabOutline") - ring_before;
    let spinner = view_renders("Spinner") - spinner_before;
    eprintln!("workspace={workspace} panel={panel} ring={ring} spinner={spinner}");
    assert!(
        ring + spinner > 10,
        "working indicators must keep animating (ring {ring}, spinner {spinner})"
    );
    assert!(
        workspace <= 2 && panel <= 2,
        "decorative ticks rebuilt Workspace {workspace} and Panel {panel} times in 30 frames"
    );
}

#[gpui::test]
fn running_tool_row_pulses_do_not_rebuild_the_panel(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("running-tool", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &jcode_sdk::ApiEvent::ToolStart {
                session_id: "running-tool".into(),
                call_id: "call-1".into(),
                name: "bash".into(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    for _ in 0..3 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        vcx.run_until_parked();
    }
    let workspace_before = view_renders("Workspace");
    let panel_before = view_renders("Panel");
    let ticker_before = view_renders("Ticker");
    for _ in 0..20 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        vcx.run_until_parked();
    }
    let workspace = view_renders("Workspace") - workspace_before;
    let panel = view_renders("Panel") - panel_before;
    let ticker = view_renders("Ticker") - ticker_before;
    eprintln!("running tool: workspace={workspace} panel={panel} ticker={ticker}");
    assert!(
        ticker >= 15,
        "the running tool's pulse and clock must keep animating ({ticker} ticks)"
    );
    assert!(
        workspace <= 2 && panel <= 4,
        "a running tool row rebuilt Workspace {workspace} and Panel {panel} times in one second"
    );
}

/// Opening the composer's model picker over transcripts of growing size.
/// Real GPUI dispatch and frames with the test platform's text system, so
/// text shaping and GPU work are excluded: what remains is the Rust work an
/// open does on the UI thread.
#[gpui::test]
#[ignore = "manual model picker open profile"]
fn model_picker_open_profile(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("picker-open", cx);
        workspace
    });
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(1000.), px(900.)));
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &crate::harness::routing_fixture_runtime("picker-open", true),
            cx,
        );
        cx.notify();
    });
    vcx.run_until_parked();
    let body = "## Findings\n\nThe report covers **three** areas and a `code span`, with a longer paragraph that wraps across several lines in a normal panel width so layout has real work to do.\n\n- first point with [a link](https://example.com)\n- second point\n- third point\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n";
    for items in [0usize, 200, 1000, 3000] {
        panel.update(vcx, |panel, cx| {
            panel.items.clear();
            panel
                .items
                .extend((0..items).map(|n| crate::panel::Item::Assistant(format!("{n}. {body}"))));
            cx.notify();
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let chip = vcx
            .debug_bounds("panel-model")
            .expect("model chip")
            .center();
        let mut open = Vec::new();
        let mut close = Vec::new();
        let mut idle = Vec::new();
        for round in 0..16 {
            let start = Instant::now();
            panel.update(vcx, |_, cx| cx.notify());
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            let idle_ms = start.elapsed().as_secs_f64() * 1e3;
            let start = Instant::now();
            vcx.simulate_click(chip, gpui::Modifiers::default());
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            let open_ms = start.elapsed().as_secs_f64() * 1e3;
            assert!(
                vcx.debug_bounds("slash-command-overlay").is_some(),
                "picker opened"
            );
            let start = Instant::now();
            vcx.simulate_click(chip, gpui::Modifiers::default());
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            let close_ms = start.elapsed().as_secs_f64() * 1e3;
            if round >= 4 {
                idle.push(idle_ms);
                open.push(open_ms);
                close.push(close_ms);
            }
        }
        let p = |samples: &mut Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            (samples[samples.len() / 2], samples[samples.len() - 1])
        };
        println!(
            "PICKER_OPEN items={items} idle p50/max={:?} open p50/max={:?} close p50/max={:?}",
            p(&mut idle),
            p(&mut open),
            p(&mut close)
        );
    }
}

#[gpui::test]
fn distant_focus_and_fast_pans_skip_intermediate_transcripts(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.show_sidebar = false;
        for index in 0..10 {
            workspace.push_test_panel(&format!("skip-{index}"), cx);
            workspace.slots[index].panel.update(cx, |panel, cx| {
                panel.items.extend((0..128).map(|row| {
                    crate::panel::Item::Assistant(format!(
                        "Panel {index}, message {row}. **Status** reviewed and ready to test."
                    ))
                }));
                cx.notify();
            });
        }
        workspace
    });
    let panels: Vec<_> = (0..10)
        .map(|i| workspace.read_with(vcx, |w, _| w.test_panel(i).unwrap()))
        .collect();
    vcx.run_until_parked();
    let mut intermediate = 0;
    for touch in [false, true] {
        let before: Vec<_> = panels.iter().map(count).collect();
        let mut frames = Vec::new();
        let started = Instant::now();
        workspace.update_in(vcx, |w, window, cx| {
            if touch {
                let viewport = f32::from(window.viewport_size().width);
                w.pan_strip(0, viewport * 6., viewport * 5., viewport, true, window, cx);
                cx.notify();
            } else {
                w.set_active(9, cx);
            }
        });
        vcx.run_until_parked();
        frames.push(started.elapsed().as_micros());
        for step in 1..=8 {
            if !workspace.read_with(vcx, |w, _| w.camera_started[0].is_some()) {
                break;
            }
            let started = Instant::now();
            workspace.update(vcx, |w, cx| {
                let duration = if touch {
                    TOUCH_PAN_DURATION
                } else {
                    transition::policy(Transition::Focus).duration
                };
                w.camera_started[0] = Some(Instant::now() - duration * step / 8);
                cx.notify();
            });
            vcx.run_until_parked();
            frames.push(started.elapsed().as_micros());
        }
        let draws: Vec<_> = panels
            .iter()
            .zip(before)
            .map(|(p, b)| count(p) - b)
            .collect();
        eprintln!("camera touch={touch} draws={draws:?} frames_us={frames:?}");
        intermediate += draws[2..8].iter().sum::<usize>();
        assert!(
            vcx.debug_bounds(if touch { "panel-0" } else { "panel-9" })
                .is_some()
        );
    }
    assert_eq!(intermediate, 0);
}

#[gpui::test]
fn fresh_trackpad_events_do_not_postpone_a_pan_in_progress(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.show_sidebar = false;
        for name in ["left", "middle", "right", "end"] {
            workspace.push_test_panel(name, cx);
        }
        workspace
    });
    vcx.run_until_parked();
    workspace.update_in(vcx, |w, window, cx| {
        let viewport = f32::from(window.viewport_size().width);
        w.pan_strip(0, -60., viewport * 2., viewport, true, window, cx);
        let start = Instant::now() - TOUCH_PAN_DURATION / 2;
        w.camera_started[0] = Some(start);
        w.pan_strip(0, -60., viewport * 2., viewport, true, window, cx);
        assert_eq!(w.camera_started[0], Some(start));
        assert!(w.camera_touch_pan[0]);
        assert!(w.step_strip_camera(0, viewport, start + TOUCH_PAN_DURATION / 2));
        assert!(w.camera_x[0] > 50. && w.camera_x[0] < w.camera_target[0]);
        assert!(!w.step_strip_camera(0, viewport, start + TOUCH_PAN_DURATION));
        assert_eq!(w.camera_x[0], w.camera_target[0]);
    });
}

#[gpui::test]
fn adjacent_keyboard_focus_glides_by_one_panel(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.show_sidebar = false;
        for name in ["left", "middle", "right", "end"] {
            workspace.push_test_panel(name, cx);
        }
        workspace
    });
    vcx.simulate_resize(gpui::size(px(1600.), px(850.)));
    vcx.run_until_parked();
    workspace.update_in(vcx, |w, window, cx| {
        let viewport = f32::from(window.viewport_size().width);
        w.focus_right(&FocusRight, window, cx);
        w.focus_right(&FocusRight, window, cx);
        w.resolve_camera_target(viewport);
        assert_eq!(w.active, 2);
        let duration = transition::policy(Transition::Focus).duration;
        let start = w.camera_started[0].unwrap();
        let initial = w.camera_x[0];
        let target = w.camera_target[0];
        assert!(w.step_strip_camera(0, viewport, start + duration / 2));
        assert!(initial < w.camera_x[0] && w.camera_x[0] < target);
        assert!(!w.step_strip_camera(0, viewport, start + duration));
        assert_eq!(w.camera_x[0], target);
        w.focus_left(&FocusLeft, window, cx);
        assert_eq!(w.active, 1);
        let input = w.test_panel(1).unwrap().read(cx).input_focus_handle(cx);
        assert!(input.is_focused(window));
    });
}
