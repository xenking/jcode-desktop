//! A model switch the daemon holds until a provider request boundary.
//!
//! The in-flight request keeps its model. The queued target is cancellable
//! until the server applies it, and the transcript records that outcome.
use super::*;
use jcode_sdk::api::ModelSwitchState;

/// The model name without the route that carries it, e.g.
/// `openai-oauth@openai-otter:gpt-6.2-astra` is `gpt-6.2-astra`. The account
/// already shows on the model chip.
fn model_name(route: &str) -> &str {
    match route.split_once('@') {
        Some((_, account_and_model)) => account_and_model
            .rsplit_once(':')
            .map_or(account_and_model, |(_, model)| model),
        None => route,
    }
}

/// The account a route names, e.g. `openai-otter` for
/// `openai-oauth@openai-otter:gpt-6.2-astra`. A plain model id names none.
fn route_account(route: &str) -> Option<&str> {
    let (_, account_and_model) = route.split_once('@')?;
    let (account, _) = account_and_model.rsplit_once(':')?;
    (!account.is_empty()).then_some(account)
}

impl Panel {
    /// Remember that the person chose this route's account, so the move to it
    /// is not announced a second time.
    fn note_explicit_account(&mut self, route: &str) {
        if let Some(account) = route_account(route) {
            self.explicit_account = Some(account.to_owned());
        }
    }

    /// One short rule in the transcript for a model switch, the way a
    /// compaction is one. A switch the daemon is still holding is the running
    /// row, and its answer replaces that row, so one switch is one line.
    pub(crate) fn show_model_switch(&mut self, label: String, waiting: bool) {
        let row = if waiting {
            compaction::CompactionRow::running(label)
        } else {
            compaction::CompactionRow::complete(label)
        };
        let waiting_row = self.items.iter_mut().rev().find_map(|item| match item {
            Item::ModelSwitch(existing) if existing.state.is_running() => Some(existing),
            _ => None,
        });
        match waiting_row {
            Some(existing) => *existing = row,
            None => self.items.push(Item::ModelSwitch(row)),
        }
    }

    /// The person asked for `model`. Shown at once, before the daemon answers.
    pub(crate) fn request_model_switch(&mut self, model: &str) {
        self.note_explicit_account(model);
        self.show_model_switch(format!("switching to {}…", model_name(model)), true);
    }

    fn drop_waiting_model_switch(&mut self) {
        self.items
            .retain(|item| !matches!(item, Item::ModelSwitch(row) if row.state.is_running()));
    }

    pub(super) fn reconcile_pending_model(&mut self, model: &str) {
        let Some(target) = self.pending_model.as_deref() else {
            return;
        };
        let target_matches = if let Some((method, bare)) = target.rsplit_once(':')
            && let Some(account) = jcode_provider_core::oauth_account_label(method)
        {
            bare == model && self.account_label.as_deref() == Some(account)
        } else {
            target == model
        };
        if target_matches {
            self.pending_model = None;
            self.show_model_switch(format!("switched to {model}"), false);
        }
    }

    pub(super) fn apply_model_switch(
        &mut self,
        state: ModelSwitchState,
        model: Option<&str>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        match state {
            ModelSwitchState::Queued => {
                self.pending_model = model.map(str::to_owned);
                if let Some(model) = model {
                    self.note_explicit_account(model);
                }
                let target = model.map_or("the new model", model_name);
                self.show_model_switch(format!("switch to {target} · next request"), true);
            }
            ModelSwitchState::Applied => {
                if self.pending_model.is_none()
                    && model == self.model.as_deref()
                    && !self.items.iter().any(
                        |item| matches!(item, Item::ModelSwitch(row) if row.state.is_running()),
                    )
                {
                    return;
                }
                self.pending_model = None;
                if let Some(model) = model {
                    self.note_explicit_account(model);
                    // The chip names the model the session runs now.
                    self.model = Some(model.to_owned());
                }
                let target = model
                    .or(self.model.as_deref())
                    .map_or("the new model", model_name)
                    .to_owned();
                self.show_model_switch(format!("switched to {target}"), false);
            }
            ModelSwitchState::Cancelled => {
                let was_pending = self.pending_model.take();
                match model.map(str::to_owned).or(was_pending) {
                    Some(target) => self.show_model_switch(
                        format!("switch to {} cancelled", model_name(&target)),
                        false,
                    ),
                    None => self.drop_waiting_model_switch(),
                }
            }
            ModelSwitchState::Failed => {
                self.pending_model = None;
                self.drop_waiting_model_switch();
                self.items.push(Item::error(format!(
                    "The queued model switch failed: {}",
                    error.unwrap_or("the model was not accepted")
                )));
            }
        }
        cx.notify();
    }

