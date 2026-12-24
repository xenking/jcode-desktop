//! Account routing in a session panel: the account chip next to the other
//! status pills, the spending-limit gate card, and `/acct`.
//!
//! The daemon decides which account serves a turn. This module only shows the
//! decision, answers a gate with the keys and rows every client shares, and
//! sends the same routing intents as `/acct`.
use super::*;
use crate::components::styles::Radius;
use crate::components::{Button, ButtonStyle, IconButton, Tooltip};
use crate::harness::RoutePinView;
use crate::input::ModelPinChoice;
use crate::input::popup::Popup;
use crate::routing::RoutingChip;
use crate::routing::gate::{GateCard, GateSnapshot};
use crate::routing::popover::{RoutingPopover, Tone};
use jcode_sdk::{ModelRouteInfo, RoutingIntentAction, RoutingRoutePin, RoutingRoutePinScope};
use jcode_session_types::routing::{
    RoutingGateChoice, RoutingGateLimit, RoutingGateOption, RoutingGateWait, RoutingView,
};
use jcode_session_types::routing_acct::parse_acct;
use jcode_session_types::routing_gate::GateKey;

const ACCOUNT_ICON: &[u8] = include_bytes!("../../../../../../assets/icons/account.svg");
const CLOSE_ICON: &[u8] = include_bytes!("../../../../../../assets/icons/close.svg");
const EDIT_ICON: &[u8] = include_bytes!("../../../../../../assets/icons/pencil.svg");
const LIST_ICON: &[u8] = include_bytes!("../../../../../../assets/icons/list.svg");
const PIN_ICON: &[u8] = include_bytes!("../../../../../../assets/icons/pin.svg");

/// Inline editor for one account's capacity multiplier override.
pub(super) struct MultiplierEdit {
    pub account: String,
    pub input: Entity<PromptInput>,
    pub error: Option<String>,
    pub submitting: bool,
}

impl Panel {
    /// Record the daemon's decision for the chip. A move to another account is
    /// announced once as a notice row, with its reason, and keeps the chip up
    /// until the popover has been looked at.
    pub(super) fn routing_decision(
        &mut self,
        account: &str,
        reason: &str,
        warnings: &[String],
        pending: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(chip) = RoutingChip::new(account.to_owned(), reason.to_owned(), warnings.to_vec())
        else {
            return;
        };
        self.routing_pending = pending.map(str::to_owned);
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
            let asked_for = self.explicit_account.take().is_some_and(|label| {
                chip.account
                    .split_once(':')
                    .is_some_and(|(_, account)| account == label)
            });
            if !asked_for {
                self.items.push(Item::SwarmWorkerNotice(format!(
                    "Account: {previous} → {} ({})",
                    chip.account_text(),
                    chip.reason_text()
                )));
            }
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

    /// Whether this session uses this desktop's routing view and pool.
    pub(crate) fn owns_local_routing(&self) -> bool {
        !crate::harness::is_remote_session(&self.session_id)
    }

    /// The workspace's latest routing view feeds every panel's routing panel.
    pub(crate) fn set_routing_view(
        &mut self,
        view: Option<jcode_session_types::routing::RoutingView>,
        cx: &mut Context<Self>,
    ) {
        let view = view.filter(|_| self.owns_local_routing());
        if self.routing_view != view {
            self.routing_view = view;
            cx.notify();
        }
    }

    /// Whether the workspace handed this panel the runtime's routing view.
    #[cfg(test)]
    pub(crate) fn test_has_routing_view(&self) -> bool {
        self.routing_view.is_some()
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

    pub(crate) fn serving_account_icon(&self, cx: &App) -> Option<String> {
        let (account, icon) = if let Some(chip) = &self.routing_chip {
            let icon = self.with_account_icons(chip.clone(), cx).icon;
            (chip.account.clone(), icon)
        } else if let Some(label) = self.account_label.as_deref() {
            let icon = self
                .input
                .read(cx)
                .login_icon(self.provider.as_deref(), label);
            (label.to_owned(), icon)
        } else if self.is_pending_session() {
            // No runtime has reported an account yet: the draft starts on the
            // route its model choice names in the destination's catalog.
            let model = self
                .draft_config
                .model
                .as_deref()
                .or(self.model.as_deref())?;
            self.input.read(cx).chosen_route_account(model)?
        } else {
            return None;
        };
        let remote = crate::harness::is_remote_session(&self.session_id) || self.is_remote_draft();
        icon.or_else(|| {
            (remote && self.serving_api_key_provider().is_none() && !account.trim().is_empty())
                .then(|| jcode_session_types::account_icon::account_icon(&account, None))
        })
    }

    pub(crate) fn sidebar_account_icon(&self, cx: &App) -> Option<String> {
        let account = self
            .routing_chip
            .as_ref()
            .map(|chip| chip.account.as_str())
            .or(self.account_label.as_deref())?;
        self.input
            .read(cx)
            .login_has_peers(self.provider.as_deref(), account)
            .then(|| self.serving_account_icon(cx))
            .flatten()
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
            let revision = gate.view().options_revision;
            gate.refresh(snapshot);
            if gate.view().options_revision != revision {
                self.gate_picker.clear();
            }
            cx.notify();
            return;
        }
        self.gate_picker.clear();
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
            self.gate_picker.clear();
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
        self.gate_picker.clear();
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
            && !self.gate_picker.is_open()
            && (self.input.read(cx).is_focused(window)
                || (self.surface_focused && window.focused(cx).is_none()))
    }

    pub(super) fn handle_routing_gate_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.routing_gate.is_none() || self.gate_picker.is_open() {
            return false;
        }
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return false;
        }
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
        if self.routing_gate.is_none() || self.gate_picker.is_open() {
            return false;
        }
        if key == GateKey::Enter && self.gate_picker.confirm_has_focus(window) {
            self.answer_selected_gate_model(window, cx);
            return true;
        }
        if self.press_gate_model_picker(key, window, cx) {
            return true;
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

    fn answer_selected_gate_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(choice) = self.take_gate_model_answer(window, cx) {
            self.answer_routing_gate(choice, cx);
        }
    }

