use super::*;

// Declared in the leaf `ui_actions` module so the composer can bind them
// without depending on the panel.
pub(crate) use crate::ui_actions::{
    BackgroundRunningTool, FocusSkillSuggestion, GrowTodoPanel, JumpToLatest, JumpToLatestIfEmpty,
    ShrinkTodoPanel, ToggleCleanChat, ToggleTodoPanel,
};

pub(crate) const CLEAN_CHAT_CHORD: &str = "ctrl-shift-j";
/// Collapses or restores the pinned plan above the transcript.
pub(crate) const TODO_PANEL_TOGGLE_CHORD: &str = "ctrl-shift-t";
pub(crate) const TODO_PANEL_GROW_CHORD: &str = "ctrl-shift-down";
pub(crate) const TODO_PANEL_SHRINK_CHORD: &str = "ctrl-shift-up";

pub(crate) fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        gpui::KeyBinding::new("shift-space", JumpToLatest, Some("ChatPanel")),
        gpui::KeyBinding::new(CLEAN_CHAT_CHORD, ToggleCleanChat, Some("ChatPanel")),
        gpui::KeyBinding::new(TODO_PANEL_TOGGLE_CHORD, ToggleTodoPanel, Some("ChatPanel")),
        gpui::KeyBinding::new(TODO_PANEL_GROW_CHORD, GrowTodoPanel, Some("ChatPanel")),
        gpui::KeyBinding::new(TODO_PANEL_SHRINK_CHORD, ShrinkTodoPanel, Some("ChatPanel")),
        // Falls through to typing when no suggestion shows.
        gpui::KeyBinding::new(
            super::skill_suggestion::FOCUS_CHORD,
            FocusSkillSuggestion,
            Some("ChatPanel"),
        ),
        // The inline queue editor shares editing bindings, not this composer shortcut.
        gpui::KeyBinding::new(
            "space",
            JumpToLatestIfEmpty,
            Some("ChatPanel > (PromptInput && !QueueEditor)"),
        ),
    ]);
}

impl Panel {
    /// Whether a tool call is in flight and could be moved to the background.
    /// Running calls as `(name, input)`.
    fn running_tools(&self) -> impl Iterator<Item = (&str, &str)> {
        self.items.iter().rev().filter_map(|item| match item {
            Item::Tool {
                name,
                input,
                done: false,
                error: None,
                ..
            } => Some((name.as_str(), input.as_str())),
            _ => None,
        })
    }

    /// Whether a running call can move to the background. A call that waits
    /// for the owner's answer is not work, so it never offers Alt+B.
    pub(super) fn has_running_tool(&self) -> bool {
        self.preview_state.is_none()
            && !self.is_pending_session()
            && self
                .running_tools()
                .any(|(name, input)| !awaits_owner(name, input))
    }

    /// Whether every call still running in the current turn waits for the
    /// owner's answer. Calls from earlier turns that never finished do not
    /// count: they are not what the session waits on now.
    pub(in crate::panel) fn waits_for_owner(&self) -> bool {
        let turn = self
            .items
            .iter()
            .rposition(|item| matches!(item, Item::User(_)))
            .map_or(0, |index| index + 1);
        let mut running = self
            .items
            .iter()
            .skip(turn)
            .filter_map(|item| match item {
                Item::Tool {
                    name,
                    input,
                    done: false,
                    error: None,
                    ..
                } => Some((name.as_str(), input.as_str())),
                _ => None,
            })
            .peekable();
        running.peek().is_some() && running.all(|(name, input)| awaits_owner(name, input))
    }

    pub(super) fn background_running_tool_if_any(&mut self, cx: &mut Context<Self>) {
        if self.has_running_tool() {
            self.background_running_tool(cx);
        } else {
            cx.propagate();
        }
    }

    pub(super) fn background_running_tool(&mut self, cx: &mut Context<Self>) {
        self.bridge.send(Command::BackgroundTool {
            session_id: self.session_id.clone(),
        });
        cx.notify();
    }

    pub(super) fn jump_to_latest_if_empty(&mut self, window: &Window, cx: &mut Context<Self>) {
        let composer = self.input.read(cx);
        if composer.is_focused(window) && composer.is_empty() && self.ask_card.is_none() {
            self.jump_to_latest(cx);
        } else {
            cx.propagate();
        }
    }

    pub(super) fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.cancel_transcript_momentum();
        self.release_startup_preview();
        self.stick_to_bottom = true;
        self.transcript_list.scroll_to_end();
        cx.notify();
    }
}

