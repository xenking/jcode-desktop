//! The routing panel behind the model chip's account icon: who serves this
//! session and why, what takes over when that account runs out, and the
//! controls that change it. One view model computed here so the UI only lays
//! out what the runtime already reported.

use super::rows::{BarRow, account_windows};
use super::{RoutingChip, account_name, icon_for};
use jcode_session_types::routing::{RoutingAccountView, RoutingView};

/// Who serves the session now.
#[derive(Debug, Clone, PartialEq)]
pub struct Now {
    pub icon: Option<String>,
    /// The name the user gave the account, without its provider prefix.
    pub account: String,
    /// `default`, `moved because …`, `pinned by you`, or the daemon's reason.
    pub reason: String,
    /// The windows that would move the session, drawn like the usage panel.
    pub windows: Vec<BarRow>,
}

/// What takes over when the serving account runs out or fails.
#[derive(Debug, Clone, PartialEq)]
pub struct Next {
    pub icon: Option<String>,
    pub account: String,
    /// When it takes over, in plain words.
    pub trigger: String,
}

/// One account the user can pin the session to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The account id the routing intent carries.
    pub account: String,
    /// `🦊 claude-fox`: icon, then the name the user gave it.
    pub text: String,
}

/// One account row of the routing panel: its name and the compact capacity
/// facts the daemon reported, when a valid policy exists.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountRow {
    pub account: String,
    pub name: String,
    pub icon: Option<String>,
    /// Configured or plan capacity multiplier.
    pub multiplier: Option<f64>,
    /// `20x`, ...
    pub multiplier_text: Option<String>,
    pub room_units: Option<f64>,
    /// `$42.5`, or `?` when the room is unknown.
    pub room_text: Option<String>,
    /// Unix seconds.
    pub deadline: Option<i64>,
    /// `reset` or `grant`.
    pub deadline_kind: Option<String>,
    /// Compact remaining time, e.g. `2h` or `3d 4h`.
    pub deadline_text: Option<String>,
    /// The deadline is an expiring reset grant.
    pub deadline_is_grant: bool,
    pub absorb_units: Option<f64>,
    pub use_or_lose: bool,
    /// `measured`, `derived from <accounts>` or `plan default`.
    pub scale_source: Option<String>,
    /// `scale $20.00/percent · plan default`.
    pub scale_detail: Option<String>,
}

impl AccountRow {
    /// The glyph before the deadline; a grant gets its own mark.
    pub fn deadline_marker(&self) -> Option<&'static str> {
        self.deadline
            .map(|_| if self.deadline_is_grant { "↻" } else { "⏳" })
    }

    /// Clear marker for an account whose room is use-or-lose.
    pub fn use_or_lose_marker(&self) -> Option<&'static str> {
        self.use_or_lose.then_some("🔥")
    }

    /// Hover/detail line naming the account and its scale source.
    pub fn detail(&self) -> String {
        match &self.scale_detail {
            Some(scale) => format!("{} · {scale}", self.name),
            None => self.name.clone(),
        }
    }
}

/// `20x`, `1.5x`.
pub fn multiplier_text(value: f64) -> String {
    if !value.is_finite() {
        return "?x".into();
    }
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text}x")
}

/// Compact units (one unit is one API-equivalent USD): `$120`, `$42.5`, `$4.50`.
pub fn room_text(units: f64) -> String {
    if !units.is_finite() {
        return "$?".into();
    }
    if units >= 100.0 {
        format!("${units:.0}")
    } else if units >= 10.0 {
        format!("${units:.1}")
    } else {
        format!("${units:.2}")
    }
}

/// Compact remaining time to a deadline: `2h`, `45m`, `3d 4h`.
pub fn deadline_text(seconds: i64) -> String {
    if seconds <= 0 {
        return "now".into();
    }
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        if hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        }
    } else if hours > 0 {
        if hours < 10 && minutes > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{hours}h")
        }
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        "<1m".into()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutingPanel {
    now: Now,
    next: Option<Next>,
    /// The last routing decision or `/acct` answer, in one sentence.
    why: Option<String>,
    warnings: Vec<String>,
    /// Whether Jcode may move the session between accounts by itself.
    pub auto: bool,
    /// Every account in auto-switch order, for the pin pills.
    accounts: Vec<Choice>,
    /// Every account row in auto-switch order, with compact capacity facts.
    account_rows: Vec<AccountRow>,
}