    /// `/acct`: steer routing for this session. Returns false for any other input.
    /// Every answer, errors included, shows in the account popover.
    pub(super) fn handle_acct_command(&mut self, trimmed: &str, cx: &mut Context<Self>) -> bool {
        if trimmed == "/acct" {
            self.open_routing_panel(cx);
            return true;
        }
        let action = match parse_acct(trimmed) {
            Ok(Some(action)) => action,
            Ok(None) => return false,
            Err(usage) => {
                self.routing_intent_reply(Err(usage), cx);
                return true;
            }
        };
        if action.is_route_pin() {
            self.open_routing_panel(cx);
            if !matches!(
                action,
                RoutingIntentAction::RoutePinStatus | RoutingIntentAction::RoutePinStatusForServer
            ) {
                self.send_route_pin(action, cx);
            }
            return true;
        }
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

    /// The updated view after a multiplier override was set or cleared.
    pub(crate) fn routing_multiplier_result(
        &mut self,
        result: Result<RoutingView, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(view) => {
                self.routing_multiplier_edit = None;
                self.set_session_routing_view(Ok(view), cx);
            }
            Err(error) => {
                if let Some(edit) = &mut self.routing_multiplier_edit {
                    edit.submitting = false;
                    edit.error = Some(error);
                }
                cx.notify();
            }
        }
    }

    pub(super) fn open_routing_multiplier_edit(
        &mut self,
        account: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(edit) = &self.routing_multiplier_edit
            && edit.account == account
        {
            window.focus(&edit.input.read(cx).editor_focus(), cx);
            return;
        }
        let weak = cx.weak_entity();
        let submit_account = account.to_owned();
        let input = cx.new(|cx| {
            PromptInput::new(cx, "20x or auto", move |text, _, _, cx| {
                let account = submit_account.clone();
                let _ = weak.update(cx, |panel, cx| {
                    panel.submit_routing_multiplier_text(&account, &text, cx);
                });
            })
            .without_command_completion()
            .without_chrome()
            .with_compact_padding()
        });
        window.focus(&input.read(cx).editor_focus(), cx);
        self.routing_multiplier_edit = Some(MultiplierEdit {
            account: account.to_owned(),
            input,
            error: None,
            submitting: false,
        });
        cx.notify();
    }

    pub(super) fn submit_routing_multiplier_text(
        &mut self,
        account: &str,
        raw: &str,
        cx: &mut Context<Self>,
    ) {
        match parse_multiplier_input(raw) {
            Ok(multiplier) => self.dispatch_routing_multiplier(account, multiplier, cx),
            Err(error) => {
                if let Some(edit) = &mut self.routing_multiplier_edit {
                    edit.error = Some(error);
                    edit.submitting = false;
                }
                cx.notify();
            }
        }
    }

    pub(super) fn dispatch_routing_multiplier(
        &mut self,
        account: &str,
        multiplier: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        if let Some(edit) = &mut self.routing_multiplier_edit {
            edit.error = None;
            edit.submitting = true;
        }
        self.bridge.send(Command::SetRoutingMultiplier {
            session_id: self.session_id.clone(),
            account: account.to_owned(),
            multiplier,
        });
        cx.notify();
    }

    /// Show the daemon's answer to a routing intent in the account popover.
    /// Routing text is never a transcript item.
    pub(crate) fn routing_intent_reply(
        &mut self,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.routing_popover.is_none() {
            self.open_routing_panel(cx);
        }
        if let Some(popover) = &mut self.routing_popover {
            popover.show(result);
        }
        cx.notify();
    }

    pub(crate) fn set_session_routing_view(
        &mut self,
        result: Result<RoutingView, String>,
        cx: &mut Context<Self>,
    ) {
        self.session_routing_view = Some(result);
        cx.notify();
    }

    pub(super) fn open_routing_panel(&mut self, cx: &mut Context<Self>) {
        self.picker_search = None;
        self.model_picker_open = false;
        self.swarm_list_open = false;
        self.clear_route_pin_draft();
        self.route_pin.show_account_controls = false;
        self.routing_popover = Some(RoutingPopover::default());
        self.refresh_route_pin_view();
        cx.notify();
    }