    /// Review fixture for `JCODE_DESKTOP_SCREENSHOT_MODEL_SWITCH`: `queued`
    /// holds a switch behind the request, `switched` lands it after the cache
    /// figures were recorded on the previous model.
    pub(crate) fn apply_model_switch_fixture(&mut self, stage: &str, cx: &mut Context<Self>) {
        let session_id = self.session_id.clone();
        let target = "gpt-6.2-sol";
        let queued = ApiEvent::ModelSwitch {
            session_id: session_id.clone(),
            state: ModelSwitchState::Queued,
            model: Some(target.into()),
            error: None,
        };
        self.apply(&queued, cx);
        if stage != "switched" {
            return;
        }
        self.apply(
            &ApiEvent::ModelInfo {
                session_id: session_id.clone(),
                provider: Some("openai".into()),
                model: Some(target.into()),
                reasoning_effort: self.reasoning_effort.clone(),
                auth_method: None,
                account_label: None,
                account_masked_email: None,
            },
            cx,
        );
        self.apply(
            &ApiEvent::ModelSwitch {
                session_id,
                state: ModelSwitchState::Applied,
                model: Some(target.into()),
                error: None,
            },
            cx,
        );
    }

    /// Withdraw the queued switch. The daemon answers with a cancelled event,
    /// which clears the chip.
    pub(super) fn cancel_pending_model(&mut self, cx: &mut Context<Self>) {
        if self.pending_model.is_none() {
            return;
        }
        self.bridge.send(Command::CancelPendingModel {
            session_id: self.session_id.clone(),
        });
        cx.notify();
    }