impl RoutingPanel {
    pub fn now(&self) -> &Now {
        &self.now
    }

    pub fn next(&self) -> Option<&Next> {
        self.next.as_ref()
    }

    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// `view` is the runtime's routing configuration, `chip` its last decision,
    /// `pending` the account a warm session would move to next, `serving` the
    /// account the panel resolved when the daemon has not decided yet, and
    /// `auto` the account pool's auto-switch setting.
    pub fn new(
        view: Option<&RoutingView>,
        chip: Option<&RoutingChip>,
        pending: Option<&str>,
        serving: Option<&str>,
        auto: bool,
        now_unix: i64,
    ) -> Option<Self> {
        let view = view?;
        let serving = chip.map(|chip| chip.account.as_str()).or(serving)?;
        let ordered = ordered_accounts(view);
        let accounts = ordered
            .iter()
            .map(|account| Choice {
                account: account.id.clone(),
                text: choice_text(view, &account.id),
            })
            .collect::<Vec<_>>();
        let account_rows = ordered
            .iter()
            .map(|account| account_row(view, account, now_unix))
            .collect();
        let icon = chip
            .and_then(|chip| chip.icon.clone())
            .or_else(|| icon_for(Some(view), serving));
        let name = account_name(serving).to_owned();
        let current = ordered.iter().find(|account| account.id == serving);
        Some(Self {
            now: Now {
                icon,
                account: name.clone(),
                reason: now_reason(chip, auto, view.mode.as_str()),
                windows: current
                    .map(|account| account_windows(&account.windows, now_unix))
                    .unwrap_or_default(),
            },
            next: next_row(view, &ordered, current, pending, auto),
            why: why_text(chip),
            warnings: chip
                .map(|chip| chip.warnings.iter().map(|w| super::named(w)).collect())
                .unwrap_or_default(),
            auto,
            accounts,
            account_rows,
        })
    }

    /// Only auto-routing has a choice for an account-only pin to override.
    pub fn account_pin_choices(&self) -> Option<&[Choice]> {
        (self.auto && self.accounts.len() > 1).then_some(&self.accounts)
    }

    /// Every account row in auto-switch order, with its capacity facts.
    pub fn account_rows(&self) -> &[AccountRow] {
        &self.account_rows
    }
}

fn account_row(view: &RoutingView, account: &RoutingAccountView, now_unix: i64) -> AccountRow {
    let capacity = account.capacity.as_ref();
    let deadline = capacity.and_then(|capacity| capacity.deadline);
    let deadline_kind = capacity.and_then(|capacity| capacity.deadline_kind.clone());
    let deadline_is_grant = deadline.is_some() && deadline_kind.as_deref() == Some("grant");
    AccountRow {
        account: account.id.clone(),
        name: account_name(&account.id).to_owned(),
        icon: icon_for(Some(view), &account.id),
        multiplier: capacity.map(|capacity| capacity.multiplier),
        multiplier_text: capacity.map(|capacity| multiplier_text(capacity.multiplier)),
        room_units: capacity.and_then(|capacity| capacity.room_units),
        room_text: capacity
            .map(|capacity| capacity.room_units.map_or_else(|| "?".into(), room_text)),
        deadline,
        deadline_kind,
        deadline_text: capacity
            .map(|_| deadline.map_or_else(|| "?".into(), |at| deadline_text(at - now_unix))),
        deadline_is_grant,
        absorb_units: capacity.and_then(|capacity| capacity.absorb_units),
        use_or_lose: capacity.is_some_and(|capacity| capacity.use_or_lose),
        scale_source: capacity.map(|capacity| capacity.scale_source.clone()),
        scale_detail: capacity.map(|capacity| {
            format!(
                "scale ${:.2}/percent · {}",
                capacity.effective_scale, capacity.scale_source
            )
        }),
    }
}

