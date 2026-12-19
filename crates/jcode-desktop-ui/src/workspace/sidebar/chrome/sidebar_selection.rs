use super::*;

#[derive(Default)]
pub(super) struct Selection {
    ids: HashSet<String>,
    anchor: Option<String>,
}

impl Selection {
    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn select_all(&mut self, order: &[String]) {
        self.ids = order.iter().cloned().collect();
        self.anchor = order.first().cloned();
    }

    pub fn clear(&mut self) {
        self.ids.clear();
        self.anchor = None;
    }

    /// Selected IDs in sidebar order, so bulk actions apply top to bottom.
    pub fn ordered(&self, order: &[String]) -> Vec<String> {
        order
            .iter()
            .filter(|id| self.ids.contains(*id))
            .cloned()
            .collect()
    }

    pub fn remove(&mut self, id: &str) {
        self.ids.remove(id);
    }

    pub fn retain(&mut self, order: &[String]) {
        // Single selections are common and need no index. Large shift ranges
        // otherwise rescan the entire order once per selected session.
        if self.ids.len() > 8 && order.len() > 8 {
            let visible: HashSet<&str> = order.iter().map(String::as_str).collect();
            self.ids.retain(|id| visible.contains(id.as_str()));
            if self
                .anchor
                .as_deref()
                .is_some_and(|id| !visible.contains(id))
            {
                self.anchor = None;
            }
            return;
        }
        self.ids.retain(|id| order.contains(id));
        if self.anchor.as_ref().is_some_and(|id| !order.contains(id)) {
            self.anchor = None;
        }
    }

    pub fn click(&mut self, id: &str, order: &[String], shift: bool, toggle: bool) {
        if shift {
            let anchor = self
                .anchor
                .as_ref()
                .and_then(|id| order.iter().position(|s| s == id));
            let target = order.iter().position(|s| s == id);
            if let (Some(a), Some(b)) = (anchor, target) {
                if !toggle {
                    self.ids.clear();
                }
                self.ids.extend(order[a.min(b)..=a.max(b)].iter().cloned());
                return;
            }
        }
        if !toggle {
            self.ids.clear();
        }
        if !toggle || !self.ids.remove(id) {
            self.ids.insert(id.to_owned());
        }
        self.anchor = Some(id.to_owned());
    }
}

