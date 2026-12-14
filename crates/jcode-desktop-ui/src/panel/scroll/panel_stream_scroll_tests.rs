use super::*;

#[gpui::test]
fn composer_wheel_does_not_move_transcript_at_editor_edge(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(
            "nested-wheel".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
    panel.update(vcx, |panel, cx| {
        *panel.items = (0..80)
            .map(|n| Item::Assistant(format!("History {n}")))
            .collect();
        panel.input.update(cx, |input, cx| {
            input.set_content("long draft line ".repeat(300), cx)
        });
        cx.notify();
    });
    vcx.run_until_parked();
    let input = panel.read_with(vcx, |panel, _| panel.input.clone());
    vcx.update(|window, cx| input.update(cx, |input, cx| input.editor_focus().focus(window, cx)));
    vcx.simulate_keystrokes("ctrl-home");
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        panel.stick_to_bottom = false;
        panel.transcript_list.scroll_to(gpui::ListOffset {
            item_ix: 30,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    vcx.run_until_parked();
    let scroll = input.read_with(vcx, |input, _| input.test_editor_scroll());
    let editor_before = scroll.offset().y;
    let before = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
    let position = vcx.debug_bounds("prompt-editor").unwrap().center();
    let wheel = |vcx: &mut gpui::VisualTestContext, position, y, touch_phase| {
        vcx.simulate_event(gpui::ScrollEvent {
            source: gpui::ScrollSource::Pointer,
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(y))),
            modifiers: Default::default(),
            touch_phase,
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
    };
    wheel(vcx, position, -40., gpui::TouchPhase::Started);
    assert!(scroll.offset().y < editor_before);
    let after = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
    assert_eq!(
        (after.item_ix, after.offset_in_item),
        (before.item_ix, before.offset_in_item)
    );
    scroll.set_offset(point(px(0.), -scroll.max_offset().y));
    vcx.update(|_, cx| cx.refresh_windows());
    vcx.run_until_parked();
    wheel(vcx, position, -100., gpui::TouchPhase::Moved);
    let edge = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
    assert_eq!(
        (edge.item_ix, edge.offset_in_item),
        (before.item_ix, before.offset_in_item),
        "transcript must not receive wheel at editor edge"
    );
    let transcript = vcx.debug_bounds("transcript").unwrap().center();
    wheel(vcx, transcript, -100., gpui::TouchPhase::Moved);
    let crossed = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
    assert_eq!(
        (crossed.item_ix, crossed.offset_in_item),
        (before.item_ix, before.offset_in_item)
    );
    wheel(vcx, transcript, 0., gpui::TouchPhase::Ended);
    wheel(vcx, transcript, -100., gpui::TouchPhase::Started);
    let fresh = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
    assert_ne!(
        (fresh.item_ix, fresh.offset_in_item),
        (before.item_ix, before.offset_in_item)
    );
}

#[gpui::test]
fn streaming_chunks_preserve_touchpad_reading_position(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(
            "scroll-stream".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
    panel.update(vcx, |panel, cx| {
        *panel.items = (0..30)
            .map(|n| Item::Assistant(format!("History {n}")))
            .collect();
        panel.apply(
            &ApiEvent::TextDelta {
                message_id: None,
                session_id: "scroll-stream".into(),
                text: "A streaming paragraph.\n\n".repeat(80),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    let transcript = vcx
        .debug_bounds("transcript-with-response")
        .or_else(|| vcx.debug_bounds("transcript"))
        .unwrap();
    vcx.simulate_event(gpui::ScrollEvent {
        source: gpui::ScrollSource::Pointer,
        position: transcript.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(240.))),
        modifiers: gpui::Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    vcx.run_until_parked();
    scroll_momentum_tests::settle(vcx);
    let before = panel.read_with(vcx, |panel, _| {
        assert!(!panel.stick_to_bottom);
        panel.transcript_list.logical_scroll_top()
    });
    for n in 0..8 {
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::TextDelta {
                    message_id: None,
                    session_id: "scroll-stream".into(),
                    text: format!("Chunk {n}.\n\n"),
                },
                cx,
            )
        });
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            let after = panel.transcript_list.logical_scroll_top();
            assert!(!panel.stick_to_bottom);
            assert_eq!(
                before.item_ix, after.item_ix,
                "chunk {n} changed the reading row"
            );
            assert_eq!(
                before.offset_in_item, after.offset_in_item,
                "chunk {n} changed the reading offset"
            );
        });
    }
}

#[gpui::test]
fn streaming_reasoning_settlement_preserves_history_position(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(
            "scroll-settle".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
    panel.update(vcx, |panel, cx| {
        *panel.items = (0..80)
            .map(|n| Item::Assistant(format!("History {n}")))
            .collect();
        panel.items.push(Item::Reasoning("First thought".into()));
        panel.apply(
            &ApiEvent::ReasoningDelta {
                session_id: "scroll-settle".into(),
                text: "More thinking".into(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    let transcript = vcx
        .debug_bounds("transcript-with-response")
        .or_else(|| vcx.debug_bounds("transcript"))
        .unwrap();
    vcx.simulate_event(gpui::ScrollEvent {
        source: gpui::ScrollSource::Pointer,
        position: transcript.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(300.))),
        modifiers: gpui::Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    vcx.run_until_parked();
    scroll_momentum_tests::settle(vcx);
    let before = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &ApiEvent::ReasoningDone {
                session_id: "scroll-settle".into(),
                duration_secs: None,
            },
            cx,
        )
    });
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, _| {
        let after = panel.transcript_list.logical_scroll_top();
        assert!(!panel.stick_to_bottom);
        assert_eq!(
            before.item_ix, after.item_ix,
            "settling a streamed row must not reset history"
        );
        assert_eq!(before.offset_in_item, after.offset_in_item);
    });
}

#[gpui::test]
fn upward_touchpad_between_chunk_and_paint_moves_from_visible_position(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(
            "scroll-race".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
    panel.update(vcx, |panel, cx| {
        *panel.items = vec![Item::Assistant("History paragraph.\n\n".repeat(80))];
        panel.apply(
            &ApiEvent::TextDelta {
                message_id: None,
                session_id: "scroll-race".into(),
                text: "Live reply".into(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    let transcript = vcx
        .debug_bounds("transcript-with-response")
        .or_else(|| vcx.debug_bounds("transcript"))
        .unwrap();
    let before = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
    vcx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.apply(
                &ApiEvent::TextDelta {
                    message_id: None,
                    session_id: "scroll-race".into(),
                    text: " more".into(),
                },
                cx,
            );
        });
        // Dispatch within the same update so test helpers cannot flush the
        // queued render between the chunk and the native input event.
        window.dispatch_event(
            gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: transcript.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(40.))),
                modifiers: gpui::Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
            }),
            cx,
        );
    });
    vcx.run_until_parked();
    scroll_momentum_tests::settle(vcx);
    panel.read_with(vcx, |panel, _| {
        let after = panel.transcript_list.logical_scroll_top();
        assert!(!panel.stick_to_bottom);
        assert_eq!(before.item_ix, after.item_ix);
        assert!(
            (f32::from(before.offset_in_item - after.offset_in_item) - 40.0).abs() < 0.01,
            "a streamed chunk must not eat an upward touchpad movement"
        );
    });
}

#[gpui::test]
fn small_upward_wheel_moves_from_the_tail_without_repinning(cx: &mut gpui::TestAppContext) {
    for streaming in [false, true] {
        for delta in [
            gpui::ScrollDelta::Lines(point(0., 0.035)),
            gpui::ScrollDelta::Pixels(point(px(0.), px(0.75))),
        ] {
            let (panel, vcx) = cx.add_window_view(|_, cx| {
                Panel::new(
                    "wheel-releases-tail".into(),
                    None,
                    None,
                    crate::harness::spawn_inert(),
                    cx,
                )
            });
            let handle = vcx.update(|window, _| window.window_handle());
            vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
            panel.update(vcx, |panel, cx| {
                *panel.items = vec![Item::Assistant("History paragraph.\n\n".repeat(80))];
                if streaming {
                    panel.apply(
                        &ApiEvent::TextDelta {
                            message_id: None,
                            session_id: "wheel-releases-tail".into(),
                            text: "Live reply".into(),
                        },
                        cx,
                    );
                }
                cx.notify();
            });
            vcx.run_until_parked();
            scroll_momentum_tests::settle(vcx);
            let position =
                |panel: &Panel, _: &App| panel.transcript_list.scroll_px_offset_for_scrollbar().y;
            let before = panel.read_with(vcx, |panel, cx| {
                assert!(panel.stick_to_bottom);
                assert!(position(panel, cx) < px(0.));
                position(panel, cx)
            });
            let transcript = vcx
                .debug_bounds("transcript-with-response")
                .or_else(|| vcx.debug_bounds("transcript"))
                .unwrap();
            vcx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: transcript.center(),
                delta,
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
            });
            vcx.run_until_parked();
            scroll_momentum_tests::settle(vcx);
            panel.read_with(vcx, |panel, cx| {
                assert!(
                    !panel.stick_to_bottom,
                    "upward wheel must release the tail: {delta:?}, streaming={streaming}"
                );
                assert!(
                    position(panel, cx) > before,
                    "upward wheel must move the viewport"
                );
            });
        }
    }
}

#[gpui::test]
fn returning_to_bottom_resumes_following_streamed_output(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(
            "scroll-follow".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
    panel.update(vcx, |panel, cx| {
        *panel.items = (0..80)
            .map(|n| Item::Assistant(format!("History {n}")))
            .collect();
        cx.notify();
    });
    vcx.run_until_parked();
    for mode in 0..3 {
        panel.update(vcx, |panel, cx| {
            if mode == 2 {
                panel.scroll_transcript_direct(300.0, cx);
            } else {
                panel.glide_transcript_input(-300.0, mode == 0, cx);
            }
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        panel.read_with(vcx, |panel, _| {
            assert!(!panel.stick_to_bottom, "scrolling up releases follow mode");
            assert!(!panel.transcript_end_visible);
        });
        panel.update(vcx, |panel, cx| {
            if mode == 2 {
                panel.scroll_transcript_direct(-100_000.0, cx);
            } else {
                panel.glide_transcript_input(100_000.0, mode == 0, cx);
            }
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        panel.read_with(vcx, |panel, _| {
            assert!(panel.transcript_end_visible);
            assert!(panel.stick_to_bottom, "manual catch-up resumes follow mode");
        });
        for n in 0..4 {
            panel.update(vcx, |panel, cx| {
                panel.apply(
                    &ApiEvent::TextDelta {
                        message_id: None,
                        session_id: "scroll-follow".into(),
                        text: format!("Chunk {n}.\n\n").repeat(20),
                    },
                    cx,
                )
            });
            vcx.run_until_parked();
            panel.read_with(vcx, |panel, _| {
                assert!(panel.stick_to_bottom);
                assert!(
                    panel.transcript_end_visible,
                    "streamed growth remains visible"
                );
            });
        }
    }
}

#[gpui::test]
fn native_scrollbar_catch_up_resumes_following_streamed_output(cx: &mut gpui::TestAppContext) {
    // Normal mouse-up, missed mouse-up recovered by hover, and track paging.
    for mode in 0..3 {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "scrollbar-follow".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
        panel.update(vcx, |panel, cx| {
            *panel.items = (0..80)
                .map(|n| Item::Assistant(format!("History {n}")))
                .collect();
            cx.notify();
        });
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| panel.scroll_transcript_direct(300., cx));
        vcx.run_until_parked();
        assert!(!panel.read_with(vcx, |panel, _| panel.stick_to_bottom));
        let thumb = vcx.debug_bounds("transcript-scrollbar").unwrap();
        if mode == 2 {
            let viewport = panel.read_with(vcx, |panel, _| panel.transcript_list.viewport_bounds());
            let track_bottom = point(thumb.center().x, viewport.bottom() - px(5.));
            assert!(track_bottom.y > thumb.bottom(), "click must hit the track");
            vcx.simulate_click(track_bottom, Default::default());
        } else {
            vcx.simulate_mouse_down(thumb.center(), gpui::MouseButton::Left, Default::default());
            vcx.run_until_parked();
            let destination = point(thumb.center().x, thumb.center().y + px(100_000.));
            vcx.simulate_mouse_move(destination, gpui::MouseButton::Left, Default::default());
            vcx.run_until_parked();
            panel.read_with(vcx, |panel, _| {
                assert!(panel.transcript_list.is_scrollbar_dragging());
                assert!(!panel.stick_to_bottom, "do not follow while thumb is held");
            });
            if mode == 0 {
                vcx.simulate_mouse_up(destination, gpui::MouseButton::Left, Default::default());
            } else {
                vcx.simulate_mouse_move(destination, None, Default::default());
            }
        }
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert!(!panel.transcript_list.is_scrollbar_dragging());
            assert!(
                panel.stick_to_bottom,
                "scrollbar mode {mode} must resume follow"
            );
            assert!(panel.transcript_end_visible);
        });
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::TextDelta {
                    message_id: None,
                    session_id: "scrollbar-follow".into(),
                    text: "New streamed paragraph.\n\n".repeat(80),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert!(panel.stick_to_bottom);
            assert!(
                panel.transcript_end_visible,
                "scrollbar mode {mode} must follow growth"
            );
        });
    }
}

/// Each streamed line grows the welcome layout's messages area one frame after
/// it is measured. That transient one-line overflow must not flash the
/// scrollbar, the jump chip, or scroll the first row away and back.
#[gpui::test]
fn startup_stream_growth_does_not_flash_scrollbar(cx: &mut gpui::TestAppContext) {
    for history in [false, true] {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new("grow".into(), None, None, crate::harness::spawn_inert(), cx)
        });
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
        if history {
            panel.update(vcx, |panel, cx| {
                *panel.items = (0..30)
                    .map(|n| Item::Assistant(format!("History {n}")))
                    .collect();
                cx.notify();
            });
        }
        vcx.run_until_parked();
        let mut seen = false;
        let mut previous_height = 0.0;
        for n in 0..40 {
            panel.update(vcx, |panel, cx| {
                panel.apply(
                    &ApiEvent::TextDelta {
                        message_id: None,
                        session_id: "grow".into(),
                        text: format!("line {n}\n\n"),
                    },
                    cx,
                )
            });
            for frame in 0..3 {
                vcx.executor()
                    .advance_clock(std::time::Duration::from_millis(16));
                vcx.update(|window, cx| window.simulate_next_frame(cx));
                vcx.run_until_parked();
                let present = vcx.debug_bounds("transcript-scrollbar").is_some();
                let chip = vcx.debug_bounds("latest-pill-anchor").is_some();
                let (height, offset) = panel.read_with(vcx, |panel, _| {
                    (
                        f32::from(panel.transcript_list.viewport_bounds().size.height),
                        f32::from(panel.transcript_list.scroll_px_offset_for_scrollbar().y),
                    )
                });
                assert!(
                    !seen || present,
                    "history={history} line {n} frame {frame}: scrollbar disappeared"
                );
                assert!(!chip, "history={history} line {n}: jump chip flashed");
                let growing = panel.read_with(vcx, |panel, _| panel.startup_growing());
                if !history && growing && height > previous_height + 0.5 {
                    assert!(!present, "line {n}: scrollbar shown while growing");
                    assert_eq!(offset, 0.0, "line {n}: first row scrolled away");
                }
                seen |= present;
                previous_height = previous_height.max(height);
            }
        }
        assert!(
            seen,
            "history={history}: overflowing stream shows a scrollbar"
        );
    }
}

