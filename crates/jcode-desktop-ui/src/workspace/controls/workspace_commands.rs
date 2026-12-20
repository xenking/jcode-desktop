//! Desktop workspace slash actions. No command is sent as a model prompt.
use super::*;
use crate::ui_actions::{PromoteSideQuestion, WorkspaceSlashCommand};
use crate::workspace_command_parse::{WorkspaceCommand, parse};

#[cfg(test)]
#[path = "workspace_command_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "workspace_fork_prompt_tests.rs"]
mod fork_prompt_tests;

#[cfg(test)]
#[path = "workspace_side_question_tests.rs"]
mod side_question_tests;

impl Workspace {
    pub(super) fn single_panel_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == 0 {
            return;
        }
        let accounts = self.slots[self.active]
            .panel
            .chat()
            .filter(|panel| panel.read(cx).is_accounts_panel())
            .cloned();
        if let (Some(panel), Some(source)) = (accounts, self.slots[0].panel.chat().cloned()) {
            self.close_accounts(&panel, &source, false, window, cx);
        } else {
            self.close_panel(&ClosePanel, window, cx);
        }
        self.set_active(0, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(crate) fn workspace_slash_command(
        &mut self,
        action: &WorkspaceSlashCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .slots
            .iter()
            .position(|slot| !slot.closing && slot.panel.entity_id() == action.source)
        else {
            return;
        };
        let Some(command) = parse(&action.content) else {
            return;
        };
        let Some(source) = self.slots[index].panel.chat().cloned() else {
            return;
        };
        if source.read(cx).is_side_document() || source.read(cx).is_preview() {
            return;
        }
        cx.stop_propagation();
        self.set_active(index, cx);
        match command {
            WorkspaceCommand::Observe(arg) => {
                self.workspace_live_document(source, true, &arg, window, cx)
            }
            WorkspaceCommand::Mirror(arg) => {
                self.workspace_live_document(source, false, &arg, window, cx)
            }
            WorkspaceCommand::Machines(host) => {
                if let Some(host) = host {
                    self.connect_machine((host != "local").then_some(host), cx);
                } else {
                    self.open_machines(window, cx);
                }
            }
            WorkspaceCommand::Remote(argument) => {
                let args: Vec<String> = argument.split_whitespace().map(str::to_owned).collect();
                if args.is_empty()
                    || (args.len() == 1
                        && matches!(args[0].to_ascii_lowercase().as_str(), "cloud" | "setup"))
                {
                    window.dispatch_action(Box::new(crate::ui_actions::OpenSettings), cx);
                    source.update(cx, |panel, cx| panel.workspace_command_notice("Opened Settings to manage your Jcode account. Existing sessions were preserved. `/ssh` opens native machine selection; `/remote status` shows this session server's gateway state.", cx));
                } else if source.read(cx).is_pending_session() {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("Gateway controls require a connected session so they run on the correct server. Start or resume a session first.", cx));
                } else {
                    self.bridge.send(Command::RuntimeCommand {
                        session_id: source.read(cx).session_id.clone(),
                        command: jcode_sdk::RuntimeCommand::Remote,
                        args,
                    });
                }
            }
            WorkspaceCommand::ServerReload => {
                if source.read(cx).is_pending_session() {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("Server reload requires a connected session. No server or Desktop host was restarted.", cx));
                } else {
                    self.bridge.send(Command::RuntimeCommand {
                        session_id: source.read(cx).session_id.clone(),
                        command: jcode_sdk::RuntimeCommand::ServerReload,
                        args: Vec::new(),
                    });
                }
            }
            WorkspaceCommand::Resume { active, query } => {
                self.open_resume(&OpenResume, window, cx);
                if let screens::Snapshot::Open {
                    search,
                    selected,
                    scope,
                    start_on_close,
                    ..
                } = self.resume_snapshot(cx)
                {
                    let mut search = search;
                    search.content = query.clone();
                    search.selection_start = query.len();
                    search.selection_end = query.len();
                    self.restore_resume(
                        Some(screens::Snapshot::Open {
                            search,
                            query,
                            selected,
                            scope,
                            filter: if active {
                                screens::Filter::Active
                            } else {
                                screens::Filter::All
                            },
                            start_on_close,
                        }),
                        false,
                        window,
                        cx,
                    );
                }
            }
            WorkspaceCommand::Catchup(next) => {
                source.update(cx, |panel, cx| panel.workspace_command_notice("Catch Up uses Desktop's session browser. The runtime does not expose an unread-attention queue, so this does not mark sessions read or claim an attention brief.", cx));
                if next {
                    let source_id = &source.read(cx).session_id;
                    let target = self
                        .sessions
                        .iter()
                        .filter(|session| {
                            !session.archived
                                && &session.session_id != source_id
                                && matches!(session.status.as_str(), "idle" | "completed" | "done")
                        })
                        .max_by_key(|session| session.updated_at_ms)
                        .cloned();
                    if let Some(session) = target {
                        let index = self
                            .slots
                            .iter()
                            .position(|slot| {
                                !slot.closing && slot.panel.session_id(cx) == session.session_id
                            })
                            .unwrap_or_else(|| self.open_session(session, cx));
                        self.set_active(index, cx);
                        self.focus_active(window, cx);
                    } else {
                        self.open_resume(&OpenResume, window, cx);
                    }
                } else {
                    self.open_resume(&OpenResume, window, cx);
                }
            }
            WorkspaceCommand::Back => {
                if self.single_panel {
                    self.single_panel_back(window, cx);
                } else {
                    self.focus_previous(&FocusPrevious, window, cx);
                }
            }
            WorkspaceCommand::Workspace => {
                if self.single_panel {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("This is a standalone chat window. Open Desktop in workspace mode to use the spatial session overview. This session has not been replaced.", cx));
                } else {
                    self.toggle_overview(&ToggleOverview, window, cx);
                }
            }
            WorkspaceCommand::Quit => window.dispatch_action(Box::new(Quit), cx),
            WorkspaceCommand::Reload => {
                match cx.build_action("jcode_desktop_host::RebuildAndReloadUi", None) {
                    Ok(action) if !std::env::args_os().any(|arg| arg == "--no-hot-reload") => window.dispatch_action(action, cx),
                    _ => source.update(cx, |panel, cx| panel.workspace_command_notice("UI rebuild/reload is unavailable or explicitly disabled in this host. No host or server was restarted.", cx)),
                }
            }
            WorkspaceCommand::Restart => {
                let message = match crate::restart_spawn::spawn_worker(false) {
                    Ok(()) => "Restarting Desktop using its state-preserving restart worker. The shared server is not restarted.".into(),
                    Err(error) => format!("Could not restart Desktop: {error}"),
                };
                source.update(cx, |panel, cx| panel.workspace_command_notice(message, cx));
            }
            WorkspaceCommand::GraphVis => {
                let id = source.read(cx).session_id.clone();
                if source.read(cx).is_pending_session() || harness::remote_host(&id).is_some() {
                    source.update(cx, |panel, cx| {
                        panel.workspace_command_notice(
                            "The swarm graph needs a local session. Start or resume one first.",
                            cx,
                        )
                    });
                    return;
                }
                let target = format!("{}{id}", crate::panel::orchestration::GRAPH_PREFIX);
                if let Some(index) = self
                    .slots
                    .iter()
                    .position(|slot| !slot.closing && slot.panel.session_id(cx) == target)
                {
                    self.set_active(index, cx);
                    self.focus_active(window, cx);
                    return;
                }
                let panel = cx.new(|cx| Panel::new_graph(id, self.bridge.clone(), cx));
                self.insert_spawned_panel(panel, window, cx);
            }
            WorkspaceCommand::Fork(None) => {
                if source.read(cx).can_fork() {
                    self.bridge.send(Command::Fork {
                        session_id: source.read(cx).session_id.clone(),
                    });
                } else {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("Fork requires a connected conversation with history. The original session is unchanged.", cx));
                }
            }
            WorkspaceCommand::Fork(Some(prompt)) => {
                if source.read(cx).can_fork() {
                    self.bridge.send(Command::ForkWithPrompt {
                        session_id: source.read(cx).session_id.clone(),
                        prompt,
                    });
                } else {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("A fork with a prompt requires a connected conversation with history. The original session is unchanged.", cx));
                }
            }
            WorkspaceCommand::SideQuestion(question) => {
                if source.read(cx).can_fork() {
                    self.bridge.send(Command::SideQuestion {
                        session_id: source.read(cx).session_id.clone(),
                        question,
                        images: Vec::new(),
                    });
                } else {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("A side question requires a connected conversation with history. The original session is unchanged.", cx));
                }
            }
            WorkspaceCommand::SideQuestionHistory => {
                source.update(cx, |panel, cx| panel.open_side_question_history(cx));
            }
            WorkspaceCommand::Transfer => {
                if source.read(cx).can_fork() {
                    self.bridge.send(Command::Transfer {
                        session_id: source.read(cx).session_id.clone(),
                    });
                } else {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("Transfer requires a connected conversation. The source session is unchanged.", cx));
                }
            }
            WorkspaceCommand::Publish => {
                if source.read(cx).publish_checkout().is_some() {
                    source.update(cx, |panel, cx| panel.workspace_command_notice("Desktop release aliases use the standard publish tracker, not the TUI's platform-specific fast-release pipeline.", cx));
                    self.publish_desktop(
                        &PublishDesktop {
                            source: action.source,
                        },
                        window,
                        cx,
                    );
                } else {
                    source.update(cx, |panel, cx| {
                        panel.workspace_command_notice(
                            "Release aliases require a local Desktop self-development checkout.",
                            cx,
                        )
                    });
                }
            }
            WorkspaceCommand::Invalid(message) => {
                source.update(cx, |panel, cx| panel.workspace_command_notice(message, cx))
            }
        }
    }

    pub(super) fn side_question_owner(&self, session_id: &str, cx: &App) -> Option<Entity<Panel>> {
        self.slots
            .iter()
            .find(|slot| {
                !slot.closing
                    && slot
                        .panel
                        .read_chat(cx)
                        .and_then(Panel::side_question_child)
                        == Some(session_id)
            })
            .and_then(|slot| slot.panel.chat().cloned())
    }

    /// Feed a side question's events into its card. Only an open full chat for
    /// the same child should also receive them through normal routing.
    pub(crate) fn route_side_question_event(
        &mut self,
        session_id: &str,
        event: &jcode_sdk::ApiEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(owner) = self.side_question_owner(session_id, cx) else {
            return false;
        };
        owner.update(cx, |panel, cx| panel.apply_side_question_event(event, cx));
        !self
            .slots
            .iter()
            .any(|slot| !slot.closing && slot.panel.session_id(cx) == session_id)
    }

    /// Promote a `/btw` answer into a real chat. The hidden fork keeps its
    /// transcript, so the promoted chat can be continued like any other.
    pub(crate) fn promote_side_question(
        &mut self,
        action: &PromoteSideQuestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source_index) = self
            .slots
            .iter()
            .position(|slot| !slot.closing && slot.panel.entity_id() == action.source)
        else {
            return;
        };
        let Some(source) = self.slots[source_index].panel.chat().cloned() else {
            return;
        };
        let Some(card) = source.update(cx, |panel, cx| {
            if panel.side_question_child() == Some(action.session.session_id.as_str()) {
                panel.take_side_question(cx)
            } else {
                None
            }
        }) else {
            return;
        };
        let mut session = card.session;
        let session_id = session.session_id.clone();
        let legacy_archive = std::mem::take(&mut session.archived);
        if !self
            .sessions
            .iter()
            .any(|known| known.session_id == session_id)
        {
            self.sessions.push(session.clone());
        }
        if legacy_archive {
            self.bridge.send(Command::RestoreSideQuestion {
                session_id: session_id.clone(),
            });
            self.bridge.send(Command::RefreshSessions);
        } else {
            self.bridge.send(Command::PromoteSideQuestion {
                session_id: session_id.clone(),
            });
        }
        if self.single_panel {
            self.open_fork_window(&session_id);
            return;
        }
        self.activate_session(session, window, cx);
        // Watch reuses the hidden fork's worker, so its identity bootstrap has
        // already been delivered to the card rather than the chat panel.
        if let Some(identity) = card.identity {
            self.slots[self.active]
                .panel
                .update_chat(cx, |panel, cx| panel.apply(&identity, cx));
        }
    }

    /// Call once after snapshot slots have been restored. Observers belong to the
    /// new document entities and must not retain the previous UI generation.
    pub(crate) fn restore_workspace_live_views(&mut self, cx: &mut Context<Self>) {
        let documents: Vec<_> = self
            .slots
            .iter()
            .filter_map(|slot| {
                let document = slot.panel.chat()?;
                let panel = document.read(cx);
                let owner = panel
                    .side_document_owner()?
                    .strip_prefix("desktop-live://")?
                    .to_owned();
                let observe = match panel.side_document_page_id()? {
                    "desktop-observe" => true,
                    "desktop-splitview" => false,
                    _ => return None,
                };
                Some((document.clone(), owner, observe))
            })
            .collect();
        for (document, owner, observe) in documents {
            let source = self
                .slots
                .iter()
                .find(|slot| !slot.closing && slot.panel.session_id(cx) == owner)
                .and_then(|slot| slot.panel.chat().cloned());
            if let Some(source) = source {
                document.update(cx, |panel, cx| {
                    panel.observe_workspace_source(source, observe, cx)
                });
            }
        }
    }

    fn workspace_live_document(
        &mut self,
        source: Entity<Panel>,
        observe: bool,
        argument: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(argument, "" | "on" | "off" | "status") {
            source.update(cx, |panel, cx| {
                panel.workspace_command_notice(
                    "Usage: /observe [on|off|status] or /splitview [on|off|status]",
                    cx,
                )
            });
            return;
        }
        let page = source.read(cx).workspace_command_page(observe);
        let owner = format!("desktop-live://{}", source.read(cx).session_id);
        let existing = self.slots.iter().position(|slot| {
            !slot.closing
                && slot
                    .panel
                    .read_chat(cx)
                    .and_then(Panel::side_document_owner)
                    == Some(owner.as_str())
                && slot
                    .panel
                    .read_chat(cx)
                    .and_then(Panel::side_document_page_id)
                    == Some(page.id.as_str())
        });
        let native = cx
            .windows()
            .into_iter()
            .filter_map(|handle| handle.downcast::<panel_window::PanelWindow>())
            .find(|handle| {
                handle.read(cx).is_ok_and(|root| {
                    root.chat().is_some_and(|panel| {
                        let panel = panel.read(cx);
                        panel.side_document_owner() == Some(owner.as_str())
                            && panel.side_document_page_id() == Some(page.id.as_str())
                    })
                })
            });
        let enabled = existing.is_some() || native.is_some();
        if argument == "status" {
            source.update(cx, |panel, cx| {
                panel.workspace_command_notice(
                    format!(
                        "{} is {}. Live Markdown projections have independent scroll positions.",
                        if observe { "Observe" } else { "Chat mirror" },
                        if enabled { "on" } else { "off" }
                    ),
                    cx,
                )
            });
            return;
        }
        let turn_off = argument == "off" || (argument.is_empty() && enabled);
        if turn_off {
            if let Some(index) = existing {
                self.set_active(index, cx);
                self.close_panel(&ClosePanel, window, cx);
            }
            if let Some(handle) = native {
                let _ = handle.update(cx, |root, window, _| root.remove_document(window));
            }
            return;
        }
        if enabled {
            return;
        }
        let bridge = self.bridge.clone();
        let document = cx.new(|cx| {
            let panel = Panel::new_side_document(&owner, &page, bridge, cx);
            cx.observe(&source, move |panel: &mut Panel, source, cx| {
                let page = source.read(cx).workspace_command_page(observe);
                panel.update_side_document(&page, cx);
            })
            .detach();
            panel
        });
        if self.single_panel {
            if let Err(error) =
                panel_window::open_panel_window(document, Some(source.clone()), window, cx)
            {
                source.update(cx, |panel, cx| {
                    panel.workspace_command_notice(
                        format!("Could not open live document: {error}"),
                        cx,
                    )
                });
            }
        } else {
            self.insert_spawned_panel(document, window, cx);
        }
    }
}