impl Workspace {
    /// Move the selected open sessions onto workspace `row`. Reversible:
    /// nothing closes, and sessions in another machine's space stay put.
    /// Returns how many panels moved.
    pub(super) fn move_sidebar_sessions_to_row(
        &mut self,
        ids: &[String],
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if row >= self.row_count() {
            return 0;
        }
        let mut moved = None;
        let mut count = 0;
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.closing
                || slot.row == row
                || slot.row / ROWS_PER_SPACE != row / ROWS_PER_SPACE
                || !ids.iter().any(|id| *id == slot.panel.session_id(cx))
            {
                continue;
            }
            slot.row = row;
            count += 1;
            moved.get_or_insert(index);
        }
        if let Some(index) = moved {
            self.row_focus[row] = Some(self.slots[index].panel.entity_id());
            self.begin_map_navigation(row);
            self.active_row = row;
            self.set_active(index, cx);
            self.retarget_camera();
            self.focus_active(window, cx);
            cx.notify();
        }
        count
    }

    /// Pin (bookmark) or unpin every selected session.
    pub(super) fn pin_sidebar_sessions(
        &mut self,
        ids: &[String],
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        for id in ids {
            self.set_session_pinned(id, pinned, cx);
        }
    }

    pub(super) fn close_sidebar_sessions(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let original = self.slots.get(self.active).map(|s| s.panel.entity_id());
        // Resolve IDs on each iteration: the default-directory close path can
        // remove a slot immediately, while ordinary panels animate out.
        for id in ids {
            if let Some(index) = self
                .slots
                .iter()
                .position(|s| !s.closing && s.panel.session_id(cx) == id)
            {
                self.set_active(index, cx);
                self.close_panel(&ClosePanel, window, cx);
            }
            self.sidebar_selection.remove(&id);
        }
        if let Some(index) = self
            .slots
            .iter()
            .position(|s| !s.closing && Some(s.panel.entity_id()) == original)
        {
            self.set_active(index, cx);
        } else if self.slots.get(self.active).is_none_or(|s| s.closing)
            && let Some(index) = self.slots.iter().position(|s| !s.closing)
        {
            self.set_active(index, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn sidebar_only_keeps_this_windows_past_sessions(cx: &mut gpui::TestAppContext) {
        use super::super::tests::session_info;
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("open", cx);
            let mut external = session_info("external", Some("External user"));
            external.user_connected = true;
            workspace.sessions = vec![
                session_info("open", None),
                session_info("old", None),
                session_info("closed-here", None),
                external,
            ];
            workspace
                .sidebar_closed_sessions
                .insert("closed-here".into());
            workspace
        });
        vcx.run_until_parked();
        workspace.read_with(vcx, |w, _| {
            let ids = w
                .sidebar_session_layout
                .iter()
                .map(|row| row.session_id.as_str())
                .collect::<Vec<_>>();
            for id in ["open", "external", "closed-here"] {
                assert!(ids.contains(&id), "{id} must stay in the sidebar");
            }
            assert!(
                !ids.contains(&"old"),
                "older history stays out of this window"
            );
            assert_eq!(w.sessions.len(), 4, "durable history must stay available");
        });
        assert!(vcx.debug_bounds("sidebar-history-toggle").is_none());
    }

    #[test]
    fn large_range_prunes_hidden_rows_and_preserves_unselected_anchor() {
        let order: Vec<_> = (0..64).map(|i| format!("session-{i}")).collect();
        let mut selection = Selection::default();
        selection.click(&order[0], &order, false, false);
        selection.click(&order[63], &order, true, false);
        selection.click(&order[20], &order, false, true);
        selection.retain(&order[16..48]);
        assert_eq!(selection.ids.len(), 31);
        assert!(!selection.contains(&order[20]));
        assert_eq!(selection.anchor.as_ref(), Some(&order[20]));
        selection.retain(&order[32..]);
        assert_eq!(selection.ids.len(), 16);
        assert!(selection.anchor.is_none());
    }

    #[test]
    fn range_selection_keeps_anchor_and_prunes_removed_sessions() {
        let order = ["a", "b", "c", "d"].map(String::from);
        let mut s = Selection::default();
        s.click("b", &order, false, false);
        s.click("d", &order, true, false);
        assert_eq!(s.ids, ["b", "c", "d"].map(String::from).into());
        s.click("a", &order, true, false);
        assert_eq!(s.ids, ["a", "b"].map(String::from).into());
        s.click("d", &order, false, true);
        s.click("b", &order, false, true);
        assert_eq!(s.ids, ["a", "d"].map(String::from).into());
        s.retain(&order[2..]);
        assert_eq!(s.ids, ["d"].map(String::from).into());
        s.click("c", &order[2..], true, false);
        assert_eq!(s.ids, ["c"].map(String::from).into());
    }

    #[gpui::test]
    fn legacy_past_seeds_even_when_catalog_is_unchanged(cx: &mut gpui::TestAppContext) {
        use super::super::tests::session_info;
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.sessions = vec![session_info("past", None)];
            workspace.seed_sidebar_past = true;
            workspace
        });
        workspace.update(vcx, |workspace, cx| {
            let sessions = workspace.sessions.clone();
            assert!(workspace.apply(Update::Sessions { sessions }, cx));
            assert!(workspace.sidebar_closed_sessions.contains("past"));
            assert!(!workspace.seed_sidebar_past);
        });
    }

    #[gpui::test]
    fn past_sessions_survive_reload_and_window_recovery(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace
                .sidebar_closed_sessions
                .insert("closed-here".into());
            workspace
        });
        workspace.update_in(vcx, |workspace, window, cx| {
            let reload = workspace.snapshot_for_reload(window, cx).unwrap();
            let reload = WorkspaceSnapshot::decode(&reload.encode().unwrap()).unwrap();
            assert_eq!(
                reload.sidebar_closed_sessions,
                workspace.sidebar_closed_sessions
            );
            let recovered = workspace.snapshot(window, cx).unwrap();
            let recovered = WorkspaceSnapshot::decode(&recovered.encode().unwrap()).unwrap();
            assert!(recovered.sidebar_closed_sessions.contains("closed-here"));
            workspace.apply_snapshot(reload, cx);
            assert!(workspace.sidebar_closed_sessions.contains("closed-here"));
            assert!(!workspace.seed_sidebar_past);
            // Snapshots from older releases dropped Past on restart. Reseed it.
            let mut legacy = recovered;
            legacy.sidebar_closed_sessions.clear();
            legacy.sidebar_past_persisted = false;
            workspace.apply_snapshot(legacy, cx);
            assert!(workspace.seed_sidebar_past);
        });
    }

    #[gpui::test]
    fn empty_upgrade_snapshot_waits_for_real_history_and_seeds_only_once(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::tests::session_info;
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.push_test_panel("session_open", cx);
            w
        });
        workspace.update_in(vcx, |w, window, cx| {
            let old = w.snapshot(window, cx).unwrap();
            assert!(old.sidebar_past_persisted && old.sidebar_closed_sessions.is_empty());
            w.apply_snapshot(old, cx);
            w.apply(Update::Sessions { sessions: vec![] }, cx);
            let mut connected = session_info("external", None);
            connected.user_connected = true;
            let mut child = session_info("worker", None);
            child.parent_session_id = Some("session_open".into());
            let mut archived = session_info("archived", None);
            archived.archived = true;
            w.apply(
                Update::Sessions {
                    sessions: vec![
                        connected,
                        child,
                        archived,
                        session_info(Panel::STARTUP_SESSION_ID, None),
                    ],
                },
                cx,
            );
            assert!(w.seed_sidebar_past);
            assert!(w.sidebar_closed_sessions.is_empty());
            let early = w.snapshot_for_reload(window, cx).unwrap();
            assert!(!early.sidebar_past_persisted);
            w.apply_snapshot(early, cx);
            let history = session_info("prior", Some("Previous chat"));
            w.apply(
                Update::Sessions {
                    sessions: vec![history.clone()],
                },
                cx,
            );
            assert!(!w.seed_sidebar_past);
            w.apply(
                Update::Sessions {
                    sessions: vec![history, session_info("later", None)],
                },
                cx,
            );
            assert_eq!(w.sidebar_closed_sessions, HashSet::from(["prior".into()]));
            assert!(w.snapshot(window, cx).unwrap().sidebar_past_persisted);
            cx.notify();
        });
        vcx.run_until_parked();
        workspace.read_with(vcx, |w, _| {
            let ids = w
                .sidebar_session_layout
                .iter()
                .map(|row| row.session_id.as_str())
                .collect::<Vec<_>>();
            assert!(
                ids.contains(&"prior"),
                "recovered chat must be clickable: {ids:?}"
            );
            assert!(!ids.contains(&"later"));
        });
    }

    #[gpui::test]
    fn auxiliary_windows_never_reseed_primary_history(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) =
            cx.add_window_view(|_, cx| Workspace::for_test(learning::Coach::new(), cx));
        workspace.update_in(vcx, |w, window, cx| {
            for arg in ["--single-panel", "--resume", "--no-sidebar", "--workspace"] {
                w.launch.args = vec![arg.into()];
                let mut snapshot = w.snapshot(window, cx).unwrap();
                snapshot.sidebar_past_persisted = false;
                w.apply_snapshot(snapshot, cx);
                assert!(!w.seed_sidebar_past, "{arg}");
            }
        });
    }

    #[test]
    fn startup_history_prioritizes_pins_then_recent_closed_threads() {
        use super::super::tests::session_info;
        let sessions = (0..50)
            .map(|i| {
                let mut s = session_info(&format!("chat-{i}"), None);
                s.saved = i == 0;
                s.updated_at_ms = Some(i);
                s
            })
            .collect::<Vec<_>>();
        let ids = sidebar_past_seed(&sessions, &HashSet::from(["chat-49"]));
        assert_eq!(ids.len(), SIDEBAR_PAST_SEED);
        assert_eq!(&ids[..3], ["chat-0", "chat-48", "chat-47"]);
        assert!(!ids.contains(&"chat-1".into()));
    }
}