    /// The account icon or the alert chip: open the routing panel, or close it.
    pub(crate) fn toggle_routing_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.routing_popover.is_some() {
            self.close_routing_panel(window, cx);
            return;
        }
        self.composer_popover_trigger = Some(self.routing_trigger_focus.clone());
        self.open_routing_panel(cx);
        window.focus(&self.routing_popover_focus, cx);
    }

    pub(super) fn close_routing_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.routing_multiplier_edit = None;
        self.dismiss_composer_popover(&self.routing_popover_focus.clone(), false, window, cx);
        window.focus(&self.routing_trigger_focus, cx);
    }

    /// What the routing panel shows, or `None` before the runtime reports any
    /// routing configuration.
    pub(super) fn routing_panel(&self, cx: &App) -> Option<crate::routing::panel::RoutingPanel> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |now| now.as_secs() as i64);
        let serving = self.serving_account_id(cx);
        let view = self
            .session_routing_view
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .or(self.routing_view.as_ref());
        crate::routing::panel::RoutingPanel::new(
            view,
            self.routing_chip.as_ref(),
            self.routing_pending.as_deref(),
            serving.as_deref(),
            view.is_some_and(|view| view.mode == "auto"),
            now,
        )
    }

    /// The account that serves this session: the daemon's decision, else what
    /// the model picker resolved from the runtime's routes.
    pub(super) fn serving_account_id(&self, cx: &App) -> Option<String> {
        if let Some(chip) = &self.routing_chip {
            return Some(chip.account.clone());
        }
        self.input.read(cx).current_account().map(str::to_owned)
    }

    /// The routing panel above the composer. It borrows the context popover's
    /// container, typography and row rhythm, and the usage panel's per-window
    /// bars, so routing never invents a second popover style.
    pub(super) fn render_routing_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let popover = self.routing_popover.as_ref()?;
        let panel = self.routing_panel(cx);
        let theme = Theme::global();
        let owner = cx.weak_entity();
        let focus = self.routing_popover_focus.clone();
        let pinned = self.has_effective_route_pin();
        let mut sections = vec![self.render_route_pins(cx)];
        if let Some(panel) = &panel {
            sections.push(routing_now_block(panel, pinned, theme));
            if !pinned {
                sections.push(routing_next_block(panel, theme));
            }
            if !panel.account_rows().is_empty() {
                sections.push(self.routing_accounts_block(panel, theme, cx));
            }
            if panel.why().is_some() || !panel.warnings().is_empty() {
                sections.push(
                    div()
                        .debug_selector(|| "routing-panel-why-section".into())
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(routing_heading("routing-panel-why-heading", "Why", theme))
                        .children(panel.why().map(|why| {
                            div()
                                .debug_selector(|| "routing-panel-why".into())
                                .whitespace_normal()
                                .text_size(px(12.))
                                .text_color(theme.composer_secondary())
                                .child(why.to_owned())
                        }))
                        .children(panel.warnings().iter().enumerate().map(|(index, warning)| {
                            div()
                                .debug_selector(move || format!("routing-panel-warning-{index}"))
                                .whitespace_normal()
                                .text_size(px(12.))
                                .text_color(theme.WARN)
                                .child(format!("⚠ {warning}"))
                        }))
                        .into_any_element(),
                );
            }
            if self.route_pin.show_account_controls
                && !pinned
                && let Some(choices) = panel.account_pin_choices()
            {
                sections.insert(1, self.routing_account_controls(choices, cx));
            }
        } else if !pinned
            && !popover.has_reply()
            && let Some(chip) = self
                .routing_chip
                .clone()
                .map(|chip| self.with_account_icons(chip, cx))
        {
            sections.extend(routing_reply_block(popover.rows(Some(&chip)), theme));
        }
        if popover.has_reply() {
            sections.splice(1..1, routing_reply_block(popover.rows(None), theme));
        }
        if let Some(Err(error)) = &self.session_routing_view {
            sections.push(
                div()
                    .debug_selector(|| "routing-panel-runtime-error".into())
                    .text_size(px(12.))
                    .text_color(theme.WARN)
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        let header = self.routing_header(panel.as_ref(), cx);
        Some(
            gpui::deferred(
                Popup::new(
                    crate::keyboard::tab_navigation(div())
                        .id("routing-panel")
                        .debug_selector(|| "routing-panel".into())
                        .track_focus(&self.routing_popover_focus)
                        .key_context(crate::menu::CONTEXT)
                        .w(px(336.))
                        .max_w_full()
                        .max_h_full()
                        .p(px(9.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .rounded(Radius::LG)
                        .border_1()
                        .border_color(theme.INPUT_BORDER)
                        .bg(theme.popover_background())
                        .shadow_lg()
                        .occlude()
                        .font_family(theme.FONT_UI)
                        .text_size(px(13.))
                        .text_color(theme.TEXT)
                        .child(header)
                        .child(
                            div()
                                .id("routing-panel-body")
                                .debug_selector(|| "routing-panel-body".into())
                                .min_h_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .overflow_y_scroll()
                                .children(sections),
                        ),
                    px(5.),
                )
                .at_composer_right()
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

    fn routing_header(
        &self,
        routing: Option<&crate::routing::panel::RoutingPanel>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let attached = self.supports_route_pins() && !self.is_pending_session();
        let policy = attached
            && !self.has_effective_route_pin()
            && routing
                .and_then(|routing| routing.account_pin_choices())
                .is_some();
        div()
            .flex()
            .flex_none()
            .items_center()
            .flex_wrap()
            .gap_x_1()
            .child(
                div()
                    .debug_selector(|| "routing-panel-title".into())
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Routing"),
            )
            .children(
                (attached && !self.available_models.is_empty() && !self.has_effective_route_pin())
                    .then(|| {
                        icon_action(
                            "routing-panel-model",
                            "Change model without pinning",
                            EDIT_ICON,
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open_model_picker(cx)))
                    }),
            )
            .children(policy.then(|| {
                icon_action(
                    "routing-account-controls",
                    "Route by account",
                    PIN_ICON,
                    false,
                )
                .selected(self.route_pin.show_account_controls)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.route_pin.show_account_controls = !this.route_pin.show_account_controls;
                    cx.notify();
                }))
            }))
            .children(attached.then(|| {
                icon_action(
                    "routing-panel-status",
                    "Show routing status",
                    LIST_ICON,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.send_routing_intent(RoutingIntentAction::Status, cx);
                }))
            }))
            .children(
                self.owns_local_routing()
                    .then(|| self.routing_manage_button(cx)),
            )
    }

    fn routing_account_controls(
        &self,
        accounts: &[crate::routing::panel::Choice],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let choices = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(accounts.iter().enumerate().map(|(index, choice)| {
                let account = choice.account.clone();
                let id = format!("routing-panel-choice-{index}");
                Button::new(id.clone(), choice.text.clone())
                    .debug_selector(id)
                    .button_style(ButtonStyle::Subtle)
                    .max_w_full()
                    .truncate()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_routing_intent(
                            RoutingIntentAction::Pin {
                                account: Some(account.clone()),
                            },
                            cx,
                        );
                    }))
            }))
            .child(
                action_button("routing-panel-release", "Clear account pin", false).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.send_routing_intent(RoutingIntentAction::Pin { account: None }, cx);
                    }),
                ),
            );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(detail(
                "Pin the account for this session and its children, without pinning a model.",
            ))
            .child(choices)
            .into_any_element()
    }

    fn routing_accounts_block(
        &self,
        panel: &crate::routing::panel::RoutingPanel,
        theme: &crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut block = div()
            .debug_selector(|| "routing-panel-accounts".into())
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(routing_heading(
                "routing-panel-accounts-heading",
                "Accounts",
                theme,
            ));
        for (index, row) in panel.account_rows().iter().enumerate() {
            let editing = self
                .routing_multiplier_edit
                .as_ref()
                .is_some_and(|edit| edit.account == row.account);
            block = block.child(self.routing_account_row(index, row, editing, theme, cx));
            if editing && let Some(edit) = &self.routing_multiplier_edit {
                block = block.child(self.routing_multiplier_editor(index, row, edit, theme, cx));
            }
        }
        block.into_any_element()
    }

    fn routing_account_row(
        &self,
        index: usize,
        row: &crate::routing::panel::AccountRow,
        editing: bool,
        theme: &crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let label_selector = format!("routing-account-label-{index}");
        let label = div()
            .debug_selector(move || label_selector.clone())
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(11.))
            .text_color(theme.TEXT)
            .child(match &row.icon {
                Some(icon) => format!("{icon} {}", row.name),
                None => row.name.clone(),
            });
        let mut facts = div()
            .id(format!("routing-account-facts-{index}"))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(3.))
            .whitespace_nowrap()
            .text_size(px(10.))
            .text_color(theme.TEXT_DIM)
            .tooltip(Tooltip::text(row.detail()).builder());
        if let Some(text) = &row.multiplier_text {
            facts = facts.child(
                div()
                    .debug_selector(move || format!("routing-account-multiplier-{index}"))
                    .child(text.clone()),
            );
        }
        if let Some(text) = &row.room_text {
            facts = facts.child(
                div()
                    .debug_selector(move || format!("routing-account-room-{index}"))
                    .child(text.clone()),
            );
        }
        if let Some(text) = &row.deadline_text {
            let marker = row.deadline_marker().unwrap_or("⏳");
            let color = if row.deadline_is_grant {
                theme.WARN
            } else {
                theme.composer_secondary()
            };
            facts = facts.child(
                div()
                    .debug_selector(move || format!("routing-account-deadline-{index}"))
                    .text_color(color)
                    .child(format!("{marker} {text}")),
            );
        }
        if let Some(marker) = row.use_or_lose_marker() {
            facts = facts.child(
                div()
                    .debug_selector(move || format!("routing-account-use-or-lose-{index}"))
                    .text_color(theme.WARN)
                    .child(marker),
            );
        }
        let account = row.account.clone();
        let edit_button = IconButton::new(
            format!("routing-account-edit-{index}"),
            "Change capacity multiplier",
        )
        .icon(EDIT_ICON, 11.)
        .tooltip(Tooltip::text(row.detail()))
        .selected(editing)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_routing_multiplier_edit(&account, window, cx);
        }));
        div()
            .debug_selector(move || format!("routing-account-row-{index}"))
            .flex()
            .items_center()
            .gap_1()
            .h(px(20.))
            .min_w_0()
            .overflow_hidden()
            .child(label)
            .child(facts)
            .child(edit_button)
    }

    fn routing_multiplier_editor(
        &self,
        index: usize,
        row: &crate::routing::panel::AccountRow,
        edit: &MultiplierEdit,
        theme: &crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let input_for_set = edit.input.clone();
        let account_for_set = edit.account.clone();
        let account_for_auto = edit.account.clone();
        div()
            .debug_selector(move || format!("routing-account-editor-{index}"))
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .debug_selector(move || {
                                format!("routing-account-multiplier-input-{index}")
                            })
                            .flex_1()
                            .min_w_0()
                            .child(edit.input.clone()),
                    )
                    .child(
                        Button::new(format!("routing-account-set-{index}"), "Set")
                            .button_style(ButtonStyle::Subtle)
                            .debug_selector(format!("routing-account-set-{index}"))
                            .disabled(edit.submitting)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let value = input_for_set.read(cx).text_owned();
                                this.submit_routing_multiplier_text(&account_for_set, &value, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("routing-account-auto-{index}"), "Auto")
                            .button_style(ButtonStyle::Subtle)
                            .debug_selector(format!("routing-account-auto-{index}"))
                            .disabled(edit.submitting)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch_routing_multiplier(&account_for_auto, None, cx);
                            })),
                    ),
            )
            .children(edit.error.clone().map(|error| {
                div()
                    .debug_selector(move || format!("routing-account-error-{index}"))
                    .text_size(px(10.))
                    .text_color(theme.ERROR)
                    .whitespace_normal()
                    .child(error)
            }))
            .child(
                div()
                    .debug_selector(move || format!("routing-account-scale-{index}"))
                    .text_size(px(10.))
                    .text_color(theme.TEXT_DIM)
                    .whitespace_normal()
                    .child(
                        row.scale_detail
                            .clone()
                            .unwrap_or_else(|| "scale unknown".into()),
                    ),
            )
    }

    fn routing_manage_button(&self, cx: &mut Context<Self>) -> IconButton {
        let session = self.session_id.clone();
        icon_action(
            "routing-panel-manage",
            "Manage local accounts",
            ACCOUNT_ICON,
            false,
        )
        .children(crate::fixture_control_targets::marker(
            || "routing-panel-manage".into(),
            move || Some(session.clone()),
        ))
        .on_click(cx.listener(|this, _, window, cx| {
            cx.stop_propagation();
            this.close_routing_panel(window, cx);
            window.dispatch_action(
                Box::new(crate::ui_actions::OpenAccounts {
                    source: cx.entity_id(),
                    login_command: None,
                }),
                cx,
            );
        }))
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
        let unavailable = view.limit.is_some_and(|limit| {
            limit.window.is_none()
                && limit.used_percent.is_none()
                && limit.threshold_percent.is_none()
        });
        let submitting = view.submitting;
        let mut children = Vec::new();
        let routing_view = self
            .session_routing_view
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .or(self.routing_view.as_ref());
        let gate_facts = gate.facts(self.input.read(cx).model_routes(), routing_view);
        let mut facts: Vec<_> = gate_facts
            .rows
            .iter()
            .map(|(key, value)| serde_json::json!({"key": key, "value": value}))
            .collect();
        facts.extend(
            gate_facts
                .held
                .as_ref()
                .map(|held| serde_json::json!({"key": "Status", "value": held.reason})),
        );
        if let Some(reason) = gate_facts.reason {
            children
                .push(serde_json::json!({"type": "text", "key": "legacy-reason", "text": reason}));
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
        if !gate_facts.others.is_empty() {
            children.push(serde_json::json!({
                "type": "key_value", "key": "unavailable-accounts",
                "rows": gate_facts.others.iter().map(|hold| {
                    serde_json::json!({"key": hold.account, "value": hold.reason})
                }).collect::<Vec<_>>()
            }));
        }
        children.extend(
            gate_facts
                .held
                .iter()
                .chain(&gate_facts.others)
                .filter(|hold| hold.sign_in)
                .map(|hold| {
                    serde_json::json!({
                        "type": "button", "key": format!("routing-gate-sign-in-{}", hold.account),
                        "label": format!("Sign in again · {}", crate::routing::account_name(&hold.account)),
                        "variant": "secondary",
                        "on_press": {"action": "routing.sign_in"}
                    })
                }),
        );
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
        let panel_id = cx.entity_id();
        let window_handle = window.window_handle();
        let gate_id = view.gate_id.to_owned();
        let displayed_revision = view.options_revision;
        let emit: crate::applet_view::Emit = std::rc::Rc::new(move |event, app| {
            let crate::applet_view::ViewEvent::Action { action, .. } = event else {
                return;
            };
            if action.action == "routing.sign_in" {
                app.defer(move |app| {
                    let _ = window_handle.update(app, |_, window, app| {
                        window.dispatch_action(
                            Box::new(crate::ui_actions::OpenAccounts {
                                source: panel_id,
                                login_command: None,
                            }),
                            app,
                        );
                    });
                });
                return;
            }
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
                        .child(div().debug_selector(|| "routing-gate-title".into()).child(
                            if unavailable {
                                "Routing · unavailable"
                            } else {
                                "Routing · limit reached"
                            },
                        ))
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
                        } else if gate.selectable_models().next().is_some() {
                            "Tab choose model · Esc cancel".to_owned()
                        } else {
                            "↑↓ move · Enter choose · Esc cancel".to_owned()
                        })),
                )
                .children(self.render_gate_model_choice(
                    cx.listener(|panel, _, window, cx| {
                        panel.answer_selected_gate_model(window, cx)
                    }),
                    cx,
                ))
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

