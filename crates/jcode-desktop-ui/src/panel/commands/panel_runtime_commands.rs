//! Runtime slash commands execute on the selected session's own connection.
use super::*;
use jcode_sdk::api::RuntimeCommand;

fn parse_runtime_command(content: &str) -> Option<(RuntimeCommand, Vec<String>)> {
    let mut words = content.split_whitespace();
    let command = match words.next()? {
        "/auth" => RuntimeCommand::Auth,
        "/logout" => RuntimeCommand::Logout,
        "/review" => RuntimeCommand::Review,
        "/judge" => RuntimeCommand::Judge,
        "/subagent" => RuntimeCommand::Subagent,
        "/skills" => RuntimeCommand::Skills,
        "/mode" => RuntimeCommand::Mode,
        "/context" => RuntimeCommand::Context,
        "/info" => RuntimeCommand::Info,
        "/cache" => RuntimeCommand::Cache,
        "/memory" => RuntimeCommand::Memory,
        "/swarm" => RuntimeCommand::Swarm,
        "/agents" => RuntimeCommand::Agents,
        "/subagent-model" => RuntimeCommand::SubagentModel,
        "/autoreview" => RuntimeCommand::Autoreview,
        "/autojudge" => RuntimeCommand::Autojudge,
        "/transport" => RuntimeCommand::Transport,
        "/fast" => RuntimeCommand::Fast,
        "/telemetry" => RuntimeCommand::Telemetry,
        "/subscription" => RuntimeCommand::Subscription,
        "/provider-test-coverage" | "/model-status" => RuntimeCommand::ProviderTestCoverage,
        "/refresh" | "/refresh-model-list" => RuntimeCommand::RefreshModelList,
        "/continue" => RuntimeCommand::Continue,
        "/resumeall" | "/resume-all" => RuntimeCommand::ResumeAll,
        _ => return None,
    };
    Some((command, words.map(str::to_owned).collect()))
}

impl Panel {
    /// The modes a `/mode` command will leave pinned, shown before the runtime answers.
    fn show_pinned_modes(&mut self, args: &[String], cx: &mut Context<Self>) {
        let mut modes = self.mode_names().to_vec();
        match args {
            [off] if off == "off" => modes.clear(),
            [toggle, name] if toggle == "toggle" && self.mode_multiselect => {
                if let Some(index) = modes.iter().position(|mode| mode == name) {
                    modes.remove(index);
                } else {
                    modes.push(name.clone());
                }
            }
            [toggle, name] if toggle == "toggle" => {
                modes = if modes.contains(name) {
                    Vec::new()
                } else {
                    vec![name.clone()]
                };
            }
            [name] => modes = vec![name.clone()],
            _ => return,
        }
        self.active_skill = if self.mode_multiselect {
            None
        } else {
            modes.first().cloned()
        };
        self.pinned_modes = modes;
        self.sync_mode_menu(cx);
    }

