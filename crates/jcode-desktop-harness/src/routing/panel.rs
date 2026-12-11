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
    pub serving: bool,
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
    /// The pin this session holds, when a decision reported one.
    pub pinned: Option<String>,
    /// Every account in auto-switch order, for the pin pills.
    pub accounts: Vec<Choice>,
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
                serving: account.id == serving,
            })
            .collect::<Vec<_>>();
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
            pinned: pinned_account(chip),
            accounts,
        })
    }

    /// Whether there is more than one account, so a pin control means anything.
    pub fn offers_pin(&self) -> bool {
        self.accounts.len() > 1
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

/// The account this session is pinned to, when the decision said so.
fn pinned_account(chip: Option<&RoutingChip>) -> Option<String> {
    let chip = chip?;
    let rest = chip.reason.trim().strip_prefix("pinned to ")?;
    let account = rest.split_whitespace().next()?;
    Some(account_name(account).to_owned())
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
        assert_eq!(panel.pinned.as_deref(), Some("claude-fox"));
        assert_eq!(panel.why.as_deref(), Some("pinned to claude-fox"));
    }

    #[test]
    fn the_pin_choices_follow_auto_switch_order_and_mark_the_serving_one() {
        let chip = chip("claude:claude-otter", "priority 2");
        let panel = RoutingPanel::new(Some(&view()), Some(&chip), None, None, true, 0).unwrap();
        let order: Vec<_> = panel
            .accounts
            .iter()
            .map(|choice| (choice.account.as_str(), choice.serving))
            .collect();
        assert_eq!(
            order,
            [("claude:claude-fox", false), ("claude:claude-otter", true)]
        );
        assert!(panel.offers_pin());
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
        assert!(!panel.offers_pin());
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
}