fn routing_heading(
    selector: &'static str,
    text: &'static str,
    theme: &crate::theme::Palette,
) -> gpui::Div {
    div()
        .debug_selector(move || selector.into())
        .flex_none()
        .text_size(px(11.))
        .text_color(theme.TEXT_DIM)
        .child(text)
}

fn parse_multiplier_input(raw: &str) -> Result<Option<f64>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Enter a multiplier like 20x or auto".into());
    }
    if raw.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    let number = raw
        .strip_suffix('x')
        .or_else(|| raw.strip_suffix('X'))
        .unwrap_or(raw);
    let value: f64 = number
        .parse()
        .map_err(|_| format!("`{raw}` is not a multiplier like 20x or auto"))?;
    if !(value.is_finite() && value > 0.0) {
        return Err("Multiplier must be a positive number".into());
    }
    Ok(Some(value))
}

fn routing_tone_color(
    tone: crate::routing::rows::Tone,
    theme: &crate::theme::Palette,
) -> gpui::Rgba {
    match tone {
        crate::routing::rows::Tone::Accent => theme.ACCENT,
        crate::routing::rows::Tone::Warn => theme.WARN,
        crate::routing::rows::Tone::Error => theme.ERROR,
    }
}

fn routing_window_row(
    index: usize,
    row: &crate::routing::rows::BarRow,
    theme: &crate::theme::Palette,
) -> gpui::Div {
    div()
        .debug_selector(move || format!("routing-panel-window-{index}"))
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(11.))
                .text_color(theme.composer_secondary())
                .child(row.label.clone()),
        )
        .children(row.fraction.map(|fraction| {
            div()
                .w(px(56.))
                .max_w(relative(0.28))
                .flex_shrink_0()
                .child(super::meter::usage_bar(
                    format!("routing-panel-window-bar-{index}"),
                    fraction * 100.,
                    routing_tone_color(row.tone, theme),
                    theme,
                ))
        }))
}

