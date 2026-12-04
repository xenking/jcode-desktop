//! Account routing in a session panel: the account chip next to the other
//! status pills, the spending-limit gate card, and `/acct`.
//!
//! The daemon decides which account serves a turn. This module only shows the
//! decision, answers a gate with the keys and rows every client shares, and
//! sends routing intents typed as `/acct`.
use super::*;
use crate::input::popup::Popup;
use crate::routing::RoutingChip;
use crate::routing::gate::{GateCard, GateSnapshot};
use crate::routing::popover::{RoutingPopover, Tone};
use jcode_sdk::RoutingIntentAction;
use jcode_session_types::routing::{
    RoutingGateChoice, RoutingGateLimit, RoutingGateOption, RoutingGateWait,
};
use jcode_session_types::routing_acct::parse_acct;
use jcode_session_types::routing_gate::GateKey;

impl Panel {
    /// Record the daemon's decision for the chip. A move to another account is
    /// announced once as a notice row, with its reason, and keeps the chip up
    /// until the popover has been looked at.
    pub(super) fn routing_decision(
        &mut self,
        account: &str,
        reason: &str,
        warnings: &[String],
        cx: &mut Context<Self>,
    ) {
        let Some(chip) = RoutingChip::new(account.to_owned(), reason.to_owned(), warnings.to_vec())
        else {
            return;
        };
        let mut chip = self.with_account_icons(chip, cx);
        let previous = self.routing_chip.as_ref();
        let left = previous
            .filter(|previous| previous.account != chip.account)
            .map(|previous| (previous.account.clone(), previous.account_text()));
        chip.moved_from = match &left {
            Some((account, _)) => Some(account.clone()),
            None => previous.and_then(|previous| previous.moved_from.clone()),
        };
        if let Some((_, previous)) = left {
            self.items.push(Item::SwarmWorkerNotice(format!(
                "Account: {previous} → {} ({})",
                chip.account_text(),
                chip.reason_text()
            )));
        }
        if let Some(provider) = self.serving_api_key_provider()
            && jcode_session_types::account_icon::provider_of(&chip.account)
                .eq_ignore_ascii_case(provider)
        {
            self.account_label = chip
                .account
                .split_once(':')
                .and_then(|(_, label)| (!label.is_empty()).then(|| label.to_owned()));
        }
        self.set_picker_serving_account(Some(chip.account.clone()), cx);
        if self.routing_chip.as_ref() != Some(&chip) {
            self.routing_chip = Some(chip);
            cx.notify();
        }
    }

    pub(super) fn serving_api_key_provider(&self) -> Option<&str> {
        let provider = self.provider.as_deref()?;
        let profile =
            jcode_base::provider_catalog::openai_compatible_profile_id_for_display_name(provider);
        match self.auth_method.as_deref() {
            Some("api key") => Some(profile.unwrap_or(provider)),
            None => profile,
            _ => None,
        }
    }

    pub(super) fn sync_picker_serving_account(&self, cx: &mut Context<Self>) {
        let account = self.account_label.as_deref().and_then(|label| {
            let provider = self.provider.as_deref()?;
            let id = self.serving_api_key_provider().map_or_else(
                || crate::accounts::credential_id(provider, self.auth_method.as_deref()),
                str::to_owned,
            );
            Some(format!("{id}:{label}"))
        });
        self.set_picker_serving_account(account, cx);
    }

