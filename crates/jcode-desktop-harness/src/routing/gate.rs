//! The spending-limit gate card: the shared state machine plus the answer in flight.

use jcode_session_types::routing::{
    RoutingGateChoice, RoutingGateLimit, RoutingGateModelChoice, RoutingGateOption, RoutingGateWait,
};
use jcode_session_types::routing_gate::{GateKey, GateOutcome, RoutingGateModel};

/// A complete daemon snapshot for an open gate.
pub struct GateSnapshot {
    pub reason: String,
    pub options: Vec<RoutingGateOption>,
    pub limit: Option<RoutingGateLimit>,
    pub wait: Option<RoutingGateWait>,
}

fn split_model_choices(
    mut options: Vec<RoutingGateOption>,
) -> (
    Vec<RoutingGateOption>,
    Vec<(String, RoutingGateModelChoice)>,
) {
    let mut choices = Vec::new();
    options.retain_mut(|option| match option {
        RoutingGateOption::Switch {
            account,
            target: Some(target),
            ..
        } if !target.model_choices.is_empty() => {
            choices.extend(
                target
                    .model_choices
                    .drain(..)
                    .map(|model| (account.clone(), model)),
            );
            false
        }
        _ => true,
    });
    (options, choices)
}

/// An open gate: the shared state machine plus the answer in flight.
#[derive(Debug, Clone)]
pub struct GateCard {
    model: RoutingGateModel,
    model_choices: Vec<(String, RoutingGateModelChoice)>,
    /// Attempt number of the answer sent and not yet settled.
    pub attempt: Option<u64>,
    pending_wait: bool,
    delivered: bool,
    wait_requested: bool,
    confirmed_wait: Option<RoutingGateWait>,
    limit: Option<RoutingGateLimit>,
    options_revision: u64,
    /// Why the last answer failed, shown on the card.
    error: Option<String>,
}

/// A read-only snapshot of an open gate for rendering.
pub struct GateView<'a> {
    pub gate_id: &'a str,
    pub reason: &'a str,
    /// Display text of each answer row, the cancel row last.
    pub rows: Vec<String>,
    /// The focused row.
    pub cursor: usize,
    /// An answer is in flight, so the card accepts no input.
    pub submitting: bool,
    pub delivered: bool,
    /// A Wait answer was delivered, but the daemon has not confirmed waiting.
    pub wait_requested: bool,
    pub confirmed_wait: Option<RoutingGateWait>,
    pub limit: Option<&'a RoutingGateLimit>,
    /// Changes only when the daemon changes the offered options.
    pub options_revision: u64,
    pub error: Option<&'a str>,
}

impl GateCard {
    pub fn new(gate_id: String, snapshot: GateSnapshot) -> Self {
        let (options, model_choices) = split_model_choices(snapshot.options);
        Self {
            model: RoutingGateModel::new(gate_id, snapshot.reason, options),
            model_choices,
            attempt: None,
            pending_wait: false,
            delivered: false,
            wait_requested: false,
            confirmed_wait: snapshot.wait,
            limit: snapshot.limit,
            options_revision: 0,
            error: None,
        }
    }

    pub fn has_model_choices(&self) -> bool {
        !self.model_choices.is_empty()
    }

    pub fn selectable_models(&self) -> impl Iterator<Item = (&str, &RoutingGateModelChoice)> {
        self.model_choices
            .iter()
            .map(|(account, choice)| (account.as_str(), choice))
    }

    pub fn selected_model(&self, route_id: usize) -> Option<(&str, &RoutingGateModelChoice)> {
        self.selectable_models()
            .find(|(_, choice)| choice.route_id == route_id)
    }

    pub fn choose_model(&self, route_id: usize, revision: u64) -> Option<RoutingGateChoice> {
        (!self.submitting()
            && revision == self.options_revision
            && self.selected_model(route_id).is_some())
        .then_some(RoutingGateChoice::SwitchModel { route_id })
    }

    /// What the card shows right now.
    pub fn view(&self) -> GateView<'_> {
        GateView {
            gate_id: &self.model.gate_id,
            reason: &self.model.reason,
            rows: self
                .model
                .options
                .iter()
                .map(|option| match option {
                    RoutingGateOption::Switch {
                        account,
                        target: Some(target),
                        ..
                    }
                    | RoutingGateOption::CompactSwitch {
                        account,
                        target: Some(target),
                        ..
                    } => {
                        let action = if matches!(option, RoutingGateOption::CompactSwitch { .. }) {
                            "Compact, then switch to"
                        } else {
                            "Switch to"
                        };
                        format!(
                            "{action} {account} · Model: {} · Provider: {}{}",
                            target.model,
                            target.provider,
                            if target.paid { " · Paid" } else { "" }
                        )
                    }
                    _ => jcode_session_types::routing_gate::option_text(option),
                })
                .chain(std::iter::once("Cancel".to_owned()))
                .collect(),
            cursor: self.model.cursor,
            submitting: self.submitting(),
            delivered: self.delivered,
            wait_requested: self.wait_requested,
            confirmed_wait: self.confirmed_wait,
            limit: self.limit.as_ref(),
            options_revision: self.options_revision,
            error: self.error.as_deref(),
        }
    }

    fn submitting(&self) -> bool {
        self.attempt.is_some()
    }

    pub fn press(&mut self, key: GateKey) -> Option<RoutingGateChoice> {
        if self.submitting() {
            return None;
        }
        match self.model.press(key) {
            GateOutcome::Pending => None,
            GateOutcome::Done(choice) => Some(choice),
        }
    }

    /// A click on `row` answers it, and also moves the focus there.
    pub fn choose_row(&mut self, row: usize, revision: u64) -> Option<RoutingGateChoice> {
        if revision != self.options_revision {
            self.error = Some("Options changed. Choose again.".into());
            return None;
        }
        if self.submitting() || row >= self.model.row_count() {
            return None;
        }
        self.model.cursor = row;
        Some(self.model.choice_at(row))
    }

    pub fn mark_submitting(&mut self, attempt: u64, choice: &RoutingGateChoice) {
        self.attempt = Some(attempt);
        self.pending_wait = matches!(choice, RoutingGateChoice::Wait);
        self.delivered = false;
        self.error = None;
    }

    /// Refresh a same-gate snapshot without discarding an in-flight answer.
    pub fn refresh(&mut self, snapshot: GateSnapshot) {
        let (options, model_choices) = split_model_choices(snapshot.options);
        if self.model.options != options || self.model_choices != model_choices {
            self.options_revision = self.options_revision.wrapping_add(1);
        }
        self.model_choices = model_choices;
        let previous = self.model.choice_at(self.model.cursor);
        let mut updated =
            RoutingGateModel::new(self.model.gate_id.clone(), snapshot.reason, options);
        if let Some(row) = (0..updated.row_count()).find(|&row| updated.choice_at(row) == previous)
        {
            updated.cursor = row;
        }
        self.model = updated;
        self.limit = snapshot.limit;
        if let Some(wait) = snapshot.wait {
            self.confirmed_wait = Some(wait);
        }
    }

    /// A successful delivery is not confirmation that the daemon applied it.
    pub fn settle(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) if std::mem::take(&mut self.pending_wait) => {
                self.attempt = None;
                self.wait_requested = true;
            }
            Ok(()) if self.attempt.is_some() => self.delivered = true,
            Ok(()) => {}
            Err(error) => {
                self.attempt = None;
                self.pending_wait = false;
                self.delivered = false;
                self.error = Some(error);
            }
        }
    }
}

#[cfg(test)]
mod tests;