fn routing_account_name(icon: Option<&str>, account: &str) -> gpui::Div {
    div()
        .font_weight(FontWeight::MEDIUM)
        .whitespace_normal()
        .child(match icon {
            Some(icon) => format!("{icon} {account}"),
            None => account.to_owned(),
        })
}

fn routing_fact(
    selector: &'static str,
    title: &'static str,
    theme: &crate::theme::Palette,
    body: gpui::Div,
) -> gpui::Div {
    div()
        .flex()
        .gap_2()
        .items_start()
        .child(
            routing_heading(selector, title, theme)
                .w(px(44.))
                .pt(px(1.)),
        )
        .child(body.min_w_0().flex_1().flex().flex_col().gap(px(2.)))
}

fn routing_now_block(
    panel: &crate::routing::panel::RoutingPanel,
    pinned: bool,
    theme: &crate::theme::Palette,
) -> gpui::AnyElement {
    let now = panel.now();
    routing_fact(
        "routing-panel-now-heading",
        if pinned { "Last" } else { "Now" },
        theme,
        div()
            .child(routing_account_name(now.icon.as_deref(), &now.account))
            .children((!pinned).then(|| {
                detail(now.reason.clone()).debug_selector(|| "routing-panel-now-reason".into())
            }))
            .children(
                now.windows
                    .iter()
                    .enumerate()
                    .map(|(index, row)| routing_window_row(index, row, theme)),
            ),
    )
    .debug_selector(|| "routing-panel-now".into())
    .into_any_element()
}

