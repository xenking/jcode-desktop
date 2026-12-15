//! Opening and closing the composer popovers.
use super::*;
use crate::components::{ContextMenu, ContextMenuEntry};

pub(super) struct EffortMenuState {
    pub(super) menu: Entity<ContextMenu>,
    _dismiss: gpui::Subscription,
}

impl Panel {
    pub(super) fn render_attach_files_button(
        &self,
        icon: &'static [u8],
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        super::chrome::bar_icon_button("attach-files", false)
            .debug_selector(|| "attach-files".into())
            .tooltip(|_, cx| {
                cx.new(|_| {
                    super::meter::MeterTooltip(
                        "Attach files (10 MiB each), images or videos (16 MiB). Use @ to reference a path.".into(),
                    )
                })
                .into()
            })
            .child(
                gpui::svg()
                    .data(icon)
                    .size(px(super::chrome::BAR_ICON))
                    .text_color(Theme::global().TEXT_DIM),
            )
            .on_click(cx.listener(|panel, _, window, cx| {
                panel.input.update(cx, |input, cx| input.choose_files(window, cx));
                cx.stop_propagation();
            }))
    }

    pub(crate) fn refresh_account_meters(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |_, cx| cx.notify());
        if let Some((_, search)) = &self.picker_search {
            search.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    pub(super) fn open_search(&mut self, kind: PickerKind, cx: &mut Context<Self>) {
        self.open_search_with_routes(kind, None, cx);
    }

    pub(in crate::panel) fn open_route_pin_search(
        &mut self,
        attachment_id: u64,
        routes: Vec<jcode_sdk::ModelRouteInfo>,
        cx: &mut Context<Self>,
    ) {
        self.open_search_with_routes(
            PickerKind::RoutePin,
            Some((attachment_id, routes.into())),
            cx,
        );
    }

    fn open_search_with_routes(
        &mut self,
        kind: PickerKind,
        pin_routes: Option<(u64, std::rc::Rc<[jcode_sdk::ModelRouteInfo]>)>,
        cx: &mut Context<Self>,
    ) {
        self.swarm_list_open = false;
        self.routing_popover = None;
        self.effort_menu = None;
        self.branch_popover.open = false;
        self.select_background_job(None, cx);
        if kind == PickerKind::Context {
            self.load_mcp_servers(cx);
        }
        let settings = self.input.read(cx).picker_settings();
        let models = self.available_models.clone();
        let deferred = self.session_deferred();
        let submit = cx.weak_entity();
        let cancel = cx.weak_entity();
        let outside = cx.weak_entity();
        let speed = cx.weak_entity();
        let pin = cx.weak_entity();
        let accepted = cx.weak_entity();
        let draft = self.input.downgrade();
        let search = cx.new(|cx| {
            let placeholder = match kind {
                PickerKind::Model => "Select a model...",
                PickerKind::RoutePin => "Choose a model and account…",
                PickerKind::Effort => "Search effort…",
                PickerKind::Mode => "Search modes and skills • Tab toggles • Enter closes",
                PickerKind::Context => "Search skills and context…",
            };
            let choices = pin_routes.clone();
            let mut input = PromptInput::new(cx, placeholder, move |content, _, window, app| {
                if let Some(panel) = submit.upgrade() {
                    panel.update(app, |panel, cx| {
                        if kind == PickerKind::RoutePin {
                            if let Some((attachment_id, routes)) = &choices
                                && let Some(spec) = content.strip_prefix("/model ")
                                && let Ok(index) = spec.parse::<usize>()
                                && let Some(route) = routes.get(index)
                            {
                                panel.select_route_pin(*attachment_id, route.clone(), window, cx);
                            }
                            return;
                        }
                        if matches!(kind, PickerKind::Mode | PickerKind::Context) {
                            if content.starts_with("/mode toggle ") || content == "/mode off" {
                                if panel.session_deferred() {
                                    panel.handle_slash_command(&content, cx);
                                } else {
                                    panel.handle_runtime_command(&content, cx);
                                }
                            }
                            return;
                        }
                        if content.starts_with("/model ") || content.starts_with("/effort ") {
                            panel.handle_slash_command(&content, cx);
                        }
                        panel.picker_search = None;
                        panel.model_picker_open = false;
                        panel.composer_popover_trigger = None;
                        panel.focus_pending = true;
                        cx.notify();
                    });
                }
            })
            .with_on_overlay_cancel(move |app| {
                if let Some(panel) = cancel.upgrade() {
                    panel.update(app, |panel, cx| {
                        panel.picker_search = None;
                        panel.model_picker_open = false;
                        panel.focus_pending = true;
                        cx.notify();
                    });
                    true
                } else {
                    false
                }
            })
            .with_on_picker_outside(move |focus, window, app| {
                let _ = outside.update(app, |panel, cx| {
                    panel.dismiss_composer_popover(focus, true, window, cx);
                });
            });
            input.apply_picker_settings(settings, cx);
            input.scope_account_usage_to(&self.session_id);
            input.set_pending_session(deferred, cx);
            if let Some((_, routes)) = pin_routes {
                input.start_pin_model_search(&routes, cx);
            } else {
                input = input.with_on_model_speed(move |choice, app| {
                    let _ = speed.update(app, |panel, cx| panel.choose_model_speed(choice, cx));
                });
                if kind == PickerKind::Model {
                    input = input.with_on_model_pin(move |choice, window, app| {
                        let _ = pin.update(app, |panel, cx| {
                            panel.stage_model_route_pin(choice, window, cx)
                        });
                    });
                }
                input.set_speed_picker(self.speed_picker(), cx);
                input.start_picker_search(
                    match kind {
                        PickerKind::Model | PickerKind::RoutePin => "/model",
                        PickerKind::Effort => "/effort",
                        PickerKind::Mode | PickerKind::Context => "/mode",
                    },
                    models,
                    cx,
                );
            }
            if kind == PickerKind::Context {
                input.set_skills(self.skills.clone(), cx);
                input.set_current_modes(self.mode_names().to_vec(), self.mode_catalog.clone(), cx);
                input.start_context_picker(
                    self.composer_context_root(),
                    draft,
                    move |app| {
                        let _ = accepted.update(app, |panel, cx| {
                            panel.picker_search = None;
                            panel.composer_popover_trigger = None;
                            panel.focus_pending = true;
                            cx.notify();
                        });
                    },
                    cx,
                );
                input.set_mcp_servers(self.mcp_servers.clone(), cx);
            }
            input
        });
        self.picker_search = Some((kind, search));
        self.focus_pending = true;
        cx.notify();
    }

    pub(super) fn dismiss(
        &mut self,
        expected: &FocusHandle,
        restore_if_focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An outside click can open a different picker. Never dismiss that one.
        if self.composer_popover_focus(cx).as_ref() != Some(expected) {
            return;
        }
        let restore = restore_if_focused && expected.contains_focused(window, cx);
        if self.picker_search.take().is_some() {
            self.model_picker_open = false;
        } else if self.effort_menu.take().is_some() {
        } else if self.branch_popover.open {
            self.branch_popover.open = false;
        } else {
            self.swarm_list_open = false;
            if self.routing_popover.take().is_some() {
                self.routing_move_seen();
            }
            self.select_background_job(None, cx);
        }
        self.composer_popover_trigger = None;
        if restore {
            self.focus_input(window, cx);
        }
        cx.notify();
    }

    /// Close the Thinking Effort menu. Dismissing it (Escape) hands the
    /// keyboard back to its trigger; choosing a level refocuses the composer.
    pub(super) fn close_effort_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.effort_menu.take().is_some() {
            match self.composer_popover_trigger.take() {
                Some(trigger) => window.focus(&trigger, cx),
                None => self.focus_input(window, cx),
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_effort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_side_document() {
            return;
        }
        if self.effort_menu.is_some() {
            self.effort_menu = None;
            self.composer_popover_trigger = None;
            self.focus_input(window, cx);
            cx.notify();
            return;
        }
        if self.model_picker_open {
            if self.picker_search.is_some() {
                self.close_model_picker(cx);
            } else {
                // A typed /model is still a draft, not a transient menu.
                self.model_picker_open = false;
            }
        }
        self.picker_search = None;
        self.branch_popover.open = false;
        self.swarm_list_open = false;
        self.routing_popover = None;
        self.login = None;
        self.recovery_picker_open = false;

        let ladder = self.effort_ladder();
        if ladder.is_empty() {
            self.focus_input(window, cx);
            cx.notify();
            return;
        }
        let default_level = crate::effort::default_level(&ladder);
        let current = self
            .reasoning_effort
            .as_deref()
            .or_else(|| {
                self.worker_record
                    .as_ref()
                    .and_then(|record| record.effort.as_deref())
            })
            .map(|effort| effort.trim().to_ascii_lowercase());
        let panel = cx.weak_entity();
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx)
                .min_width(px(196.0))
                .debug_selector("effort-context-menu")
                .header("Thinking Effort");
            for level in ladder {
                let panel = panel.clone();
                let mut entry = ContextMenuEntry::new(
                    crate::effort::label(level).to_string(),
                    move |window, app| {
                        let _ = panel.update(app, |panel, cx| {
                            panel.effort_menu = None;
                            panel.composer_popover_trigger = None;
                            panel.request_effort_from_menu(level, cx);
                            panel.focus_input(window, cx);
                            cx.notify();
                        });
                    },
                );
                entry = entry.debug_selector(format!("effort-menu-{level}"));
                if let Some(mark) = crate::effort_icon::svg_data(level) {
                    entry = entry
                        .icon(mark)
                        .icon_color(crate::effort_icon::ink(level, Theme::global()));
                }
                if default_level == Some(level) {
                    entry = entry.detail("(default)");
                }
                if current.as_deref() == Some(level) {
                    entry = entry.checked(true);
                }
                menu = menu.entry(entry);
            }
            menu.select_checked()
        });
        let dismiss = cx.subscribe_in(
            &menu,
            window,
            |panel, _, _: &gpui::DismissEvent, window, cx| {
                panel.close_effort_menu(window, cx);
            },
        );
        let focus = menu.read(cx).focus_handle(cx);
        self.effort_menu = Some(EffortMenuState {
            menu,
            _dismiss: dismiss,
        });
        self.composer_popover_trigger =
            Some(self.picker_triggers[PickerKind::Effort as usize].clone());
        window.focus(&focus, cx);
        cx.notify();
    }
}
