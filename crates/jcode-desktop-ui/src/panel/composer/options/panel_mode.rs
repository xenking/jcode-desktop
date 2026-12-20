//! Session modes are skills pinned to a session by the runtime.
use super::*;

#[cfg(test)]
#[path = "panel_draft_mode_tests.rs"]
mod draft_tests;

impl Panel {
    pub(super) fn seed_mode_picker_fixture(&mut self, cx: &mut Context<Self>) {
        self.apply(&ApiEvent::RuntimeCommandResult {
            session_id: self.session_id.clone(), command: jcode_sdk::api::RuntimeCommand::Skills,
            data: serde_json::json!({"pinned_skills": ["selfdev", "swarm", "poteto-mode"], "skills": [
                {"name": "poteto-mode", "description": "Concise development style with deliberate subagents, plain prose, simple code and verified work. Use for requests to work in this style.", "icon": "crown", "package": "Poteto", "mode": true, "source": "user", "path": "/Users/example/.jcode/skills/poteto-mode/SKILL.md"},
                {"name": "selfdev", "description": "Work on Jcode", "source": "user"},
                {"name": "swarm", "description": "Coordinate agents", "package": "Poteto", "source": "user"},
                {"name": "plan", "description": "Generate an implementation plan", "mode": true, "source": "project", "path": "/workspace/.jcode/skills/plan/SKILL.md"},
                {"name": "debug", "description": "Pinpoint the root cause of an issue", "mode": true},
                {"name": "multitask", "description": "Orchestrate multiple subagents in parallel", "mode": true},
                {"name": "ask", "description": "Answer questions without making edits", "mode": true},
                {"name": "quiet", "description": "Keep output brief", "mode": true, "icon": "moon"},
                {"name": "verify-jcode", "description": "Verify the real CLI and TUI after a behavior or rendering change by driving an isolated instance and inspecting its frames"},
                {"name": "write-guide", "description": "Write product documentation"}
            ]}), message: String::new(),
        }, cx);
        self.mcp_servers = Some(vec![
            crate::input::mcp_servers::Server::fixture("docs", true, &["search", "fetch", "read"]),
            crate::input::mcp_servers::Server::fixture("tracker", false, &[]),
        ]);
    }