    fn set_picker_serving_account(&self, account: Option<String>, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_current_account(account.clone(), cx)
        });
        if let Some((PickerKind::Model, search)) = &self.picker_search {
            search.update(cx, |input, cx| input.set_current_account(account, cx));
        }
    }

    /// The popover has been looked at: a past move no longer needs the chip.
    pub(crate) fn routing_move_seen(&mut self) {
        if let Some(chip) = self.routing_chip.as_mut() {
            chip.moved_from = None;
        }
    }

    /// The icon of the account the session runs on, for the composer's model
    /// chip: the routing chip's account, else the OAuth login the runtime
    /// reports. `None` unless the provider has several accounts (or the user
    /// set an icon), since the daemon resolves icons only then.
    pub(crate) fn serving_account_icon(&self, cx: &App) -> Option<String> {
        if let Some(chip) = self.routing_chip.clone() {
            return self.with_account_icons(chip, cx).icon;
        }
        let label = self.account_label.as_deref()?;
        self.input
            .read(cx)
            .login_icon(self.provider.as_deref(), label)
    }

    /// The chip with the icons the routes carry, which the daemon resolves only
    /// where an account has to be told from its siblings.
    fn with_account_icons(&self, chip: RoutingChip, cx: &App) -> RoutingChip {
        let input = self.input.read(cx);
        chip.with_icons(|account| input.route_icon(account))
    }

    pub(super) fn open_routing_gate(
        &mut self,
        gate_id: &str,
        reason: &str,
        options: &[RoutingGateOption],
        limit: Option<&RoutingGateLimit>,
        wait: Option<&RoutingGateWait>,
        cx: &mut Context<Self>,
    ) {
        let snapshot = GateSnapshot {
            reason: reason.to_owned(),
            options: options.to_vec(),
            limit: limit.cloned(),
            wait: wait.copied(),
        };
        if let Some(gate) = self
            .routing_gate
            .as_mut()
            .filter(|gate| gate.view().gate_id == gate_id)
        {
            gate.refresh(snapshot);
            cx.notify();
            return;
        }
        self.routing_gate = Some(GateCard::new(gate_id.to_owned(), snapshot));
        self.transcript_measurements.invalidate();
        cx.notify();
    }

    /// The daemon closed a gate, answered here or elsewhere, or abandoned it.
    pub(super) fn close_routing_gate(&mut self, gate_id: &str, cx: &mut Context<Self>) {
        if self
            .routing_gate
            .as_ref()
            .is_some_and(|gate| gate.view().gate_id == gate_id)
        {
            self.dismiss_routing_gate(cx);
        }
    }

    /// A finished turn cannot still be waiting on a gate.
    pub(super) fn dismiss_routing_gate(&mut self, cx: &mut Context<Self>) {
        if self.routing_gate.take().is_some() {
            self.transcript_measurements.invalidate();
            cx.notify();
        }
    }

    pub(super) fn answer_routing_gate(
        &mut self,
        choice: RoutingGateChoice,
        cx: &mut Context<Self>,
    ) {
        static NEXT_ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let Some(gate) = self.routing_gate.as_mut() else {
            return;
        };
        gate.mark_submitting(
            NEXT_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            &choice,
        );
        let fixture_choice = choice.clone();
        self.bridge.send(Command::RoutingGateAnswer {
            session_id: self.session_id.clone(),
            gate_id: gate.view().gate_id.to_owned(),
            choice,
        });
        if crate::harness::screenshot_mode()
            && self.session_id == "screenshot-fixture"
            && std::env::var("JCODE_DESKTOP_SCREENSHOT_TRANSCRIPT").as_deref()
                == Ok("routing-journey")
        {
            let panel = cx.weak_entity();
            cx.defer(move |cx| {
              let _ = panel.update(cx, |panel, cx| {
                if fixture_choice == RoutingGateChoice::Wait {
                    let event = serde_json::json!({
                        "ev": "routing_gate", "session_id": "screenshot-fixture", "gate_id": "fixture-gate",
                        "reason": "claude:team reached its 5h limit (92% used, threshold 90%)",
                        "options": [
                            {"kind": "switch", "account": "opencode:work", "detail": "40% used", "target": {"model": "deepseek-v4.1-flash", "provider": "OpenCode Go", "paid": true}},
                            {"kind": "wait_until", "resets_at": 1900000000_i64},
                            {"kind": "ack", "account": "claude:team"}
                        ],
                        "limit": {"account": "claude:team", "model": "claude-opus", "provider": "Anthropic", "window": "5h", "used_percent": 92.0, "threshold_percent": 90.0},
                        "wait": {"resets_at": 1900000000_i64, "recheck_at": 1899998200_i64}
                    });
                    if let Ok(event) = serde_json::from_value::<ApiEvent>(event) {
                        panel.apply(&event, cx);
                        panel.routing_gate_answer_settled("fixture-gate", Ok(()), cx);
                    }
                } else if fixture_choice == RoutingGateChoice::Cancel {
                    panel.close_routing_gate("fixture-gate", cx);
                }
              });
            });
        }
        cx.notify();
    }

    /// Delivery result for an answer sent from this panel.
    pub(crate) fn routing_gate_answer_settled(
        &mut self,
        gate_id: &str,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let Some(gate) = self
            .routing_gate
            .as_mut()
            .filter(|gate| gate.view().gate_id == gate_id)
        else {
            return;
        };
        gate.settle(result);
        cx.notify();
    }

    /// Whether the gate card should take the keyboard: from the composer, or
    /// when this is the focused panel and nothing in the window has focus.
    pub(super) fn routing_gate_wants_focus(&self, window: &Window, cx: &App) -> bool {
        self.routing_gate.is_some()
            && (self.input.read(cx).is_focused(window)
                || (self.surface_focused && window.focused(cx).is_none()))
    }

    pub(super) fn handle_routing_gate_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.routing_gate.is_none() {
            return false;
        }
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return false;
        }
        // Up, Down, Enter and Escape arrive as `menu` actions.
        let key = match event.keystroke.key.as_str() {
            "tab" => GateKey::Tab,
            digit => match digit.parse::<u8>() {
                Ok(digit) if digit < 10 && digit.to_string() == event.keystroke.key => {
                    GateKey::Digit(digit)
                }
                _ => return false,
            },
        };
        self.press_routing_gate(key, window, cx)
    }

    /// Feed one key to the routing gate while this panel (not the composer or
    /// a card editor) holds the keyboard. False when the gate is not showing
    /// or does not own the keyboard.
    pub(super) fn press_routing_gate(
        &mut self,
        key: GateKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.routing_gate.is_none() {
            return false;
        }
        if !self.focus_handle.is_focused(window)
            && !self
                .transcript_selection
                .read(cx)
                .focus_handle()
                .is_focused(window)
        {
            return false;
        }
        let Some(gate) = self.routing_gate.as_mut() else {
            return false;
        };
        if gate.view().submitting {
            return true;
        }
        match gate.press(key) {
            Some(choice) => self.answer_routing_gate(choice, cx),
            None => cx.notify(),
        }
        true
    }

    /// `/acct`: steer routing for this session. Returns false for any other input.
    /// Every answer, errors included, shows in the account popover.
    pub(super) fn handle_acct_command(&mut self, trimmed: &str, cx: &mut Context<Self>) -> bool {
        let action = match parse_acct(trimmed) {
            Ok(Some(action)) => action,
            Ok(None) => return false,
            Err(usage) => {
                self.routing_intent_reply(Err(usage), cx);
                return true;
            }
        };
        self.send_routing_intent(action, cx);
        true
    }

    fn send_routing_intent(&mut self, action: RoutingIntentAction, cx: &mut Context<Self>) {
        if self.is_pending_session() {
            self.routing_intent_reply(
                Err("Account routing needs a started session. Send a message first.".into()),
                cx,
            );
        } else {
            self.bridge.send(Command::RoutingIntent {
                session_id: self.session_id.clone(),
                action,
            });
            cx.notify();
        }
    }

    /// Show the daemon's answer to a routing intent in the account popover.
    /// Routing text is never a transcript item.
    pub(crate) fn routing_intent_reply(
        &mut self,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        self.swarm_list_open = false;
        self.routing_popover.get_or_insert_default().show(result);
        cx.notify();
    }

    /// The chip click: open the popover, or close it.
    fn toggle_routing_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.routing_popover.is_some() {
            self.close_routing_popover(window, cx);
            return;
        }
        if self.picker_search.take().is_some() {
            self.model_picker_open = false;
        }
        self.swarm_list_open = false;
        self.composer_popover_trigger = Some(self.routing_trigger_focus.clone());
        self.routing_popover = Some(RoutingPopover::default());
        window.focus(&self.routing_popover_focus, cx);
        cx.notify();
    }

    pub(super) fn close_routing_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_composer_popover(&self.routing_popover_focus.clone(), false, window, cx);
        window.focus(&self.routing_trigger_focus, cx);
    }

    /// The popover above the composer: a definite width so a long row wraps
    /// onto more lines instead of being cut, and a scroll when it outgrows the window.
    pub(super) fn render_routing_popover(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let popover = self.routing_popover.as_ref()?;
        let chip = self
            .routing_chip
            .clone()
            .map(|chip| self.with_account_icons(chip, cx));
        let rows = popover.rows(chip.as_ref());
        let theme = Theme::global();
        let owner = cx.weak_entity();
        let focus = self.routing_popover_focus.clone();
        Some(
            gpui::deferred(
                Popup::new(
                    div()
                        .id("routing-popover")
                        .debug_selector(|| "routing-popover".into())
                        .track_focus(&self.routing_popover_focus)
                        .key_context(crate::menu::CONTEXT)
                        .w(px(460.))
                        .max_w_full()
                        .max_h_full()
                        .px_3()
                        .py_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded_xl()
                        .bg(theme.HEADER_BG)
                        .border_1()
                        .border_color(theme.PANEL_BORDER_FOCUS)
                        .shadow_lg()
                        .occlude()
                        .text_size(px(11.))
                        .child(
                            div()
                                .id("routing-popover-rows")
                                .debug_selector(|| "routing-popover-rows".into())
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .overflow_y_scroll()
                                .children(rows.into_iter().enumerate().map(|(index, row)| {
                                    div()
                                        .debug_selector(move || {
                                            format!("routing-popover-row-{index}")
                                        })
                                        .flex_none()
                                        .min_w_0()
                                        .line_height(px(16.))
                                        .whitespace_normal()
                                        .font_family(theme.FONT_MONO)
                                        .text_color(match row.tone {
                                            Tone::Plain => theme.TEXT_DIM,
                                            Tone::Warn => theme.WARN,
                                        })
                                        .child(row.text)
                                })),
                        )
                        .child(
                            div()
                                .id("routing-popover-manage")
                                .debug_selector(|| "routing-popover-manage".into())
                                .flex_none()
                                .line_height(px(16.))
                                .text_color(theme.ACCENT)
                                .cursor_pointer()
                                .hover(|el| el.underline())
                                .child("Manage accounts")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_routing_popover(window, cx);
                                    window.dispatch_action(
                                        Box::new(crate::ui_actions::OpenAccounts {
                                            source: cx.entity_id(),
                                            login_command: None,
                                        }),
                                        cx,
                                    );
                                })),
                        ),
                    px(5.),
                )
                .at_composer()
                .dismiss_outside(Some(std::rc::Rc::new(move |window, cx| {
                    let _ = owner.update(cx, |panel, cx| {
                        panel.dismiss_composer_popover(&focus, true, window, cx);
                    });
                }))),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// The account chip: only while the daemon moved the session or warns about
    /// its account. A local session's model chip already leads with the serving
    /// account's icon, so repeating its name there is noise. A paired session's
    /// account is not in this machine's routing view and has no icon to carry,
    /// so its name stays visible.
    pub(super) fn render_routing_chip(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let Some(chip) = self.routing_chip.clone().filter(RoutingChip::is_alert) else {
            if self.serving_api_key_provider().is_some()
                || !crate::harness::is_remote_session(&self.session_id)
                || self.serving_account_icon(cx).is_some()
            {
                return None;
            }
            let account = self.account_label.as_deref()?.trim();
            return (!account.is_empty()).then(|| {
                super::chrome::composer_pill("composer-serving-account")
                    .cursor_default()
                    .min_w_0()
                    .max_w(px(220.))
                    .child(div().truncate().child(account.to_owned()))
                    .into_any_element()
            });
        };
        let chip = self.with_account_icons(chip, cx);
        let theme = Theme::global();
        let marker = chip.warning_marker();
        let account = chip.account_text();
        Some(
            crate::keyboard::popover_trigger(
                super::chrome::composer_pill("composer-routing-chip"),
                &self.routing_trigger_focus,
            )
            .relative()
            .children(crate::fixture_control_targets::marker(
                || "routing-chip".into(),
                || Some(self.session_id.clone()),
            ))
            .flex_shrink_1()
            .min_w_0()
            .max_w(px(220.))
            .overflow_hidden()
            .px_2()
            .gap_1()
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_routing_popover(window, cx);
            }))
            .child(
                div()
                    .debug_selector(|| "composer-routing-account".into())
                    .min_w_0()
                    .truncate()
                    .child(account),
            )
            .children(marker.map(|marker| {
                div()
                    .debug_selector(|| "composer-routing-warning".into())
                    .flex_none()
                    .text_color(theme.WARN)
                    .child(marker)
            }))
            .into_any_element(),
        )
    }

    /// The gate card: the reason, one pill row per way out, and Cancel.
    pub(super) fn render_routing_gate_card(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let gate = self.routing_gate.as_ref()?;
        let theme = Theme::global();
        let focused = self.focus_handle.is_focused(window);
        let view = gate.view();
        let submitting = view.submitting;
        let mut children = Vec::new();
        // Keep quota and wait rows in one node when the same gate is refreshed.
        let mut facts = Vec::new();
        if let Some(limit) = view.limit {
            facts.extend([
                serde_json::json!({"key": "Account", "value": limit.account}),
                serde_json::json!({"key": "Model", "value": limit.model}),
                serde_json::json!({"key": "Provider", "value": limit.provider}),
                serde_json::json!({"key": "Window", "value": limit.window.as_deref().unwrap_or("Not reported")}),
                serde_json::json!({"key": "Usage", "value": limit.used_percent.map(|used| format!("{used}%")).unwrap_or_else(|| "Not reported".into())}),
                serde_json::json!({"key": "Threshold", "value": limit.threshold_percent.map(|threshold| format!("{threshold}%")).unwrap_or_else(|| "Not reported".into())}),
            ]);
        } else {
            children.push(
                serde_json::json!({"type": "text", "key": "legacy-reason", "text": view.reason}),
            );
        }
        if let Some(wait) = view.confirmed_wait {
            facts.extend([
                serde_json::json!({"key": "Provider reset", "value": jcode_session_types::routing_gate::reset_clock(wait.resets_at)}),
                serde_json::json!({"key": "Next check", "value": jcode_session_types::routing_gate::reset_clock(wait.recheck_at)}),
            ]);
        }
        if !facts.is_empty() {
            children.push(
                serde_json::json!({"type": "key_value", "key": "quota-details", "rows": facts}),
            );
        }
        children.extend(view.rows.iter().enumerate().map(|(index, text)| {
            serde_json::json!({
                "type": "button", "key": format!("routing-gate-row-{index}"),
                "label": format!("{}  {text}", index + 1),
                "variant": if index == view.cursor && focused { "primary" } else { "secondary" },
                "disabled": submitting,
                "on_press": {"action": "routing.choose", "args": {"row": index}}
            })
        }));
        // This is the native applet node subset, not an A2UI Express program.
        // Row actions are local and resolve only against the still-open gate.
        let document: jcode_applet_types::Document = serde_json::from_value(serde_json::json!({
            "revision": 1, "title": "Routing limit",
            "view": {"type": "stack", "gap": "xs", "children": children}
        }))
        .expect("built-in routing gate document is valid");
        let owner = cx.weak_entity();
        let window_handle = window.window_handle();
        let gate_id = view.gate_id.to_owned();
        let displayed_revision = view.options_revision;
        let emit: crate::applet_view::Emit = std::rc::Rc::new(move |event, app| {
            let crate::applet_view::ViewEvent::Action { action, .. } = event else {
                return;
            };
            if action.action != "routing.choose" {
                return;
            }
            let Some(index) = action
                .args
                .get("row")
                .and_then(|v| v.as_u64())
                .and_then(|v| usize::try_from(v).ok())
            else {
                return;
            };
            let owner = owner.clone();
            let gate_id = gate_id.clone();
            app.defer(move |app| {
                let _ = window_handle.update(app, |_, window, app| {
                    owner.update(app, |panel, cx| {
                        let Some(gate) = panel
                            .routing_gate
                            .as_mut()
                            .filter(|gate| gate.view().gate_id == gate_id)
                        else {
                            return;
                        };
                        let choice = gate.choose_row(index, displayed_revision);
                        if let Some(choice) = choice {
                            window.focus(&panel.focus_handle, cx);
                            panel.answer_routing_gate(choice, cx);
                        } else {
                            cx.notify();
                        }
                    })
                });
            });
        });
        let assets = std::cell::RefCell::new(std::mem::take(
            cx.default_global::<crate::applet_host::AssetCache>(),
        ));
        let render = crate::applet_view::RenderCx {
            scope: "routing-gate",
            document: &document,
            assets: &assets,
            selection: &self.applet_selection,
            emit,
            compact: true,
            control_session: Some(&self.session_id),
            granted: &[],
            session_tasks: None,
        };
        let rows = crate::applet_view::render(&render, window, cx);
        *cx.default_global::<crate::applet_host::AssetCache>() = assets.into_inner();
        Some(
            super::ask_frame::frame("routing-gate-card")
                .debug_selector(|| "routing-gate-card".into())
                .gap_2()
                .p_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_size(px(11.))
                        .text_color(theme.TEXT_DIM)
                        .child(
                            div()
                                .debug_selector(|| "routing-gate-title".into())
                                .child("Routing · limit reached"),
                        )
                        .child(div().truncate().child(if submitting && view.delivered {
                            "Sent · awaiting daemon".to_owned()
                        } else if submitting {
                            "Sending…".to_owned()
                        } else if let Some(wait) = view.confirmed_wait {
                            format!(
                                "Waiting · next check {}",
                                jcode_session_types::routing_gate::reset_clock(wait.recheck_at)
                            )
                        } else if view.wait_requested {
                            "Wait requested · Esc cancel".to_owned()
                        } else {
                            "↑↓ move · Enter choose · Esc cancel".to_owned()
                        })),
                )
                .child(
                    div()
                        .debug_selector(|| "routing-gate-rows".into())
                        .child(rows),
                )
                .children(view.error.map(|error| {
                    div()
                        .debug_selector(|| "routing-gate-error".into())
                        .text_size(px(11.))
                        .text_color(theme.WARN)
                        .child(error.to_owned())
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
#[path = "panel_routing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "panel_routing_popover_tests.rs"]
mod popover_tests;