    /// The queued target as its own pill next to the model chip.
    pub(super) fn render_pending_model_chip(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let target = self.pending_model.as_deref()?;
        let model = chrome::pretty_model_label(Some(model_name(target)));
        let label = format!("→ {model} · next");
        let account = route_account(target).map_or_else(String::new, |name| format!(" ({name})"));
        let hover =
            format!("Switching to {model}{account} before the next request. Click to cancel.");
        Some(
            chrome::composer_pill("panel-model-pending")
                .relative()
                .children(crate::fixture_control_targets::marker(
                    || "panel-model-pending".into(),
                    || Some(self.session_id.clone()),
                ))
                .flex_shrink(4.)
                .min_w_0()
                .overflow_hidden()
                .child(div().min_w_0().truncate().child(label))
                .tooltip(move |_, cx| cx.new(|_| chrome::EffortTooltip(hover.clone())).into())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_pending_model(cx);
                    cx.stop_propagation();
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Command;

    fn identity(session_id: &str, model: &str) -> ApiEvent {
        ApiEvent::ModelInfo {
            session_id: session_id.into(),
            provider: Some("anthropic".into()),
            model: Some(model.into()),
            reasoning_effort: None,
            auth_method: None,
            account_label: None,
            account_masked_email: None,
        }
    }

    fn switch(state: ModelSwitchState, model: Option<&str>) -> ApiEvent {
        ApiEvent::ModelSwitch {
            session_id: "s".into(),
            state,
            model: model.map(str::to_owned),
            error: None,
        }
    }

    #[test]
    fn a_route_is_shortened_to_its_model_and_names_its_account() {
        let route = "openai-oauth@openai-otter:gpt-6.2-astra";
        assert_eq!(model_name(route), "gpt-6.2-astra");
        assert_eq!(route_account(route), Some("openai-otter"));
        assert_eq!(model_name("gpt-6.2-astra"), "gpt-6.2-astra");
        assert_eq!(route_account("gpt-6.2-astra"), None);
    }

    #[gpui::test]
    fn a_manual_switch_is_one_line_and_does_not_announce_the_account_again(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("s".into(), None, None, bridge, cx));
        let route = "openai-oauth@openai-otter:gpt-6.2-astra";
        let decision = |account: &str| -> ApiEvent {
            serde_json::from_value(serde_json::json!({
                "ev": "routing_decision", "session_id": "s", "account": account,
                "reason": "openai-otter ranks first", "warnings": [], "pending": null,
            }))
            .expect("routing decision event")
        };
        panel.update(cx, |panel, cx| {
            panel.apply(&decision("claude:claude-otter"), cx);
            panel.request_model_switch(route);
            panel.apply(&switch(ModelSwitchState::Queued, Some(route)), cx);
            panel.apply(&switch(ModelSwitchState::Applied, Some(route)), cx);
            panel.apply(&decision("openai:openai-otter"), cx);
            assert_eq!(switch_lines(panel), ["switched to gpt-6.2-astra"]);
            assert!(
                !panel
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::SwarmWorkerNotice(_) | Item::Assistant(_))),
                "the switch is the whole story: {:?}",
                panel.items
            );

            // A later move nobody asked for is still announced.
            panel.apply(&decision("claude:claude-otter"), cx);
            assert!(
                panel
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::SwarmWorkerNotice(_)))
            );
        });
    }

    fn switch_lines(panel: &Panel) -> Vec<String> {
        panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::ModelSwitch(row) => Some(row.label().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn serving_the_queued_model_on_the_selected_account_clears_pending_after_reconnect(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("s".into(), None, None, bridge, cx));
        let model = "claude-opus-5-5";
        let route = "claude-oauth@claude-otter:claude-opus-5-5";
        let account_identity = |label: &str| ApiEvent::ModelInfo {
            session_id: "s".into(),
            provider: Some("anthropic".into()),
            model: Some(model.into()),
            reasoning_effort: None,
            auth_method: Some("oauth".into()),
            account_label: Some(label.into()),
            account_masked_email: None,
        };
        panel.update(cx, |panel, cx| {
            panel.apply(&identity("s", "claude-sonnet-5-5"), cx);
            panel.apply(&switch(ModelSwitchState::Queued, Some(route)), cx);
            panel.apply(&account_identity("claude-other"), cx);
            assert_eq!(panel.pending_model.as_deref(), Some(route));

            panel.apply(&account_identity("claude-otter"), cx);
            assert_eq!(panel.model.as_deref(), Some(model));
            assert_eq!(panel.pending_model, None);
            assert!(panel.render_pending_model_chip(cx).is_none());
            panel.apply(&switch(ModelSwitchState::Applied, Some(model)), cx);
            assert_eq!(switch_lines(panel), ["switched to claude-opus-5-5"]);
        });
    }

    #[gpui::test]
    fn a_queued_switch_leaves_the_running_model_alone_until_it_lands(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("s".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.apply(&identity("s", "claude-opus-5-5"), cx);
            panel.apply(&switch(ModelSwitchState::Queued, Some("gpt-6.2-sol")), cx);
            assert_eq!(panel.model.as_deref(), Some("claude-opus-5-5"));
            assert_eq!(panel.pending_model.as_deref(), Some("gpt-6.2-sol"));
            assert!(
                panel.render_pending_model_chip(cx).is_some(),
                "the target is shown beside the chip"
            );
            assert_eq!(
                switch_lines(panel),
                ["switch to gpt-6.2-sol · next request"],
                "one short line, not a paragraph"
            );
            assert!(
                !panel
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::Assistant(_))),
                "a switch is not an assistant message"
            );

            // The daemon reports the new identity, then that the switch landed.
            panel.apply(&identity("s", "gpt-6.2-sol"), cx);
            panel.apply(&switch(ModelSwitchState::Applied, Some("gpt-6.2-sol")), cx);
            assert_eq!(panel.model.as_deref(), Some("gpt-6.2-sol"));
            assert_eq!(panel.pending_model, None);
            assert!(panel.render_pending_model_chip(cx).is_none());
            assert_eq!(
                switch_lines(panel),
                ["switched to gpt-6.2-sol"],
                "the landed switch replaces the queued line"
            );
        });
    }

    #[gpui::test]
    fn the_switch_line_paints_as_a_rule_in_the_transcript(cx: &mut gpui::TestAppContext) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("s".into(), None, None, bridge, cx));
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.apply(&identity("s", "claude-fable-5-2"), cx);
            panel.request_model_switch("openai-oauth@openai-otter:gpt-6.2-astra");
            panel.apply(
                &switch(
                    ModelSwitchState::Queued,
                    Some("openai-oauth@openai-otter:gpt-6.2-astra"),
                ),
                cx,
            );
        });
        vcx.run_until_parked();
        let queued = vcx
            .debug_bounds("model-switch-divider")
            .expect("the queued switch paints as one divider");
        assert!(
            queued.size.height < gpui::px(40.),
            "a one-line rule, not a paragraph: {queued:?}"
        );
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &switch(
                    ModelSwitchState::Applied,
                    Some("openai-oauth@openai-otter:gpt-6.2-astra"),
                ),
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("model-switch-divider").is_some());
        panel.read_with(vcx, |panel, _| {
            assert_eq!(switch_lines(panel), ["switched to gpt-6.2-astra"]);
        });
    }

    #[gpui::test]
    fn an_applied_switch_renames_the_chip_without_a_separate_identity(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("s".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.model = Some("gpt-6.2-astra".into());
            panel.apply(
                &switch(ModelSwitchState::Queued, Some("claude-opus-5-5")),
                cx,
            );
            panel.apply(
                &switch(ModelSwitchState::Applied, Some("claude-opus-5-5")),
                cx,
            );
            assert_eq!(panel.model.as_deref(), Some("claude-opus-5-5"));
        });
    }

    #[gpui::test]
    fn a_queued_switch_can_be_cancelled(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("s".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.apply(&identity("s", "claude-opus-5-5"), cx);
            panel.cancel_pending_model(cx);
            assert!(commands.try_recv().is_err(), "nothing queued, nothing sent");

            panel.apply(&switch(ModelSwitchState::Queued, Some("gpt-6.2-sol")), cx);
            panel.cancel_pending_model(cx);
            assert!(matches!(
                commands.try_recv(),
                Ok(Command::CancelPendingModel { session_id }) if session_id == panel.session_id
            ));

            panel.apply(
                &switch(ModelSwitchState::Cancelled, Some("gpt-6.2-sol")),
                cx,
            );
            assert_eq!(panel.pending_model, None);
            assert_eq!(panel.model.as_deref(), Some("claude-opus-5-5"));
        });
    }

    #[gpui::test]
    fn the_cache_card_names_the_model_the_session_runs_now(cx: &mut gpui::TestAppContext) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("s".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.apply(&identity("s", "claude-opus-5-5"), cx);
            panel.apply(
                &ApiEvent::RequestUsage {
                    session_id: "s".into(),
                    request_id: "r1".into(),
                    provider: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    input: Some(100),
                    output: Some(10),
                    cache_read_input: Some(900),
                    cache_creation_input: Some(0),
                },
                cx,
            );
            assert_eq!(panel.cache_route_left_behind(), None);

            panel.provider = Some("openai".into());
            panel.apply(&identity("s", "gpt-6.2-sol"), cx);
            assert_eq!(
                panel.cache_route_left_behind().as_deref(),
                Some("anthropic · claude-opus-5-5"),
                "the figures are from the model the session left"
            );
        });
    }
}