fn routing_next_block(
    panel: &crate::routing::panel::RoutingPanel,
    theme: &crate::theme::Palette,
) -> gpui::AnyElement {
    let (account, trigger) = match panel.next() {
        Some(next) => (
            Some(
                routing_account_name(next.icon.as_deref(), &next.account)
                    .debug_selector(|| "routing-panel-next-account".into()),
            ),
            next.trigger.as_str(),
        ),
        None if !panel.auto => (None, "No automatic switch."),
        None => (None, "No fallback account. The turn can stop at the limit."),
    };
    routing_fact(
        "routing-panel-next-heading",
        "Next",
        theme,
        div().children(account).child(
            detail(trigger.to_owned()).debug_selector(|| "routing-panel-next-trigger".into()),
        ),
    )
    .debug_selector(|| "routing-panel-next".into())
    .into_any_element()
}

/// The daemon's answer to an `/acct` command, in its own monospace table.
fn routing_reply_block(
    rows: Vec<crate::routing::popover::Row>,
    theme: &crate::theme::Palette,
) -> Vec<gpui::AnyElement> {
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            div()
                .debug_selector(move || format!("routing-panel-reply-{index}"))
                .min_w_0()
                .line_height(px(16.))
                .whitespace_normal()
                .font_family(theme.FONT_MONO)
                .text_size(px(11.))
                .text_color(match row.tone {
                    Tone::Plain => theme.TEXT_DIM,
                    Tone::Warn => theme.WARN,
                })
                .child(row.text)
                .into_any_element()
        })
        .collect()
}

#[derive(Default)]
pub(super) struct RoutePinState {
    attachment_id: Option<u64>,
    view: Option<Result<RoutePinView, String>>,
    target: Option<ModelRouteInfo>,
    requested: Option<ModelPinChoice>,
    server_scope: bool,
    show_account_controls: bool,
    submitting: Option<u64>,
    error: Option<String>,
    expiry: Option<Task<()>>,
}

impl RoutePinState {
    fn view(&self) -> Option<&RoutePinView> {
        self.view.as_ref()?.as_ref().ok()
    }
}

impl Panel {
    pub(super) fn supports_route_pins(&self) -> bool {
        self.route_pin.attachment_id.is_some()
    }

    pub(super) fn has_effective_route_pin(&self) -> bool {
        self.route_pin
            .view()
            .is_some_and(|view| view.effective.is_some())
    }

    pub(crate) fn set_route_pin_attachment(
        &mut self,
        attachment_id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let changed = self.route_pin.attachment_id != attachment_id;
        if self.route_pin.attachment_id.is_some() && changed {
            self.reset_route_pins();
            self.session_routing_view = None;
        }
        self.route_pin.attachment_id = attachment_id;
        if changed {
            cx.notify();
        }
    }

    pub(super) fn reset_route_pins(&mut self) {
        self.route_pin = RoutePinState::default();
        if matches!(self.picker_search, Some((PickerKind::RoutePin, _))) {
            self.picker_search = None;
            self.routing_popover.get_or_insert_default();
            self.focus_pending = true;
        }
    }

    pub(super) fn clear_route_pin_draft(&mut self) {
        self.route_pin.target = None;
        self.route_pin.requested = None;
        self.route_pin.server_scope = false;
        self.route_pin.error = None;
    }

    pub(crate) fn set_route_pins(
        &mut self,
        result: Result<RoutePinView, String>,
        cx: &mut Context<Self>,
    ) {
        if let Ok(next) = &result {
            self.set_route_pin_attachment(Some(next.attachment_id), cx);
        }
        self.route_pin.expiry = result.as_ref().ok().and_then(|view| {
            let deadline = [&view.effective, &view.server]
                .into_iter()
                .flatten()
                .filter_map(|pin| pin.expires_at)
                .min()?;
            let now = u64::try_from(chrono::Utc::now().timestamp()).ok()?;
            let delay = Duration::from_secs(deadline.saturating_sub(now).clamp(1, 86_400));
            Some(cx.spawn(async move |panel, cx| {
                cx.background_executor().timer(delay).await;
                let _ = panel.update(cx, |panel, _| panel.refresh_route_pin_view());
            }))
        });
        if let Some(request) = self.route_pin.requested.take()
            && let Ok(view) = &result
        {
            match resolve_choice(view, &request) {
                Ok(route) => self.route_pin.target = Some(route.clone()),
                Err(error) => self.route_pin.error = Some(error),
            }
        }
        self.route_pin.view = Some(result);
        cx.notify();
    }

    pub(crate) fn route_pin_settled(
        &mut self,
        attachment_id: u64,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if self.route_pin.submitting == Some(attachment_id) {
            self.route_pin.submitting = None;
            match result {
                Ok(()) => self.clear_route_pin_draft(),
                Err(error) => self.route_pin.error = Some(error),
            }
            cx.notify();
        }
    }

