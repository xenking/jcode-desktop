//! The spending-limit gate card: the shared state machine plus the answer in flight.

use jcode_sdk::ModelRouteInfo;
use jcode_session_types::routing::{
    RoutingGateChoice, RoutingGateLimit, RoutingGateModelChoice, RoutingGateOption,
    RoutingGateWait, RoutingView,
};
use jcode_session_types::routing_gate::{GateKey, GateOutcome, RoutingGateModel, reset_clock};

/// Why an account cannot serve now, from the model catalog and the routing
/// view Desktop already holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountHold {
    /// `provider:label`.
    pub account: String,
    pub reason: String,
    /// The saved login needs signing in again.
    pub sign_in: bool,
}

/// Shown when no data says why.
pub const UNAVAILABLE: &str = "Unavailable";

/// A window this full explains a hold by itself; usage bars turn red here too.
const FULL_WINDOW_PERCENT: f64 = 90.0;

/// Why `account` cannot serve: a login to renew, a full window, or the
/// runtime error that cooled it down, in that order.
pub fn account_hold(
    account: &str,
    routes: &[ModelRouteInfo],
    view: Option<&RoutingView>,
) -> AccountHold {
    let statuses: Vec<&str> = routes
        .iter()
        .filter(|route| !route.available && route.account.as_deref() == Some(account))
        .flat_map(|route| route.detail.split(" · "))
        .collect();
    let sign_in = statuses.iter().any(|status| status.contains("run /login"));
    let reason = if sign_in {
        "sign in again".to_owned()
    } else if let Some(window) = full_window(account, view) {
        window
    } else if let Some(error) = statuses
        .iter()
        .find(|status| status.contains("(runtime-error"))
    {
        let error: String = error
            .lines()
            .next()
            .unwrap_or(error)
            .chars()
            .take(120)
            .collect();
        format!("unavailable: {error}")
    } else {
        UNAVAILABLE.to_owned()
    };
    AccountHold {
        account: account.to_owned(),
        reason,
        sign_in,
    }
}

/// Accounts the catalog names only on unavailable routes, each with why.
pub fn unavailable_accounts(routes: &[ModelRouteInfo]) -> Vec<AccountHold> {
    let mut accounts: Vec<&str> = Vec::new();
    for account in routes.iter().filter_map(|route| route.account.as_deref()) {
        if !accounts.contains(&account) {
            accounts.push(account);
        }
    }
    accounts
        .into_iter()
        .filter(|account| {
            !routes
                .iter()
                .any(|route| route.available && route.account.as_deref() == Some(*account))
        })
        .map(|account| account_hold(account, routes, None))
        .collect()
}

/// The fullest window of `account` when it is nearly spent: `5h at 99%, resets 23:10`.
fn full_window(account: &str, view: Option<&RoutingView>) -> Option<String> {
    let windows = &view?.accounts.iter().find(|row| row.id == account)?.windows;
    let (window, percent) = windows
        .iter()
        .filter_map(|window| {
            let percent = match (window.unit.as_str(), window.limit) {
                ("percent", _) => window.used,
                (_, Some(limit)) if limit > 0.0 => window.used / limit * 100.0,
                _ => return None,
            };
            Some((window, percent))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .filter(|(_, percent)| *percent >= FULL_WINDOW_PERCENT)?;
    let name = match &window.model_class {
        Some(class) => format!("{class} {}", window.window),
        None => window.window.clone(),
    };
    Some(match window.resets_at {
        Some(at) => format!("{name} at {percent:.0}%, resets {}", reset_clock(at)),
        None => format!("{name} at {percent:.0}%"),
    })
}

/// What the card says about the held account and the accounts it cannot offer.
#[derive(Debug, Clone, PartialEq)]
pub struct GateFacts<'a> {
    /// Rows about the held account. Rows without data are left out.
    pub rows: Vec<(&'static str, String)>,
    /// Why the held account stopped, when its meter says nothing.
    pub held: Option<AccountHold>,
    /// The daemon's reason, only when it is about the held account or no
    /// account is held.
    pub reason: Option<&'a str>,
    /// Routing accounts the gate does not offer, each with why.
    pub others: Vec<AccountHold>,
}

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

    pub fn selectable_models(&self) -> impl Iterator<Item = (&str, &RoutingGateModelChoice)> {
        self.model_choices
            .iter()
            .map(|(account, choice)| (account.as_str(), choice))
    }

    pub fn choose_model(&self, route_id: usize, revision: u64) -> Option<RoutingGateChoice> {
        (!self.submitting()
            && revision == self.options_revision
            && self
                .selectable_models()
                .any(|(_, choice)| choice.route_id == route_id))
        .then_some(RoutingGateChoice::SwitchModel { route_id })
    }

    /// The card's facts, all about one account, and why every other routing
    /// account is not offered.
    pub fn facts<'a>(
        &'a self,
        routes: &[ModelRouteInfo],
        view: Option<&RoutingView>,
    ) -> GateFacts<'a> {
        let reason = self.model.reason.as_str();
        let limit = self.limit.as_ref();
        let offered: Vec<&str> = self
            .model
            .options
            .iter()
            .filter_map(|option| match option {
                RoutingGateOption::Switch { account, .. }
                | RoutingGateOption::CompactSwitch { account, .. } => Some(account.as_str()),
                _ => None,
            })
            .chain(
                self.model_choices
                    .iter()
                    .map(|(account, _)| account.as_str()),
            )
            .collect();
        let others = view
            .map(|view| view.accounts.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|row| row.id.as_str())
            .filter(|id| !offered.contains(id) && limit.is_none_or(|limit| limit.account != *id))
            .map(|id| account_hold(id, routes, view))
            .collect();
        let Some(limit) = limit else {
            return GateFacts {
                rows: Vec::new(),
                held: None,
                reason: Some(reason),
                others,
            };
        };
        let mut rows = vec![
            ("Account", limit.account.clone()),
            ("Model", limit.model.clone()),
            ("Provider", limit.provider.clone()),
        ];
        rows.extend(limit.window.clone().map(|window| ("Window", window)));
        rows.extend(limit.used_percent.map(|used| ("Usage", format!("{used}%"))));
        rows.extend(
            limit
                .threshold_percent
                .map(|threshold| ("Threshold", format!("{threshold}%"))),
        );
        let metered = rows.len() > 3;
        let held = (!metered)
            .then(|| account_hold(&limit.account, routes, view))
            .filter(|hold| hold.reason != UNAVAILABLE);
        GateFacts {
            reason: (!metered && held.is_none() && reason.contains(limit.account.as_str()))
                .then_some(reason),
            rows,
            held,
            others,
        }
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