    pub(super) fn handle_runtime_command(&mut self, content: &str, cx: &mut Context<Self>) -> bool {
        let Some((command, mut args)) = parse_runtime_command(content) else {
            return false;
        };
        if self.is_side_document() || self.preview_state.is_some() {
            self.items.push(Item::error(
                "Runtime commands require a live session.".into(),
            ));
        } else {
            if command == RuntimeCommand::Mode {
                if !self.mode_multiselect
                    && let [toggle, name] = args.as_slice()
                    && toggle == "toggle"
                {
                    args = vec![if self.mode_names().contains(name) {
                        "off".into()
                    } else {
                        name.clone()
                    }];
                }
                // The runtime applies a pin once the turn ends. Show it now.
                if self.activity_active() {
                    self.show_pinned_modes(&args, cx);
                }
            }
            self.bridge.send(Command::RuntimeCommand {
                session_id: self.session_id.clone(),
                command,
                args,
            });
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn rapid_mode_toggles_before_skills_preserve_multi_select(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("mode-race".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            assert!(panel.handle_runtime_command("/mode toggle selfdev", cx));
            assert!(panel.handle_runtime_command("/mode toggle swarm", cx));
        });
        let sent: Vec<_> = commands
            .try_iter()
            .filter_map(|command| match command {
                Command::RuntimeCommand {
                    command: RuntimeCommand::Mode,
                    args,
                    ..
                } => Some(args),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            vec![vec!["toggle", "selfdev"], vec!["toggle", "swarm"]]
        );
    }

    #[gpui::test]
    fn only_explicit_legacy_state_enables_single_mode_commands(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("legacy-mode".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.apply_event(
                &ApiEvent::RuntimeCommandResult {
                    session_id: panel.session_id.clone(),
                    command: RuntimeCommand::Skills,
                    data: serde_json::json!({"skills": []}),
                    message: String::new(),
                },
                cx,
            );
            panel.handle_runtime_command("/mode toggle selfdev", cx);
            panel.apply_event(
                &ApiEvent::RuntimeCommandResult {
                    session_id: panel.session_id.clone(),
                    command: RuntimeCommand::Mode,
                    data: serde_json::json!({"pinned_skill": "selfdev"}),
                    message: String::new(),
                },
                cx,
            );
            panel.handle_runtime_command("/mode toggle selfdev", cx);
        });
        let sent: Vec<_> = commands
            .try_iter()
            .filter_map(|command| match command {
                Command::RuntimeCommand {
                    command: RuntimeCommand::Mode,
                    args,
                    ..
                } => Some(args),
                _ => None,
            })
            .collect();
        assert_eq!(sent, vec![vec!["toggle", "selfdev"], vec!["off"]]);
    }

    #[test]
    fn recognizes_all_runtime_commands_exactly() {
        for name in [
            "auth",
            "logout",
            "review",
            "judge",
            "subagent",
            "skills",
            "mode",
            "context",
            "info",
            "cache",
            "memory",
            "swarm",
            "agents",
            "subagent-model",
            "autoreview",
            "autojudge",
            "transport",
            "fast",
            "telemetry",
            "subscription",
            "provider-test-coverage",
            "model-status",
            "refresh-model-list",
            "refresh",
            "continue",
            "resumeall",
            "resume-all",
        ] {
            assert!(
                parse_runtime_command(&format!("/{name}")).is_some(),
                "{name}"
            );
            assert!(
                parse_runtime_command(&format!("/{name}-extra")).is_none(),
                "{name}"
            );
        }
        for content in ["skills", "/Skills", "/skill", "/help", "", "/memoryish"] {
            assert!(parse_runtime_command(content).is_none(), "{content}");
        }
    }

    #[test]
    fn aliases_route_to_identical_runtime_operations() {
        assert_eq!(
            parse_runtime_command("/auth").unwrap().0,
            RuntimeCommand::Auth
        );
        assert_eq!(
            parse_runtime_command("/logout").unwrap().0,
            RuntimeCommand::Logout
        );
        assert_eq!(
            parse_runtime_command("/review").unwrap().0,
            RuntimeCommand::Review
        );
        assert_eq!(
            parse_runtime_command("/judge").unwrap().0,
            RuntimeCommand::Judge
        );
        assert_eq!(
            parse_runtime_command("/subagent").unwrap().0,
            RuntimeCommand::Subagent
        );
        assert_eq!(
            parse_runtime_command("/provider-test-coverage"),
            parse_runtime_command("/model-status")
        );
        assert_eq!(
            parse_runtime_command("/resumeall"),
            parse_runtime_command("/resume-all")
        );
        assert_eq!(
            parse_runtime_command("/refresh"),
            parse_runtime_command("/refresh-model-list")
        );
        assert_eq!(
            parse_runtime_command("/refresh-model-list").unwrap().0,
            RuntimeCommand::RefreshModelList
        );
        assert_eq!(
            parse_runtime_command("/continue").unwrap().0,
            RuntimeCommand::Continue
        );
    }

    #[test]
    fn preserves_arguments_without_local_interpretation() {
        let (command, args) = parse_runtime_command("  /memory   search  remote/path  ").unwrap();
        assert_eq!(command, RuntimeCommand::Memory);
        assert_eq!(args, vec!["search", "remote/path"]);
        let (role, args) =
            parse_runtime_command("/review openai:model Check remote state").unwrap();
        assert_eq!(role, RuntimeCommand::Review);
        assert_eq!(args, vec!["openai:model", "Check", "remote", "state"]);
        assert_eq!(
            parse_runtime_command("/info").unwrap().1,
            Vec::<String>::new()
        );
    }
}