    pub(super) fn refresh_route_pin_view(&self) {
        if !self.is_pending_session() {
            self.bridge.send(Command::RefreshSessionRoutingView {
                session_id: self.session_id.clone(),
            });
        }
    }

    fn choose_route_pin(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.route_pin.view()
            && let Ok(routes) = &view.routes
            && !routes.is_empty()
        {
            self.open_route_pin_search(view.attachment_id, routes.clone(), cx);
        }
    }

    pub(super) fn stage_model_route_pin(
        &mut self,
        choice: ModelPinChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_pending_session() {
            return;
        }
        self.open_routing_panel(cx);
        self.route_pin.view = None;
        self.route_pin.requested = Some(choice);
        self.composer_popover_trigger = Some(self.routing_trigger_focus.clone());
        window.focus(&self.routing_popover_focus, cx);
    }

    pub(super) fn select_route_pin(
        &mut self,
        attachment_id: u64,
        route: ModelRouteInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .route_pin
            .view()
            .is_some_and(|view| view.attachment_id == attachment_id)
        {
            return;
        }
        self.picker_search = None;
        self.routing_popover = Some(Default::default());
        self.route_pin.target = Some(route);
        self.route_pin.error = None;
        self.composer_popover_trigger = Some(self.routing_trigger_focus.clone());
        window.focus(&self.routing_popover_focus, cx);
        cx.notify();
    }

    pub(super) fn send_route_pin(&mut self, action: RoutingIntentAction, cx: &mut Context<Self>) {
        let Some(attachment_id) = self.route_pin.attachment_id else {
            self.routing_intent_reply(
                Err("Connect to a runtime that supports exact route pins first.".into()),
                cx,
            );
            return;
        };
        if self.route_pin.submitting.is_none() {
            self.route_pin.submitting = Some(attachment_id);
            self.route_pin.error = None;
            self.bridge.send(Command::UpdateRoutePin {
                session_id: self.session_id.clone(),
                attachment_id,
                action,
            });
            cx.notify();
        }
    }