/// Mirrors the server's owner-input class: `ask`, and an `applet` call with
/// `wait: true` that mounts or changes a card.
pub(in crate::panel) fn awaits_owner(name: &str, input: &str) -> bool {
    if name == "ask" {
        return true;
    }
    if name != "applet" {
        return false;
    }
    let Ok(input) = serde_json::from_str::<serde_json::Value>(input) else {
        return false;
    };
    input.get("wait").and_then(serde_json::Value::as_bool) == Some(true)
        && match input.get("action") {
            None | Some(serde_json::Value::Null) => true,
            Some(action) => matches!(action.as_str(), Some("mount" | "update" | "patch" | "move")),
        }
}

/// Outlined keycaps for the Shift+Space jump binding, drawn as icons so the
/// latest pill shows the shortcut instead of a text label.
pub(super) fn jump_to_latest_keycaps(color: gpui::Hsla) -> gpui::AnyElement {
    macro_rules! icon {
        ($paths:literal) => {
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
                $paths,
                "</svg>"
            )
            .as_bytes()
        };
    }
    const SHIFT: &[u8] = icon!(r#"<path d="m12 3 9 9h-5v9H8v-9H3z"/>"#);
    const SPACE: &[u8] = icon!(r#"<path d="M3 9v6h18V9"/>"#);
    let keycap = |selector: &'static str, data: &'static [u8], width: f32| {
        div()
            .debug_selector(move || selector.into())
            .flex_none()
            .h(px(15.))
            .w(px(width))
            .rounded(px(3.5))
            .border_1()
            .border_color(color.opacity(0.7))
            .flex()
            .items_center()
            .justify_center()
            .child(gpui::svg().data(data).text_color(color).size(px(9.)))
    };
    div()
        .debug_selector(|| "jump-to-latest-shortcut".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .child(keycap("jump-to-latest-shift", SHIFT, 15.))
        .child(keycap("jump-to-latest-space", SPACE, 24.))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrolled_up_panel(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::Entity<Panel>, &mut gpui::VisualTestContext) {
        cx.update(crate::bind_workspace_keys);
        cx.update(crate::input::bind_keys);
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("session-a", cx);
            workspace
        });
        vcx.run_until_parked();
        let panel = workspace
            .read_with(vcx, |workspace, _| workspace.test_panel(0))
            .unwrap();
        panel.update(vcx, |panel, cx| {
            *panel.items = (0..40)
                .map(|n| Item::User(format!("Prompt {n}").into()))
                .collect();
            panel.stick_to_bottom = false;
            panel.transcript_list.scroll_to(gpui::ListOffset::default());
            cx.notify();
        });
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.transcript_list.scroll_to(gpui::ListOffset::default());
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("jump-to-latest").is_some());
        vcx.update(|window, cx| {
            let handle = panel.read(cx).input.read(cx).editor_focus();
            window.focus(&handle, cx);
        });
        vcx.run_until_parked();
        (panel, vcx)
    }

    #[gpui::test]
    fn space_jumps_to_latest_only_when_composer_is_empty(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = scrolled_up_panel(cx);
        vcx.simulate_input("draft");
        vcx.simulate_keystrokes("space");
        vcx.run_until_parked();
        assert!(!panel.read_with(vcx, |panel, _| panel.stick_to_bottom));
        assert_eq!(
            panel.read_with(vcx, |panel, cx| panel.input.read(cx).content.to_string()),
            "draft "
        );
        panel.update(vcx, |panel, cx| {
            panel
                .input
                .update(cx, |input, cx| input.set_content(String::new(), cx));
        });
        vcx.run_until_parked();
        vcx.simulate_keystrokes("space");
        vcx.run_until_parked();
        assert!(panel.read_with(vcx, |panel, _| panel.stick_to_bottom));
        assert!(vcx.debug_bounds("jump-to-latest").is_none());
        assert_eq!(
            panel.read_with(vcx, |panel, cx| panel.input.read(cx).content.to_string()),
            ""
        );
    }

    #[gpui::test]
    fn shift_space_types_with_draft_and_jumps_when_empty(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = scrolled_up_panel(cx);
        assert!(vcx.debug_bounds("jump-to-latest-shift").is_some());
        assert!(vcx.debug_bounds("jump-to-latest-space").is_some());
        vcx.simulate_input("draft");
        vcx.simulate_keystrokes("shift-space");
        vcx.run_until_parked();
        assert!(!panel.read_with(vcx, |panel, _| panel.stick_to_bottom));
        assert_eq!(
            panel.read_with(vcx, |panel, cx| panel.input.read(cx).content.to_string()),
            "draft "
        );
        panel.update(vcx, |panel, cx| {
            panel
                .input
                .update(cx, |input, cx| input.set_content(String::new(), cx));
        });
        vcx.run_until_parked();
        vcx.simulate_keystrokes("shift-space");
        vcx.run_until_parked();
        assert!(panel.read_with(vcx, |panel, _| panel.stick_to_bottom));
        assert!(vcx.debug_bounds("jump-to-latest").is_none());
    }

    #[gpui::test]
    fn alt_b_and_button_background_a_running_tool_but_move_words_when_idle(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::bind_workspace_keys);
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("bg-test".into(), None, None, bridge, cx));
        vcx.update(|window, cx| {
            Panel::connect_input(&panel, cx);
            let handle = panel.read(cx).input.read(cx).editor_focus();
            handle.focus(window, cx);
        });
        let drain = |commands: &std::sync::mpsc::Receiver<crate::harness::Command>| {
            commands
                .try_iter()
                .filter(|c| matches!(c, Command::BackgroundTool { .. }))
                .count()
        };

        // Idle: Alt+B stays a composer word motion.
        vcx.simulate_input("hello world");
        vcx.simulate_keystrokes("alt-b");
        vcx.run_until_parked();
        assert_eq!(drain(&commands), 0);
        assert!(vcx.debug_bounds("tool-background").is_none());

        panel.update(vcx, |panel, cx| {
            panel.items.push(Item::Tool {
                call_id: "call-1".into(),
                name: "bash".into(),
                input: r#"{"command":"sleep 100"}"#.into(),
                output: String::new(),
                done: false,
                error: None,
                ask: None,
            });
            cx.notify();
        });
        vcx.run_until_parked();

        for chord in ["alt-b", "ctrl-b"] {
            vcx.simulate_keystrokes(chord);
            vcx.run_until_parked();
            assert_eq!(drain(&commands), 1, "{chord}");
        }
        let header = vcx.debug_bounds("tool-header").expect("running tool row");
        vcx.simulate_click(header.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        let pill = vcx
            .debug_bounds("tool-background")
            .expect("running tool shows a Background pill");
        vcx.simulate_click(pill.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(drain(&commands), 1);
    }

    /// An applet card waiting for the owner is a question, not work: no
    /// Background pill, Alt+B stays a word motion, and the status says the
    /// session waits for the owner.
    #[gpui::test]
    fn an_owner_wait_offers_no_background_and_says_it_waits(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        cx.update(crate::input::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("owner-wait".into(), None, None, bridge, cx));
        vcx.update(|window, cx| {
            Panel::connect_input(&panel, cx);
            let handle = panel.read(cx).input.read(cx).editor_focus();
            handle.focus(window, cx);
        });
        panel.update(vcx, |panel, cx| {
            panel.items.push(Item::Tool {
                call_id: "call-card".into(),
                name: "applet".into(),
                input: r#"{"express":"root = Text(\"x\")","wait":true}"#.into(),
                output: String::new(),
                done: false,
                error: None,
                ask: None,
            });
            panel.status = "running_tools".into();
            cx.notify();
        });
        vcx.run_until_parked();
        vcx.simulate_input("hello world");
        vcx.simulate_keystrokes("alt-b");
        vcx.run_until_parked();
        let backgrounded = commands
            .try_iter()
            .filter(|c| matches!(c, Command::BackgroundTool { .. }))
            .count();
        assert_eq!(backgrounded, 0);
        if let Some(header) = vcx.debug_bounds("tool-header") {
            vcx.simulate_click(header.center(), gpui::Modifiers::none());
            vcx.run_until_parked();
        }
        assert!(vcx.debug_bounds("tool-background").is_none());
        panel.read_with(vcx, |panel, _| {
            assert!(panel.waits_for_owner());
            assert!(!panel.has_running_tool());
            assert_eq!(panel.line(), "Waiting for you");
        });
        // A call left running by an earlier turn does not hide the wait.
        panel.update(vcx, |panel, _| {
            panel.items.insert(
                0,
                Item::Tool {
                    call_id: "stale".into(),
                    name: "read".into(),
                    input: "{}".into(),
                    output: String::new(),
                    done: false,
                    error: None,
                    ask: None,
                },
            );
            panel.items.insert(1, Item::User("show the card".into()));
            assert!(panel.waits_for_owner());
            assert_eq!(panel.line(), "Waiting for you");
        });
    }
}