    pub(super) fn load_draft_skills(&mut self, cx: &mut Context<Self>) {
        if self.is_remote_draft() {
            // This machine's skills and pins say nothing about the draft's
            // machine: ask it, as a local draft asks this one.
            self.skills.clear();
            self.mode_catalog.clear();
            self.active_skill = None;
            self.pinned_modes.clear();
            self.draft_config.modes.clear();
            self.sync_mode_menu(cx);
            self.bridge.send(Command::LoadRemoteDraftSkills {
                request_id: self.session_id.clone(),
                working_dir: self.working_dir.clone(),
            });
            return;
        }

        let draft = self.session_id.clone();
        let cwd = self.working_dir.clone();
        let directory = cwd.clone();
        let skills = cx.background_executor().spawn(async move {
            let skill_root = directory.as_deref().map(std::path::Path::new);
            let registry = jcode_base::skill::SkillRegistry::load_for_working_dir(skill_root);
            registry
                .map(|registry| {
                    let entries = registry
                        .list()
                        .into_iter()
                        .map(|skill| skill.listing_entry())
                        .collect::<Vec<_>>();
                    crate::mode_catalog::skill_listing(&entries)
                })
                .unwrap_or_default()
        });
        cx.spawn(async move |panel, cx| {
            let (skills, catalog) = skills.await;
            let _ = panel.update(cx, |panel, cx| {
                if !panel.is_pending_session()
                    || panel.session_id != draft
                    || panel.working_dir != cwd
                {
                    return;
                }
                panel.skills = skills;
                panel.mode_catalog = catalog;
                panel.sync_mode_menu(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The draft's machine answered which skills it offers in `working_dir`.
    /// A reply for a folder or session this panel has since left is stale.
    pub(crate) fn receive_remote_draft_skills(
        &mut self,
        working_dir: Option<String>,
        result: Result<Vec<serde_json::Value>, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_remote_draft() || self.working_dir != working_dir {
            return;
        }
        // Without a list the menu still offers Attach and MCP, as before.
        let Ok(entries) = result else { return };
        (self.skills, self.mode_catalog) = crate::mode_catalog::skill_listing(&entries);
        self.sync_mode_menu(cx);
        cx.notify();
    }

    /// The rows of the open `+` menu, or nothing when it is closed.
    #[cfg(test)]
    pub(crate) fn context_menu_values_for_test(&self, cx: &App) -> Vec<String> {
        self.picker_search
            .as_ref()
            .filter(|(kind, _)| *kind == PickerKind::Context)
            .map(|(_, menu)| menu.read(cx).command_suggestion_values())
            .unwrap_or_default()
    }

    /// Read the MCP files off the UI thread for the `+` menu's MCP submenu.
    /// A remote session runs its servers elsewhere, so this machine's files
    /// say nothing about them.
    pub(in crate::panel) fn load_mcp_servers(&mut self, cx: &mut Context<Self>) {
        if self.is_remote_draft() || crate::harness::is_remote_session(&self.session_id) {
            self.mcp_servers = Some(Vec::new());
            return;
        }
        // Tests and offline captures keep out of the developer's real MCP files.
        if cfg!(test) || crate::harness::screenshot_mode() {
            return;
        }
        let root = self
            .composer_context_root()
            .map(std::path::Path::to_path_buf);
        let requested = root.clone();
        let servers = cx
            .background_executor()
            .spawn(async move { crate::input::mcp_servers::load(root.as_deref()) });
        cx.spawn(async move |panel, cx| {
            let servers = servers.await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.composer_context_root() != requested.as_deref()
                    || panel.is_remote_draft()
                    || crate::harness::is_remote_session(&panel.session_id)
                {
                    return;
                }
                panel.mcp_servers = Some(servers.clone());
                if let Some((PickerKind::Context, search)) = &panel.picker_search {
                    search.update(cx, |input, cx| input.set_mcp_servers(Some(servers), cx));
                }
            });
        })
        .detach();
    }

    pub(super) fn select_draft_mode(&mut self, argument: &str, cx: &mut Context<Self>) {
        if argument.is_empty() {
            self.open_picker_search(PickerKind::Mode, cx);
            self.focus_pending = true;
            cx.notify();
            return;
        }
        let toggle = argument.strip_prefix("toggle ");
        let name = toggle.unwrap_or(argument);
        let modes = &mut self.draft_config.modes;
        if name == "off" {
            modes.clear();
        } else if !self.skills.iter().any(|(skill, _)| skill == name) {
            self.effort_notice(format!("Unknown mode: {name}"), cx);
            return;
        } else if toggle.is_some() {
            jcode_base::skill::toggle_session_mode(modes, name);
        } else {
            *modes = vec![name.to_owned()];
        }
        self.pinned_modes.clone_from(modes);
        self.sync_mode_menu(cx);
        cx.notify();
    }

    pub(super) fn picker_catalog(&self) -> crate::mode_catalog::ModeCatalog {
        let mut catalog = self.mode_catalog.clone();
        for name in self.mode_names() {
            if let Some(state) = self.skill_suggestion.mode_state(name) {
                catalog.entry(name.clone()).or_default().phase =
                    Some((state.label.clone(), state.icon.clone()));
            }
        }
        catalog
    }

    /// Keep the composer's `/mode` menu current after local or runtime changes.
    /// Deferred: `/mode` results can arrive inside the composer's callbacks.
    pub(super) fn sync_mode_menu(&self, cx: &mut Context<Self>) {
        let modes = self.mode_names().to_vec();
        let catalog = self.picker_catalog();
        let skills = self.skills.clone();
        let input = self.input.clone();
        let search = self
            .picker_search
            .as_ref()
            .map(|(_, search)| search.clone());
        cx.defer(move |cx| {
            input.update(cx, |input, cx| {
                input.set_skills(skills.clone(), cx);
                input.set_current_modes(modes.clone(), catalog.clone(), cx);
            });
            if let Some(search) = search {
                search.update(cx, |input, cx| {
                    input.set_skills(skills, cx);
                    input.set_current_modes(modes, catalog, cx);
                });
            }
        });
    }

    pub(super) fn toggle_context_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_side_document() {
            return;
        }
        if self
            .picker_search
            .as_ref()
            .is_some_and(|(kind, _)| *kind == PickerKind::Context)
        {
            self.picker_search = None;
        } else {
            if self.model_picker_open {
                self.model_picker_open = false;
            }
            self.login = None;
            self.recovery_picker_open = false;
            self.open_picker_search(PickerKind::Context, cx);
        }
        self.focus_input(window, cx);
        cx.notify();
    }

    pub(super) fn mode_names(&self) -> &[String] {
        if self.pinned_modes.is_empty() {
            self.active_skill.as_slice()
        } else {
            &self.pinned_modes
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn context_picker_does_not_scan_local_paths_for_remote_sessions(cx: &mut gpui::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        for id in ["ssh://host/session", "cloud://account/session"] {
            let panel = cx.new(|cx| {
                Panel::new(
                    id.into(),
                    None,
                    Some(directory.path().display().to_string()),
                    crate::harness::spawn_inert(),
                    cx,
                )
            });
            panel.update(cx, |panel, cx| {
                assert!(panel.composer_context_root().is_none());
                panel.open_picker_search(PickerKind::Context, cx);
                let (_, search) = panel.picker_search.as_ref().unwrap();
                assert!(search.read(cx).context_root().is_none());
                assert_eq!(search.read(cx).command_suggestion_values(), ["Attach…"]);
            });
        }
    }

    #[gpui::test]
    fn the_context_picker_keeps_one_trigger_with_or_without_active_modes(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::bind_workspace_keys);
        let bridge = crate::harness::spawn_inert();
        let (panel, vcx) = cx
            .add_window_view(|_, cx| Panel::new("context-trigger".into(), None, None, bridge, cx));
        vcx.run_until_parked();

        let plus = vcx.debug_bounds("composer-context-plus").unwrap();
        assert!(vcx.debug_bounds("panel-mode-icon-selfdev-0").is_none());
        vcx.simulate_click(plus.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("picker-search").is_some());
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();

        panel.update(vcx, |panel, cx| panel.seed_mode_picker_fixture(cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-context-plus").is_none());
        let icon = vcx.debug_bounds("panel-mode-icon-selfdev-0").unwrap();
        assert!(icon.right() < vcx.debug_bounds("panel-mode-icon-swarm-1").unwrap().left());
        vcx.simulate_click(icon.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("picker-search").is_some());
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();

        for key in ["enter", "space"] {
            vcx.update(|window, app| {
                assert!(
                    panel.read(app).picker_triggers[PickerKind::Context as usize]
                        .is_focused(window)
                );
            });
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            vcx.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            vcx.simulate_event(gpui::KeyUpEvent { keystroke });
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("picker-search").is_some(), "{key}");
            vcx.simulate_keystrokes("escape");
            vcx.run_until_parked();
        }
    }

    #[gpui::test]
    fn context_plus_uses_a_skill_for_one_submission(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("skill-picker".into(), None, None, bridge, cx));
        vcx.update(|_, app| Panel::connect_input(&panel, app));
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![], vec![], cx);
            panel.seed_mode_picker_fixture(cx);
        });
        vcx.run_until_parked();
        while commands.try_recv().is_ok() {}
        let icon = vcx.debug_bounds("panel-mode-icon-selfdev-0").unwrap();
        vcx.simulate_click(icon.center(), Default::default());
        vcx.run_until_parked();
        vcx.simulate_input("verify-jcode");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("picker-search").is_none());
        assert!(vcx.debug_bounds("composer-image-chip").is_some());
        assert!(
            commands.try_recv().is_err(),
            "picking a skill sends nothing: the chip rides on the next message"
        );
        vcx.simulate_input("Check the preview");
        vcx.simulate_keystrokes("enter");
        let sent = std::iter::from_fn(|| commands.try_recv().ok()).find_map(|command| {
            if let Command::QueuePrompt { prompt, .. } = command {
                assert_eq!(prompt.mode, jcode_sdk::api::QueuedPromptMode::Queue);
                assert!(prompt.active_skill.is_none());
                Some(prompt.content)
            } else {
                None
            }
        });
        assert_eq!(
            sent.as_deref(),
            Some("/skill:verify-jcode Check the preview")
        );
        assert!(vcx.debug_bounds("composer-image-chip").is_none());
        assert!(!panel.read_with(vcx, |panel, _| {
            panel.mode_names().iter().any(|mode| mode == "verify-jcode")
        }));
    }