/// Accounts in auto-switch order: lowest priority first, the rest in the order
/// the runtime listed them.
fn ordered_accounts(view: &RoutingView) -> Vec<RoutingAccountView> {
    let mut ordered = view.accounts.clone();
    ordered.sort_by_key(|account| account.priority.unwrap_or(u32::MAX));
    ordered
}

/// `🦊 claude-fox`, or the bare name when the provider has nothing to tell it
/// from.
fn choice_text(view: &RoutingView, account: &str) -> String {
    match icon_for(Some(view), account) {
        Some(icon) => format!("{icon} {}", account_name(account)),
        None => account_name(account).to_owned(),
    }
}

/// Why this account serves the session now, in a few words. The daemon's own
/// sentence belongs to the Why line and is not repeated here.
fn now_reason(chip: Option<&RoutingChip>, auto: bool, mode: &str) -> String {
    if let Some(chip) = chip {
        if let Some(from) = &chip.moved_from {
            return format!("moved from {}", account_name(from));
        }
        if chip.reason.starts_with("pinned") {
            return "pinned by you".into();
        }
    }
    match mode {
        "auto" if auto => "default for this session".into(),
        "auto" => "default; auto-switch is off".into(),
        "shadow" => "default; routing only observes".into(),
        _ => "default; routing is off".into(),
    }
}

/// The next account in auto-switch order and when it takes over.
fn next_row(
    view: &RoutingView,
    ordered: &[RoutingAccountView],
    current: Option<&RoutingAccountView>,
    pending: Option<&str>,
    auto: bool,
) -> Option<Next> {
    if !auto || view.mode != "auto" {
        return None;
    }
    // A warm session moves at its next cache-cold seam only. The daemon names
    // that account, so show it instead of guessing.
    if let Some(pending) = pending {
        return Some(Next {
            icon: icon_for(Some(view), pending),
            account: account_name(pending).to_owned(),
            trigger: "at the next cold seam".into(),
        });
    }
    let serving = current?;
    match serving.on_limit.as_str() {
        "block" => return None,
        "ask" => {
            return Some(Next {
                icon: icon_for(Some(view), &serving.id),
                account: account_name(&serving.id).to_owned(),
                trigger: "asks you before spending past its limit".into(),
            });
        }
        _ => {}
    }
    let position = ordered
        .iter()
        .position(|account| account.id == serving.id)?;
    let next = ordered
        .iter()
        .skip(position + 1)
        .chain(ordered.iter().take(position))
        .find(|account| account.id != serving.id)?;
    Some(Next {
        icon: icon_for(Some(view), &next.id),
        account: account_name(&next.id).to_owned(),
        trigger: format!(
            "when {} runs out or a request fails",
            account_name(&serving.id)
        ),
    })
}