/// Scrolled-up history continues beneath the floating composer instead of
/// stopping at a hard edge, while the live end still clears the composer.
#[gpui::test]
fn history_scrolls_beneath_floating_composer(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("dock".into(), None, None, crate::harness::spawn_inert(), cx);
        *panel.items = (0..80)
            .map(|n| Item::Assistant(format!("History {n}")))
            .collect();
        panel
    });
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
    vcx.run_until_parked();
    scroll_momentum_tests::settle(vcx);
    assert!(
        vcx.debug_bounds("composer-dock").is_some(),
        "composer floats"
    );
    let input = vcx.debug_bounds("prompt-input").unwrap();
    let viewport = panel.read_with(vcx, |panel, _| panel.transcript_list.viewport_bounds());
    assert!(
        viewport.bottom() >= input.bottom() - px(1.),
        "the transcript viewport extends beneath the composer: {viewport:?} {input:?}"
    );
    // At the live end the last row's content clears the entire dock, including
    // the veil that blocks clicks. The scroll gutter is outside the card.
    let last = vcx.debug_bounds("transcript-row-79").unwrap();
    let dock = vcx.debug_bounds("composer-dock").unwrap();
    assert!(
        dock.top() - last.bottom() >= px(TRANSCRIPT_BOTTOM_GAP - 0.5),
        "{last:?} must clear {dock:?}"
    );
    assert!(panel.read_with(vcx, |panel, _| panel.transcript_end_visible));
    assert!(vcx.debug_bounds("jump-to-latest").is_none());
    // The dock's height is measured after paint, so the scrollbar settles
    // on the frame after it.
    panel.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    let thumb = vcx.debug_bounds("transcript-scrollbar").unwrap();
    assert!(
        thumb.bottom() <= input.top(),
        "thumb ends above the composer"
    );

    panel.update(vcx, |panel, cx| panel.scroll_transcript_direct(400.0, cx));
    vcx.run_until_parked();
    scroll_momentum_tests::settle(vcx);
    // Some history row now paints behind the composer instead of being cut.
    let rows_under = (0..80)
        .filter(|n| {
            let selector: &'static str = format!("transcript-row-{n}").leak();
            vcx.debug_bounds(selector)
                .is_some_and(|row| row.bottom() > input.top() && row.top() < input.bottom())
        })
        .count();
    assert!(rows_under > 0, "history must continue under the composer");
    assert!(!panel.read_with(vcx, |panel, _| panel.transcript_end_visible));
    let chip = vcx
        .debug_bounds("jump-to-latest")
        .expect("jump chip while scrolled up");
    assert!(
        chip.bottom() <= input.top(),
        "jump chip floats above the composer"
    );
}