    #[gpui::test]
    fn context_plus_plain_enter_pins_the_mode_and_click_unpins_it(cx: &mut gpui::TestAppContext) {
        use jcode_sdk::api::RuntimeCommand;
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new("mode-context-picker".into(), None, None, bridge, cx)
        });
        panel.update(vcx, |panel, cx| panel.seed_mode_picker_fixture(cx));
        vcx.run_until_parked();
        vcx.update(|window, app| {
            window.focus(&panel.read(app).input_focus_handle(app), app);
        });
        vcx.simulate_input("Keep this draft");
        let modes = ["selfdev", "swarm", "poteto-mode", "quiet"];
        let icon = vcx.debug_bounds("panel-mode-icon-selfdev-0").unwrap();
        vcx.simulate_click(icon.center(), Default::default());
        vcx.run_until_parked();
        vcx.simulate_input("quiet");
        for pinned in [true, false] {
            while commands.try_recv().is_ok() {}
            if pinned {
                vcx.simulate_keystrokes("enter");
            } else {
                let row = vcx.debug_bounds("slash-command-row-0").unwrap();
                vcx.simulate_click(row.center(), Default::default());
            }
            vcx.run_until_parked();
            assert!(matches!(
                commands.try_recv(),
                Ok(Command::RuntimeCommand { command: RuntimeCommand::Mode, args, .. })
                    if args == ["toggle", "quiet"]
            ));
            assert!(vcx.debug_bounds("picker-search").is_some());
            assert!(vcx.debug_bounds("composer-image-chip").is_none());
            assert_eq!(
                panel.read_with(vcx, |panel, cx| panel.input.read(cx).content.clone()),
                "Keep this draft"
            );

            let active = if pinned { &modes[..] } else { &modes[..3] };
            panel.update(vcx, |panel, cx| {
                panel.apply_event(
                    &ApiEvent::RuntimeCommandResult {
                        session_id: panel.session_id.clone(),
                        command: RuntimeCommand::Mode,
                        data: serde_json::json!({"pinned_skills": active}),
                        message: String::new(),
                    },
                    cx,
                );
            });
            vcx.run_until_parked();
            assert_eq!(vcx.debug_bounds("panel-mode-icon-moon-3").is_some(), pinned);
        }
    }

    #[gpui::test]
    fn context_plus_opens_multi_file_attach_and_a_plain_click_attaches_a_skill(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("context-picker".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| panel.seed_mode_picker_fixture(cx));
        vcx.run_until_parked();
        let open = |vcx: &mut gpui::VisualTestContext| {
            let icon = vcx.debug_bounds("panel-mode-icon-selfdev-0").unwrap();
            vcx.simulate_click(icon.center(), Default::default());
            vcx.run_until_parked();
        };
        open(vcx);
        vcx.simulate_input("attach");
        vcx.simulate_keystrokes("enter");
        assert!(vcx.did_prompt_for_paths());
        let directory = tempfile::tempdir().unwrap();
        let photo = directory.path().join("screenshot.png");
        std::fs::write(
            &photo,
            include_bytes!("../../../../../../assets/previews/image-preview.png"),
        )
        .unwrap();
        vcx.simulate_path_prompt_response(|options| {
            assert!(options.files && options.multiple);
            Some(vec![photo])
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-image-chip").is_some());
        assert!(panel.read_with(vcx, |panel, _| panel.picker_search.is_none()));
        open(vcx);
        vcx.simulate_input("verify-jcode");
        while commands.try_recv().is_ok() {}
        let row = vcx.debug_bounds("slash-command-row-0").unwrap();
        vcx.simulate_click(row.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("picker-search").is_none());
        assert!(panel.read_with(vcx, |panel, cx| {
            panel.input.read(cx).content.contains("Skill: verify-jcode")
        }));
        assert!(
            !std::iter::from_fn(|| commands.try_recv().ok()).any(|command| {
                matches!(
                    command,
                    Command::RuntimeCommand {
                        command: jcode_sdk::api::RuntimeCommand::Mode,
                        ..
                    }
                )
            })
        );
    }

    #[gpui::test]
    fn mode_menu_click_and_tab_toggle_until_enter_or_escape(cx: &mut gpui::TestAppContext) {
        use jcode_sdk::api::RuntimeCommand;
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("mode-picker".into(), None, None, bridge, cx));
        let install = |panel: &mut Panel, cx: &mut Context<Panel>| {
            panel.apply_event(
                &ApiEvent::RuntimeCommandResult {
                    session_id: "mode-picker".into(),
                    command: RuntimeCommand::Skills,
                    data: serde_json::json!({"pinned_skills": ["selfdev"], "skills": [
                        {"name": "poteto-mode", "description": "Concise style"},
                        {"name": "selfdev", "description": "Development", "mode": true},
                        {"name": "swarm", "description": "Several agents", "mode": true},
                        {"name": "ordinary", "description": "Not a mode", "icon": "✎"}
                    ]}),
                    message: String::new(),
                },
                cx,
            );
        };
        panel.update(vcx, install);
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.open_picker_search(PickerKind::Mode, cx)
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("mode-picker-active-0").is_some());
        let swarm = vcx.debug_bounds("slash-command-row-2").unwrap();
        vcx.simulate_click(swarm.center(), gpui::Modifiers::default());
        assert!(
            matches!(commands.try_recv(), Ok(Command::RuntimeCommand { command: RuntimeCommand::Mode, args, .. }) if args == ["toggle", "swarm"])
        );
        panel.update(vcx, |panel, cx| {
            panel.apply_event(&ApiEvent::RuntimeCommandResult {
                session_id: "mode-picker".into(), command: RuntimeCommand::Mode,
                data: serde_json::json!({"pinned_skills": ["selfdev", "swarm"], "pinned_skill": "selfdev"}),
                message: String::new(),
            }, cx);
            assert!(panel.picker_search.is_some());
            assert!(panel.active_skill.is_none());
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("mode-picker-active-1").is_some());
        vcx.simulate_keystrokes("tab");
        assert!(
            matches!(commands.try_recv(), Ok(Command::RuntimeCommand { command: RuntimeCommand::Mode, args, .. }) if args == ["toggle", "swarm"])
        );
        vcx.simulate_keystrokes("enter");
        assert!(panel.read_with(vcx, |panel, _| panel.picker_search.is_none()));
        panel.update(vcx, |panel, cx| {
            panel.open_picker_search(PickerKind::Mode, cx)
        });
        vcx.run_until_parked();
        vcx.simulate_keystrokes("escape");
        assert!(panel.read_with(vcx, |panel, _| panel.picker_search.is_none()));
        assert!(commands.try_recv().is_err());
    }

    /// A mode pins, a skill is a chip, and Alt takes the other one.
    #[gpui::test]
    fn context_plus_alt_swaps_pinning_and_the_chip(cx: &mut gpui::TestAppContext) {
        use jcode_sdk::api::RuntimeCommand;
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("alt-picker".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| panel.seed_mode_picker_fixture(cx));
        vcx.run_until_parked();
        let pick = |vcx: &mut gpui::VisualTestContext, name: &str, key: &str| {
            let icon = vcx.debug_bounds("panel-mode-icon-selfdev-0").unwrap();
            vcx.simulate_click(icon.center(), Default::default());
            vcx.run_until_parked();
            vcx.simulate_input(name);
            vcx.simulate_keystrokes(key);
            vcx.run_until_parked();
        };
        while commands.try_recv().is_ok() {}
        pick(vcx, "verify-jcode", "alt-enter");
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::RuntimeCommand { command: RuntimeCommand::Mode, args, .. })
                if args == ["toggle", "verify-jcode"]
        ));
        assert!(vcx.debug_bounds("composer-image-chip").is_none());
        assert!(vcx.debug_bounds("picker-search").is_some());
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("picker-search").is_none());
        vcx.update(|window, cx| {
            assert!(
                panel.read(cx).picker_triggers[PickerKind::Context as usize].is_focused(window),
                "Escape should return to the context trigger after a toggle"
            );
        });
        pick(vcx, "quiet", "alt-enter");
        assert!(
            commands.try_recv().is_err(),
            "a mode used once is a chip, not a pin"
        );
        assert!(vcx.debug_bounds("composer-image-chip").is_some());
        assert!(vcx.debug_bounds("picker-search").is_none());
    }

    /// While a turn runs the daemon cannot apply a pin, so the picker shows
    /// the choice at once and the transcript never hears about it.
    #[gpui::test]
    fn context_plus_while_a_turn_runs_shows_the_pin_and_no_error(cx: &mut gpui::TestAppContext) {
        use jcode_sdk::api::RuntimeCommand;
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("busy-picker".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.seed_mode_picker_fixture(cx);
            panel.status = "running".into();
        });
        vcx.run_until_parked();
        while commands.try_recv().is_ok() {}
        let pick = |vcx: &mut gpui::VisualTestContext, name: &str| {
            let icon = vcx.debug_bounds("panel-mode-icon-selfdev-0").unwrap();
            vcx.simulate_click(icon.center(), Default::default());
            vcx.run_until_parked();
            vcx.simulate_input(name);
            vcx.simulate_keystrokes("enter");
            vcx.run_until_parked();
        };
        pick(vcx, "quiet");
        let pins = |panel: &Panel| panel.pinned_modes.iter().any(|mode| mode == "quiet");
        assert!(
            panel.read_with(vcx, |panel, _| pins(panel)),
            "the pin shows before the daemon answers"
        );
        let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
        assert!(
            matches!(
                sent.as_slice(),
                [Command::RuntimeCommand { command: RuntimeCommand::Mode, args, .. }] if *args == ["toggle", "quiet"]
            ),
            "{} commands",
            sent.len()
        );
        assert!(vcx.debug_bounds("picker-search").is_some());
        vcx.simulate_keystrokes("tab");
        vcx.run_until_parked();
        assert!(
            !panel.read_with(vcx, |panel, _| pins(panel)),
            "a second pick unpins it"
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::RuntimeCommand { command: RuntimeCommand::Mode, args, .. })
                if args == ["toggle", "quiet"]
        ));
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        pick(vcx, "verify-jcode");
        assert!(vcx.debug_bounds("composer-image-chip").is_some());
        assert!(panel.read_with(vcx, |panel, _| {
            !panel
                .items
                .iter()
                .any(|item| matches!(item, Item::Error(_)))
        }));
    }

    #[gpui::test]
    fn plus_menu_puts_search_first_then_modes_then_tools_then_skills(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::input::bind_keys);
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.skills = vec![
                ("selfdev".into(), "Fork workflow".into()),
                ("build-mode".into(), "Coordinate workers".into()),
                ("verify-jcode".into(), "Drive an isolated instance".into()),
            ];
            panel.pinned_modes = vec!["selfdev".into()];
            panel.sync_mode_menu(cx);
            cx.notify();
        });
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.open_picker_search(PickerKind::Context, cx)
        });
        vcx.run_until_parked();
        let values = panel.read_with(vcx, |panel, cx| {
            let (_, search) = panel.picker_search.as_ref().expect("menu open");
            search.read(cx).command_suggestion_values()
        });
        assert_eq!(
            values,
            [
                "/mode selfdev",
                "/mode build-mode",
                "Attach…",
                "/mode verify-jcode"
            ],
            "active and other modes, a separator, the tools, then the long skill list"
        );
        let field = vcx
            .debug_bounds("picker-search-field")
            .expect("search sits in the menu");
        let menu = vcx.debug_bounds("slash-command-overlay").expect("menu");
        let first = vcx.debug_bounds("slash-command-row-0").expect("first row");
        let attach = vcx.debug_bounds("slash-command-row-2").expect("attach row");
        let divider = vcx
            .debug_bounds("picker-separator-2")
            .expect("a separator before the tools");
        assert!(
            field.top() >= menu.top() && field.bottom() <= first.top(),
            "{field:?} {first:?}"
        );
        assert!(divider.bottom() <= attach.top() && divider.top() >= first.bottom());
        assert!(
            vcx.debug_bounds("picker-search")
                .is_some_and(|bar| bar.size.height < px(8.)),
            "no second search box under the menu"
        );
    }

    #[gpui::test]
    fn plus_keeps_the_pinned_skill_icon_and_opens_the_context_picker(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::input::bind_keys);
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("panel-mode").is_none(),
            "no modes to choose from"
        );
        panel.update(vcx, |panel, cx| {
            panel.skills = vec![
                ("poteto-mode".into(), "Concise style".into()),
                ("selfdev".into(), "Fork workflow".into()),
            ];
            let skills = panel.skills.clone();
            panel
                .input
                .update(cx, |input, cx| input.set_skills(skills, cx));
            panel.active_skill = Some("poteto-mode".into());
            panel.mode_catalog.insert(
                "poteto-mode".into(),
                crate::mode_catalog::ModeMetadata {
                    icon: Some("crown".into()),
                    mode: Some(true),
                    ..Default::default()
                },
            );
            panel.sync_mode_menu(cx);
            cx.notify();
        });
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("panel-mode").expect("mode pill");
        assert!(vcx.debug_bounds("panel-mode-icon-crown-0").is_some());
        vcx.simulate_click(pill.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let poteto = vcx
            .debug_bounds("mode-picker-icon-crown-0")
            .expect("poteto has a rendered crown icon, not the frontmatter text");
        let icon = vcx
            .debug_bounds("mode-picker-icon-selfdev-2")
            .expect("rendered row icon");
        assert_eq!(icon.origin.x, poteto.origin.x);
        assert_eq!(icon.size, poteto.size);
        panel.read_with(vcx, |panel, cx| {
            let (kind, search) = panel.picker_search.as_ref().expect("menu open");
            assert_eq!(*kind, PickerKind::Context);
            let rows = search.read(cx).command_suggestion_values();
            assert_eq!(rows, ["/mode poteto-mode", "Attach…", "/mode selfdev"]);
            assert_eq!(
                search.read(cx).selected_command_value().as_deref(),
                Some("/mode poteto-mode")
            );
        });
        panel.update(vcx, |panel, cx| {
            panel.active_skill = None;
            panel.sync_mode_menu(cx);
            cx.notify();
        });
        vcx.run_until_parked();
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-mode-icon-crown-0").is_none());
        let trigger = panel.read_with(vcx, |panel, _| {
            panel.picker_triggers[PickerKind::Context as usize].clone()
        });
        assert!(vcx.update(|window, _| trigger.is_focused(window)));
        let keystroke = gpui::Keystroke::parse("space").unwrap();
        vcx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        vcx.simulate_event(gpui::KeyUpEvent { keystroke });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("picker-search").is_some());
    }
}