/// The last decision in one plain sentence, when the daemon gave a reason.
fn why_text(chip: Option<&RoutingChip>) -> Option<String> {
    let chip = chip?;
    let reason = super::named(&chip.reason);
    (!reason.is_empty()).then_some(reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_session_types::routing::RoutingWindowView;

    fn window(used: f64) -> RoutingWindowView {
        RoutingWindowView {
            window: "5h".into(),
            unit: "percent".into(),
            used,
            limit: None,
            resets_at: None,
            model_class: None,
        }
    }

    fn account(id: &str, priority: u32, on_limit: &str, used: f64) -> RoutingAccountView {
        RoutingAccountView {
            id: id.into(),
            icon: None,
            kind: "subscription".into(),
            priority: Some(priority),
            class_priority: Default::default(),
            models: Vec::new(),
            egress: None,
            on_limit: on_limit.into(),
            windows: vec![window(used)],
            capacity: None,
        }
    }

    fn view() -> RoutingView {
        RoutingView {
            mode: "auto".into(),
            paid: "off".into(),
            accounts: vec![
                account("claude:claude-otter", 2, "switch", 41.0),
                account("claude:claude-fox", 1, "switch", 72.0),
            ],
            ..RoutingView::default()
        }
    }

    fn chip(account: &str, reason: &str) -> RoutingChip {
        RoutingChip::new(account.into(), reason.into(), Vec::new()).unwrap()
    }

    #[test]
    fn now_names_the_serving_account_with_its_own_quota_windows() {
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(Some(&view()), Some(&chip), None, None, true, 0).unwrap();
        assert_eq!(panel.now.account, "claude-fox");
        assert_eq!(panel.now.reason, "default for this session");
        assert_eq!(panel.why.as_deref(), Some("priority 1"));
        assert_eq!(panel.now.windows.len(), 1);
        assert_eq!(panel.now.windows[0].label, "5h · 72%");
    }

    #[test]
    fn next_is_the_following_account_in_priority_order_with_its_trigger() {
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(Some(&view()), Some(&chip), None, None, true, 0).unwrap();
        let next = panel.next.expect("another account takes over");
        assert_eq!(next.account, "claude-otter");
        assert_eq!(next.trigger, "when claude-fox runs out or a request fails");
    }

    #[test]
    fn next_wraps_to_the_first_account_when_the_last_one_serves() {
        let chip = chip("claude:claude-otter", "priority 2");
        let panel = RoutingPanel::new(Some(&view()), Some(&chip), None, None, true, 0).unwrap();
        assert_eq!(panel.next.unwrap().account, "claude-fox");
    }

    #[test]
    fn a_pending_move_names_the_daemons_account_instead_of_guessing() {
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(
            Some(&view()),
            Some(&chip),
            Some("claude:claude-otter"),
            None,
            true,
            0,
        )
        .unwrap();
        let next = panel.next.unwrap();
        assert_eq!(next.account, "claude-otter");
        assert_eq!(next.trigger, "at the next cold seam");
    }

    #[test]
    fn with_auto_switch_off_there_is_no_next() {
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(Some(&view()), Some(&chip), None, None, false, 0).unwrap();
        assert!(panel.next.is_none());
        assert!(!panel.auto);
        assert!(panel.account_pin_choices().is_none());
        assert_eq!(panel.now.reason, "default; auto-switch is off");
    }

    #[test]
    fn a_blocking_account_has_no_automatic_successor() {
        let mut view = view();
        view.accounts[1].on_limit = "block".into();
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(Some(&view), Some(&chip), None, None, true, 0).unwrap();
        assert!(panel.next.is_none());
    }

    #[test]
    fn an_asking_account_offers_the_same_account_behind_a_question() {
        let mut view = view();
        view.accounts[1].on_limit = "ask".into();
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(Some(&view), Some(&chip), None, None, true, 0).unwrap();
        let next = panel.next.unwrap();
        assert_eq!(next.account, "claude-fox");
        assert_eq!(next.trigger, "asks you before spending past its limit");
    }

    #[test]
    fn a_move_and_a_pin_are_said_in_plain_words() {
        let mut moved = chip("claude:claude-fox", "claude-fox resets soon");
        moved.moved_from = Some("claude:claude-otter".into());
        let panel = RoutingPanel::new(Some(&view()), Some(&moved), None, None, true, 0).unwrap();
        assert_eq!(panel.now.reason, "moved from claude-otter");
        assert_eq!(panel.why.as_deref(), Some("claude-fox resets soon"));

        let pinned = chip("claude:claude-fox", "pinned to claude:claude-fox");
        let panel = RoutingPanel::new(Some(&view()), Some(&pinned), None, None, true, 0).unwrap();
        assert_eq!(panel.now.reason, "pinned by you");
        assert_eq!(panel.why.as_deref(), Some("pinned to claude-fox"));
    }

    #[test]
    fn the_pin_choices_follow_auto_switch_order() {
        let chip = chip("claude:claude-otter", "priority 2");
        let panel = RoutingPanel::new(Some(&view()), Some(&chip), None, None, true, 0).unwrap();
        let order: Vec<_> = panel
            .account_pin_choices()
            .expect("auto routing with two accounts offers account pins")
            .iter()
            .map(|choice| choice.account.as_str())
            .collect();
        assert_eq!(order, ["claude:claude-fox", "claude:claude-otter"]);
    }

    #[test]
    fn a_session_with_one_account_has_nothing_to_choose() {
        let mut view = view();
        view.accounts.truncate(1);
        let panel = RoutingPanel::new(
            Some(&view),
            Some(&chip("claude:claude-otter", "start")),
            None,
            None,
            true,
            0,
        )
        .unwrap();
        assert!(panel.account_pin_choices().is_none());
        assert!(panel.next.is_none());
    }

    #[test]
    fn without_a_routing_view_there_is_no_panel() {
        assert!(
            RoutingPanel::new(
                None,
                Some(&chip("claude:claude-otter", "start")),
                None,
                None,
                true,
                0
            )
            .is_none()
        );
    }

    #[test]
    fn the_panels_own_account_resolution_serves_before_any_decision() {
        let panel = RoutingPanel::new(
            Some(&view()),
            None,
            None,
            Some("claude:claude-fox"),
            true,
            0,
        )
        .unwrap();
        assert_eq!(panel.now.account, "claude-fox");
        assert_eq!(panel.now.reason, "default for this session");
    }

    #[test]
    fn account_rows_carry_compact_capacity_facts_and_scale_source() {
        use jcode_session_types::routing::RoutingCapacityView;
        let now = 1_800_000_000;
        let mut view = view();
        for account in &mut view.accounts {
            account.capacity = Some(if account.id == "claude:claude-fox" {
                RoutingCapacityView {
                    multiplier: 20.0,
                    measured_scale: None,
                    effective_scale: 20.0,
                    scale_source: "plan default".into(),
                    room_units: Some(42.5),
                    deadline: Some(now + 7_200),
                    deadline_kind: Some("reset".into()),
                    absorb_units: Some(10.0),
                    use_or_lose: true,
                }
            } else {
                RoutingCapacityView {
                    multiplier: 5.0,
                    measured_scale: Some(3.0),
                    effective_scale: 15.0,
                    scale_source: "derived from claude:claude-otter".into(),
                    room_units: Some(4.5),
                    deadline: Some(now + 3 * 86_400 + 4 * 3_600),
                    deadline_kind: Some("grant".into()),
                    absorb_units: None,
                    use_or_lose: false,
                }
            });
        }
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(Some(&view), Some(&chip), None, None, true, now).unwrap();
        let row = |id: &str| {
            panel
                .account_rows()
                .iter()
                .find(|row| row.account == id)
                .unwrap()
        };
        let fox = row("claude:claude-fox");
        assert_eq!(fox.name, "claude-fox");
        assert_eq!(fox.multiplier_text.as_deref(), Some("20x"));
        assert_eq!(fox.room_text.as_deref(), Some("$42.5"));
        assert_eq!(fox.deadline_text.as_deref(), Some("2h"));
        assert!(!fox.deadline_is_grant);
        assert_eq!(fox.deadline_marker(), Some("⏳"));
        assert!(fox.use_or_lose);
        assert_eq!(fox.use_or_lose_marker(), Some("🔥"));
        assert_eq!(
            fox.scale_detail.as_deref(),
            Some("scale $20.00/percent · plan default")
        );
        assert_eq!(
            fox.detail(),
            "claude-fox · scale $20.00/percent · plan default"
        );

        let otter = row("claude:claude-otter");
        assert_eq!(otter.multiplier_text.as_deref(), Some("5x"));
        assert_eq!(otter.room_text.as_deref(), Some("$4.50"));
        assert_eq!(otter.deadline_text.as_deref(), Some("3d 4h"));
        assert!(otter.deadline_is_grant);
        assert_eq!(otter.deadline_marker(), Some("↻"));
        assert!(!otter.use_or_lose);
        assert_eq!(otter.use_or_lose_marker(), None);
        assert_eq!(
            otter.scale_detail.as_deref(),
            Some("scale $15.00/percent · derived from claude:claude-otter")
        );
    }

    #[test]
    fn an_account_without_capacity_reports_no_capacity_facts() {
        let chip = chip("claude:claude-fox", "priority 1");
        let panel = RoutingPanel::new(Some(&view()), Some(&chip), None, None, true, 0).unwrap();
        let fox = panel
            .account_rows()
            .iter()
            .find(|row| row.account == "claude:claude-fox")
            .unwrap();
        assert_eq!(fox.multiplier_text, None);
        assert_eq!(fox.room_text, None);
        assert_eq!(fox.deadline_text, None);
        assert_eq!(fox.deadline_marker(), None);
        assert_eq!(fox.use_or_lose_marker(), None);
        assert_eq!(fox.scale_detail, None);
    }
}