    fn pin_selected_route(
        &mut self,
        seconds: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ModelRouteInfo {
            model,
            provider,
            api_method,
            account: Some(account),
            ..
        }) = &self.route_pin.target
        else {
            return;
        };
        let (model, provider, api_method, account) = (
            model.clone(),
            provider.clone(),
            api_method.clone(),
            account.clone(),
        );
        let action = if self.route_pin.server_scope {
            let Some(duration_secs) = seconds else { return };
            RoutingIntentAction::PinRouteForServer {
                model,
                provider,
                api_method,
                account,
                duration_secs,
            }
        } else {
            RoutingIntentAction::PinRoute {
                model,
                provider,
                api_method,
                account,
                duration_secs: seconds,
            }
        };
        window.focus(&self.routing_popover_focus, cx);
        self.send_route_pin(action, cx);
    }

    pub(super) fn render_route_pins(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(view) = self.route_pin.view() else {
            let message = match &self.route_pin.view {
                Some(Err(reason)) => reason.as_str(),
                _ if self.is_pending_session() => "Start a session to pin a model and account.",
                _ => "Waiting for this session’s route pins…",
            };
            return detail(message.to_owned())
                .debug_selector(|| "route-pin-unavailable".into())
                .into_any_element();
        };
        let busy = self.route_pin.submitting.is_some();
        let show_server = self.route_pin.server_scope;
        let effective = view.effective.as_ref();
        let server = view.server.as_ref();
        let choices = view
            .routes
            .as_ref()
            .ok()
            .is_some_and(|routes| !routes.is_empty());
        let mut controls = div()
            .flex()
            .flex_col()
            .gap_1()
            .debug_selector(|| "route-pin-controls".into());
        let edit = |hint| {
            icon_action("route-pin-choose", hint, EDIT_ICON, busy)
                .on_click(cx.listener(|panel, _, _, cx| panel.choose_route_pin(cx)))
        };
        let unpin = |scope| {
            let (id, hint, action) = match scope {
                RoutingRoutePinScope::Session => (
                    "route-pin-unpin-session",
                    "Unpin this session",
                    RoutingIntentAction::UnpinRoute,
                ),
                RoutingRoutePinScope::Server => (
                    "route-pin-unpin-server",
                    "Clear the server-wide pin (requires host authorization)",
                    RoutingIntentAction::UnpinRouteForServer,
                ),
            };
            icon_action(id, hint, CLOSE_ICON, busy).on_click(cx.listener(
                move |panel, _, window, cx| {
                    window.focus(&panel.routing_popover_focus, cx);
                    panel.send_route_pin(action.clone(), cx);
                },
            ))
        };
        if let Some(target) = &self.route_pin.target {
            controls = controls
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_1()
                        .child(
                            route_identity(&target.model, &route_account_display(target)).flex_1(),
                        )
                        .child(edit("Choose a different model and account"))
                        .child(
                            icon_action("route-pin-cancel", "Cancel pin setup", CLOSE_ICON, busy)
                                .on_click(cx.listener(|panel, _, window, cx| {
                                    panel.clear_route_pin_draft();
                                    window.focus(&panel.routing_popover_focus, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            action_button(
                                "route-pin-scope",
                                if show_server {
                                    "Server-wide"
                                } else {
                                    "This session"
                                },
                                busy,
                            )
                            .selected(show_server)
                            .tooltip(Tooltip::text(if show_server {
                                "Change pin scope to this session"
                            } else {
                                "Change pin scope to server-wide (requires host authorization)"
                            }))
                            .on_click(cx.listener(
                                |panel, _, _, cx| {
                                    panel.route_pin.server_scope = !panel.route_pin.server_scope;
                                    cx.notify();
                                },
                            )),
                        )
                        .children((!show_server).then(|| {
                            action_button("route-pin-session", "Pin", busy)
                                .tooltip(Tooltip::text("Pin this session until unpinned"))
                                .on_click(cx.listener(|panel, _, window, cx| {
                                    panel.pin_selected_route(None, window, cx)
                                }))
                        }))
                        .child(
                            action_button("route-pin-hour", "Pin 1h", busy)
                                .tooltip(Tooltip::text(if show_server {
                                    "Pin server-wide for 1 hour"
                                } else {
                                    "Pin this session for 1 hour"
                                }))
                                .on_click(cx.listener(|panel, _, window, cx| {
                                    panel.pin_selected_route(Some(3_600), window, cx)
                                })),
                        )
                        .child(
                            action_button("route-pin-four-hours", "Pin 4h", busy)
                                .tooltip(Tooltip::text(if show_server {
                                    "Pin server-wide for 4 hours"
                                } else {
                                    "Pin this session for 4 hours"
                                }))
                                .on_click(cx.listener(|panel, _, window, cx| {
                                    panel.pin_selected_route(Some(14_400), window, cx)
                                })),
                        ),
                )
                .child(detail(if show_server {
                    "Default for unpinned sessions. Host authorization required."
                } else {
                    "No fallback if the pin is unavailable or at its limit."
                }));
        } else if let Some(pin) = effective {
            controls = controls.child(
                div()
                    .flex()
                    .items_start()
                    .gap_1()
                    .child(pin_status("route-pin-effective", pin, view).flex_1())
                    .children(choices.then(|| edit("Choose a model and account to pin")))
                    .child(unpin(pin.scope)),
            );
            if let Some(pin) = server.filter(|pin| Some(*pin) != effective) {
                controls = controls.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_1()
                        .child(pin_status("route-pin-server-default", pin, view).flex_1())
                        .child(unpin(pin.scope)),
                );
            }
            controls = controls.child(detail(
                "No fallback if the pin is unavailable or at its limit.",
            ));
        } else if choices {
            controls = controls.child(
                action_button("route-pin-choose", "Pin model & account", busy)
                    .self_start()
                    .icon(PIN_ICON)
                    .on_click(cx.listener(|panel, _, _, cx| panel.choose_route_pin(cx))),
            );
        } else {
            let message = view.routes.as_ref().err().map_or(
                "No exact model and account routes on this host.",
                String::as_str,
            );
            controls = controls.child(detail(message.to_owned()));
        }
        if let Some(error) = &self.route_pin.error {
            controls = controls.child(
                detail(error.clone())
                    .text_color(Theme::global().WARN)
                    .debug_selector(|| "route-pin-error".into()),
            );
        }
        controls.into_any_element()
    }
}

fn action_button(id: &'static str, title: &'static str, disabled: bool) -> Button {
    Button::new(id, title)
        .button_style(ButtonStyle::Subtle)
        .disabled(disabled)
        .debug_selector(id)
}

fn icon_action(
    id: &'static str,
    hint: &'static str,
    icon: &'static [u8],
    busy: bool,
) -> IconButton {
    IconButton::new(id, hint)
        .icon(icon, 13.)
        .tooltip(Tooltip::text(hint))
        .disabled(busy)
        .flex_none()
}

fn route_identity(model: &str, account: &str) -> gpui::Div {
    div()
        .min_w_0()
        .whitespace_normal()
        .font_weight(FontWeight::MEDIUM)
        .child(format!("{model} · {account}"))
}

fn detail(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(Theme::global().composer_secondary())
        .whitespace_normal()
        .child(text.into())
}

fn account_label(account: &str) -> &str {
    account.split_once(':').map_or(account, |(_, label)| label)
}

fn route_account_display(route: &ModelRouteInfo) -> String {
    crate::input::model_menu::route_account_name(&route.api_method, &route.detail)
        .or_else(|| {
            route
                .account
                .as_deref()
                .map(|account| account_label(account).to_owned())
        })
        .unwrap_or_default()
}

fn pin_status(id: &'static str, pin: &RoutingRoutePin, view: &RoutePinView) -> gpui::Div {
    let scope = match pin.scope {
        RoutingRoutePinScope::Session => "Session pin",
        RoutingRoutePinScope::Server => "Server-wide pin",
    };
    let expiry = pin
        .expires_at
        .and_then(|seconds| i64::try_from(seconds).ok())
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .map(|at| {
            format!(
                "until {}",
                at.with_timezone(&chrono::Local).format("%b %-d, %-I:%M %p")
            )
        })
        .unwrap_or_else(|| "until unpinned".into());
    let account = view
        .routes
        .as_ref()
        .ok()
        .and_then(|routes| {
            routes.iter().find(|route| {
                route.api_method == pin.api_method
                    && route.account.as_deref() == Some(pin.account.as_str())
            })
        })
        .map(route_account_display)
        .unwrap_or_else(|| account_label(&pin.account).to_owned());
    div()
        .debug_selector(move || id.into())
        .min_w_0()
        .child(route_identity(&pin.model, &account))
        .child(detail(format!("{scope} · {expiry}")))
}

fn resolve_choice<'a>(
    view: &'a RoutePinView,
    choice: &ModelPinChoice,
) -> Result<&'a ModelRouteInfo, String> {
    let mut routes = view
        .routes
        .as_ref()
        .map_err(Clone::clone)?
        .iter()
        .filter(|route| {
            route.model == choice.model
                && route.provider == choice.provider
                && route.api_method == choice.api_method
                && choice
                    .account
                    .as_ref()
                    .is_none_or(|account| route.account.as_ref() == Some(account))
        });
    let Some(route) = routes.next() else {
        return Err("The server did not report an exact account for this model route. Choose a named account.".into());
    };
    if routes.any(|other| other.account != route.account) {
        return Err("This model route has more than one account. Choose a named account.".into());
    }
    Ok(route)
}

#[cfg(test)]
#[path = "panel_routing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "panel_routing_popover_tests.rs"]
mod popover_tests;