#[cfg(test)]
mod interaction_tests {
    use super::*;

    fn exercise_sidebar(cx: &mut gpui::TestAppContext, mode: crate::config::LayoutMode) {
        cx.update(crate::bind_workspace_keys);
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.layout_mode = mode;
            for id in ["first", "second", "third", "fourth"] {
                w.push_test_panel(id, cx);
                w.sessions.push(jcode_sdk::SessionInfo {
                    user_connected: false,
                    session_id: id.into(),
                    working_dir: None,
                    title: Some(id.into()),
                    status: "idle".into(),
                    transcript_bytes: None,
                    saved: false,
                    updated_at_ms: None,
                    last_active_at_ms: None,
                    archived: false,
                    archived_at_ms: None,
                    save_label: None,
                    parent_session_id: None,
                    agent_label: None,
                    swarm_status: None,
                    spawn_grant: None,
                    edit_stats: None,
                    context: None,
                });
            }
            w
        });
        vcx.run_until_parked();
        let first = vcx.debug_bounds("sidebar-session-0").unwrap();
        vcx.simulate_click(first.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let third = vcx.debug_bounds("sidebar-session-2").unwrap();
        vcx.simulate_click(
            third.center(),
            gpui::Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        vcx.run_until_parked();
        workspace.read_with(vcx, |w, cx| {
            assert_eq!(w.sidebar_selection.ids.len(), 3);
            assert_eq!(
                w.slots[w.active].panel.session_id(cx),
                "first",
                "range selection must not navigate"
            );
        });
        let close = vcx.debug_bounds("sidebar-close-selected").unwrap();
        vcx.simulate_click(close.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        workspace.read_with(vcx, |w, cx| {
            let live = w
                .slots
                .iter()
                .filter(|s| !s.closing)
                .map(|s| s.panel.session_id(cx).to_owned())
                .collect::<Vec<_>>();
            assert_eq!(live, ["fourth"]);
            assert!(w.sidebar_selection.ids.is_empty());
            assert_eq!(w.sessions.len(), 4, "closing must preserve session history");
            assert_eq!(
                w.sidebar_closed_sessions,
                ["first", "second", "third"].map(String::from).into()
            );
        });
        // Past rows appear after the closing panels finish fading out.
        workspace.update_in(vcx, |w, window, cx| {
            w.remove_finished_closing_panels(Instant::now() + Duration::from_secs(1), window, cx);
            cx.notify();
        });
        vcx.run_until_parked();
        workspace.read_with(vcx, |w, _| {
            for id in ["first", "second", "third"] {
                let row = w
                    .sidebar_session_layout
                    .iter()
                    .find(|row| row.session_id == id);
                assert!(
                    row.is_some_and(|row| !row.open),
                    "closed session must remain as Past"
                );
            }
        });
        // The inline close must not bubble into the row and reopen the panel.
        let index = workspace.read_with(vcx, |w, _| {
            w.sidebar_session_layout
                .iter()
                .position(|row| row.open)
                .unwrap()
        });
        let row = vcx
            .debug_bounds(format!("sidebar-session-{index}").leak())
            .unwrap();
        vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
        vcx.run_until_parked();
        let close = vcx
            .debug_bounds(format!("sidebar-close-{index}").leak())
            .unwrap();
        vcx.simulate_click(close.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        workspace.read_with(vcx, |w, _| assert!(w.slots.iter().all(|s| s.closing)));
    }

    #[gpui::test]
    fn shift_click_and_bulk_close_folder_sidebar(cx: &mut gpui::TestAppContext) {
        exercise_sidebar(cx, crate::config::LayoutMode::FolderTabs);
    }

    #[gpui::test]
    fn shift_click_and_bulk_close_normal_sidebar(cx: &mut gpui::TestAppContext) {
        exercise_sidebar(cx, crate::config::LayoutMode::Normal);
    }

    /// Real pointer clicks drive every reversible bulk action; none closes
    /// or deletes a session.
    #[gpui::test]
    fn bulk_bar_selects_all_pins_moves_and_clears(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (bridge, commands) = harness::spawn_recording();
        let ids = ["home", "away-a", "away-b"];
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.set_test_bridge(bridge);
            for id in ids {
                w.push_test_panel(id, cx);
                w.sessions
                    .push(crate::workspace::tests::session_info(id, Some(id)));
            }
            w.slots[1].row = 1;
            w.slots[2].row = 1;
            w.set_active(0, cx);
            w
        });
        vcx.run_until_parked();
        let ctrl = gpui::Modifiers {
            control: true,
            ..Default::default()
        };
        let click = |vcx: &mut gpui::VisualTestContext, sel: &'static str, m| {
            let b = vcx
                .debug_bounds(sel)
                .unwrap_or_else(|| panic!("{sel} missing"));
            vcx.simulate_click(b.center(), m);
            vcx.run_until_parked();
        };
        assert!(vcx.debug_bounds("sidebar-selection-bar").is_none());
        click(vcx, "sidebar-session-0", ctrl);
        workspace.read_with(vcx, |w, _| assert_eq!(w.sidebar_selection.len(), 1));
        let controls = [
            "sidebar-move-selected",
            "sidebar-pin-selected",
            "sidebar-select-all",
            "sidebar-clear-selection",
            "sidebar-close-selected",
        ];
        let bar = vcx.debug_bounds("sidebar-selection-bar").unwrap();
        for control in controls {
            let bounds = vcx.debug_bounds(control).unwrap();
            assert_eq!(bounds.center().y, bar.center().y, "{control}");
            assert!(bounds.right() <= bar.right(), "{control} overflows");
        }
        click(vcx, "sidebar-select-all", gpui::Modifiers::none());
        workspace.read_with(vcx, |w, _| assert_eq!(w.sidebar_selection.len(), 3));
        assert!(vcx.debug_bounds("sidebar-select-all").is_none());

        click(vcx, "sidebar-pin-selected", gpui::Modifiers::none());
        let mut pinned = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let Command::SetSessionSaved { session_id, saved } = command {
                pinned.push((session_id, saved));
            }
        }
        pinned.sort();
        let mut expected: Vec<_> = ids.iter().map(|id| (id.to_string(), true)).collect();
        expected.sort();
        assert_eq!(pinned, expected);
        workspace.read_with(vcx, |w, _| {
            assert!(w.sessions.iter().all(|s| s.saved));
            assert_eq!(w.sidebar_selection.len(), 3, "pinning keeps the selection");
        });
        // All pinned: the same control now unpins, so the action is reversible.
        click(vcx, "sidebar-pin-selected", gpui::Modifiers::none());
        workspace.read_with(vcx, |w, _| assert!(w.sessions.iter().all(|s| !s.saved)));

        click(vcx, "sidebar-move-selected", gpui::Modifiers::none());
        workspace.read_with(vcx, |w, _| {
            assert!(w.slots.iter().all(|s| s.row == 0 && !s.closing));
            assert_eq!(w.active_row, 0);
            assert_eq!(w.sessions.len(), 3);
        });

        click(vcx, "sidebar-clear-selection", gpui::Modifiers::none());
        workspace.read_with(vcx, |w, _| assert!(w.sidebar_selection.is_empty()));
        assert!(vcx.debug_bounds("sidebar-selection-bar").is_none());
    }

    #[gpui::test]
    fn move_selection_never_crosses_machine_spaces(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.push_test_panel("local", cx);
            w
        });
        vcx.update(|window, cx| {
            workspace.update(cx, |w, cx| {
                let beyond = w.row_count();
                assert_eq!(
                    w.move_sidebar_sessions_to_row(&["local".into()], beyond, window, cx),
                    0
                );
                assert_eq!(w.slots[0].row, 0);
            })
        });
    }

    #[gpui::test]
    fn closing_selection_across_rows_preserves_unselected_focus(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            for id in ["keep", "close-a", "close-b"] {
                w.push_test_panel(id, cx);
            }
            w.slots[2].row = 1;
            w
        });
        vcx.update(|window, cx| {
            workspace.update(cx, |w, cx| {
                w.set_active(0, cx);
                w.close_sidebar_sessions(vec!["close-a".into(), "close-b".into()], window, cx);
                assert_eq!(w.active, 0);
                assert_eq!(w.active_row, 0);
                assert!(!w.slots[0].closing);
                assert!(w.slots[1].closing && w.slots[2].closing);
            })
        });
    }
}
