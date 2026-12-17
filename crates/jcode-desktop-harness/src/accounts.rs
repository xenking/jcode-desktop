//! Connected accounts: which OAuth logins and API keys the runtime can use,
//! fetched from `jcode auth status --json` and shown with provider logos.
//!
//! Keep the full runtime catalog so users can see both connected accounts and
//! supported providers they have not configured yet.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

static AUTH_REFRESH: (Mutex<u64>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

/// Wake account feeds after a native login without waiting for the slow poll.
pub fn request_refresh() {
    if let Ok(mut generation) = AUTH_REFRESH.0.lock() {
        *generation = generation.wrapping_add(1);
        AUTH_REFRESH.1.notify_all();
    }
}

/// One supported provider, as reported by the CLI's canonical auth report.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    /// Stable provider id (`claude`, `openai-api`, ...): keys the logo lookup.
    pub id: String,
    pub display_name: String,
    /// `available`, `expired`, or `not_configured`.
    pub status: String,
    /// `OAuth`, `API key`, `CLI`, `device code`, ...
    pub auth_kind: String,
    /// Human method line, e.g. "API key (`OPENAI_API_KEY`)".
    pub method: String,
    /// Every rolling or model-specific limit reported by `jcode usage`.
    pub limits: Vec<UsageLimit>,
    /// Keep each OAuth account's report separate, never sum unrelated logins.
    pub usage_reports: Vec<UsageReport>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageReport {
    /// Whether this account backend serves LLM routes, when reported.
    pub models: Option<bool>,
    pub provider_name: String,
    pub account_label: Option<String>,
    pub limits: Vec<UsageLimit>,
    pub extra_info: Vec<(String, String)>,
    /// A banked usage reset this login can redeem, from `jcode usage --json`.
    pub banked_reset: Option<BankedReset>,
    /// Who this login is: the user's name for it, plan and billing kind.
    pub identity: Option<LoginIdentity>,
    /// Credit balance and spend, for logins paid in credits or dollars.
    pub credits: Option<Credits>,
}

/// How a login is billed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginKind {
    Subscription,
    Credits,
    Metered,
}

impl LoginKind {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "subscription" => Some(Self::Subscription),
            "credits" => Some(Self::Credits),
            "metered" => Some(Self::Metered),
            _ => None,
        }
    }

    /// Short badge text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::Credits => "credits",
            Self::Metered => "metered",
        }
    }
}

/// A saved login, named the way its owner knows it. `jcode usage --json` sends
/// this as the report's `account` object.
#[derive(Debug, Clone, PartialEq)]
pub struct LoginIdentity {
    /// Internal id (`claude-fox`). Never shown on its own when a name exists.
    pub label: String,
    /// The user's name, else organization or email, plus the plan.
    pub display_name: String,
    pub icon: Option<String>,
    pub kind: LoginKind,
    pub active: bool,
}

impl LoginIdentity {
    fn parse(value: &serde_json::Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_owned);
        Some(Self {
            label: text("label")?,
            display_name: text("display_name").filter(|name| !name.is_empty())?,
            icon: text("icon"),
            kind: text("kind").as_deref().and_then(LoginKind::parse)?,
            active: value
                .get("active")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        })
    }
}

/// Credits as `jcode usage --json` words them. `summary` is the CLI's own line,
/// so every surface reads the same.
#[derive(Debug, Clone, PartialEq)]
pub struct Credits {
    /// `false` when the provider reported no usable figure. Shown as unknown,
    /// never as zero.
    pub known: bool,
    pub summary: String,
    /// Used over limit, 0 to 1, when both are known.
    pub used_fraction: Option<f32>,
    pub balance: Option<f64>,
    pub used: Option<f64>,
    pub limit: Option<f64>,
    pub unit: Option<jcode_base::usage::CreditUnit>,
    /// Provider-reported billing-period end in RFC3339, if known.
    pub resets_at: Option<String>,
    /// `resets_at` is the usual cycle boundary, not a date the provider stated.
    pub resets_estimated: bool,
}

/// What a usage bar needs to draw a credit or budget account like a quota
/// window: how full it is, the amount in words, and when the cycle resets.
#[derive(Debug, Clone, PartialEq)]
pub struct CreditMeter {
    /// Share of the allowance spent, 0 to 1.
    pub fraction: f32,
    /// `$59.78 of $700.00 used`.
    pub reading: String,
    /// `resets in 30d 11h`, or `resets in ~12d 3h` when the date is an estimate.
    pub reset: Option<String>,
}

impl Credits {
    /// Remaining room in the stated monthly cap: `limit - used`, never
    /// negative. The prepaid balance is a separate pool and not this cap.
    pub fn cap_remaining(&self) -> Option<f64> {
        let (used, limit) = self.used.zip(self.limit)?;
        if !self.known || !used.is_finite() || used < 0.0 || !limit.is_finite() || limit <= 0.0 {
            return None;
        }
        Some((limit - used).max(0.0))
    }

    /// Remaining room in the monthly cap, which is not the prepaid balance.
    pub fn monthly_meter(&self) -> Option<CreditMeter> {
        let remaining = self.cap_remaining()?;
        let (used, limit) = self.used.zip(self.limit)?;
        let reading = match self.unit? {
            jcode_base::usage::CreditUnit::Usd => {
                let cap = if limit.fract() == 0.0 {
                    format!("{limit:.0}")
                } else {
                    format!("{limit:.2}")
                };
                format!("${remaining:.2} of ${cap} left")
            }
            jcode_base::usage::CreditUnit::Credits => format!(
                "{} of {} credits left",
                grouped_credits(remaining),
                grouped_credits(limit)
            ),
        };
        Some(CreditMeter {
            fraction: (used / limit).min(1.0) as f32,
            reading,
            reset: self.reset_label(),
        })
    }

    /// A bar only exists when both spend and allowance are stated: a balance
    /// with no total, or spend with no cap, has nothing to be a fraction of.
    pub fn meter(&self) -> Option<CreditMeter> {
        Some(CreditMeter {
            fraction: self.used_fraction.filter(|_| self.known)?,
            reading: self.reading()?,
            reset: self.reset_label(),
        })
    }

    /// What the account has left, when the provider states it. The CLI's own
    /// `… left` part is used as is, so every surface words it alike.
    fn left_summary(&self) -> Option<String> {
        self.balance.filter(|balance| balance.is_finite())?;
        self.summary
            .split(" · ")
            .find(|part| part.ends_with(" left"))
            .map(str::to_owned)
    }

    /// The balance beside the spend, so a bar never replaces what is left with
    /// what is used: `48031.65 credits left · 1968.35 of 50000.00 credits used`.
    fn reading(&self) -> Option<String> {
        let cycle = self.cycle_summary()?;
        Some(match self.left_summary() {
            Some(left) => format!("{left} · {cycle}"),
            None => cycle,
        })
    }

    /// The cycle end, in the words a quota window uses for its reset.
    pub fn reset_label(&self) -> Option<String> {
        let at = self.resets_at.as_deref()?;
        let left = jcode_base::usage::format_reset_time(at);
        // An unparsable timestamp comes back unchanged. It is not a countdown.
        Some(match left.as_str() {
            "now" => "resets now".to_owned(),
            left if left == at => return None,
            left if self.resets_estimated => format!("resets in ~{left}"),
            left => format!("resets in {left}"),
        })
    }

    pub fn cycle_summary(&self) -> Option<String> {
        let (used, limit) = self.used.zip(self.limit)?;
        if !self.known || !used.is_finite() || !limit.is_finite() || limit <= 0.0 {
            return None;
        }
        Some(match self.unit? {
            jcode_base::usage::CreditUnit::Usd => format!("${used:.2} of ${limit:.2} used"),
            jcode_base::usage::CreditUnit::Credits => {
                format!("{used:.2} of {limit:.2} credits used")
            }
        })
    }

    fn parse(value: &serde_json::Value) -> Option<Self> {
        let summary = value.get("summary")?.as_str()?.to_owned();
        let known =
            value.get("state").and_then(|v| v.as_str()) == Some("known") && summary != "unknown";
        let number = |key: &str| value.get(key).and_then(|v| v.as_f64());
        let used_fraction = number("used")
            .zip(number("limit"))
            .filter(|(_, limit)| *limit > 0.0)
            .map(|(used, limit)| (used / limit).clamp(0.0, 1.0) as f32);
        Some(Self {
            known,
            summary,
            used_fraction: used_fraction.filter(|_| known),
            balance: number("balance"),
            used: number("used"),
            limit: number("limit"),
            unit: match value.get("unit").and_then(|v| v.as_str()) {
                Some("usd") => Some(jcode_base::usage::CreditUnit::Usd),
                Some("credits") => Some(jcode_base::usage::CreditUnit::Credits),
                _ => None,
            },
            resets_at: value
                .get("resets_at")
                .and_then(|value| value.as_str())
                .map(str::to_owned),
            resets_estimated: value
                .get("resets_estimated")
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
        })
    }
}

fn grouped_credits(amount: f64) -> String {
    let rounded = format!("{amount:.0}");
    let mut grouped = String::new();
    for (index, digit) in rounded.chars().enumerate() {
        if index != 0 && (rounded.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Read-only reset availability. Redeeming always needs a fresh, confirmed
/// preparation against the provider, never these cached facts alone.
#[derive(Debug, Clone, PartialEq)]
pub struct BankedReset {
    pub provider: ResetProvider,
    /// Login the reset is pinned to. `None` is the default login.
    pub account_label: Option<String>,
    pub available_count: u64,
    /// Number currently usable, absent for older CLI versions.
    pub usable_count: Option<u64>,
    pub expires_at: Option<String>,
    pub cached_source: Option<String>,
    pub session_reset_available: Option<bool>,
    /// The limit is actually enforced, so a reset helps right now.
    pub limit_reached: bool,
    /// RFC3339 time the next reset becomes available when none is left.
    pub next_available_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetProvider {
    OpenAi,
    Claude,
}

impl ResetProvider {
    /// Harness API provider id for usage invalidation.
    pub fn api_id(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Claude => "claude",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Claude => "Claude",
        }
    }
}

impl BankedReset {
    fn parse(value: &serde_json::Value) -> Option<Self> {
        let provider = match value.get("provider")?.as_str()? {
            "openai" => ResetProvider::OpenAi,
            "claude" => ResetProvider::Claude,
            _ => return None,
        };
        let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_owned);
        Some(Self {
            provider,
            account_label: text("account_label"),
            available_count: value.get("available_count")?.as_u64()?,
            usable_count: value.get("usable_count").and_then(|v| v.as_u64()),
            expires_at: text("expires_at"),
            cached_source: text("cached_source"),
            session_reset_available: value
                .get("session_reset_available")
                .and_then(|v| v.as_bool()),
            limit_reached: value
                .get("limit_reached")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            next_available_at: text("next_available_at"),
        })
    }

    /// Worth offering: redeemable now. Availability can be inspected before
    /// limits bind, but neither provider's reset should be offered early.
    pub fn offerable(&self) -> bool {
        let available = match (
            self.provider,
            self.session_reset_available,
            self.usable_count,
        ) {
            (ResetProvider::Claude, None, Some(_)) => false,
            (_, session, _) => session.unwrap_or(self.available_count > 0),
        };
        available && self.limit_reached
    }

    /// Resets the provider reports redeemable right now. A saved reset can be
    /// spent before any limit binds, because the review asks for confirmation.
    pub fn usable(&self) -> u64 {
        match self.provider {
            ResetProvider::OpenAi => self.available_count,
            ResetProvider::Claude => match (self.usable_count, self.session_reset_available) {
                (None | Some(0), Some(true)) => 1,
                (usable, _) => usable.unwrap_or(0),
            },
        }
    }

    /// Why the pill cannot start a fresh provider review.
    pub fn inactive_reason(&self) -> Option<&'static str> {
        if self.offerable() {
            return None;
        }
        match (
            self.provider,
            self.session_reset_available,
            self.usable_count,
        ) {
            (ResetProvider::Claude, Some(false), _) => Some("Session reset unavailable"),
            (ResetProvider::Claude, None, Some(_)) => Some("Session reset availability unknown"),
            (ResetProvider::Claude, _, _) if !self.limit_reached => {
                Some("Session limit not reached")
            }
            (_, _, _) if self.available_count == 0 => Some("No reset available"),
            _ => Some("Limit not reached"),
        }
    }

    /// Compact pill caption.
    pub fn pill_label(&self) -> String {
        match (self.provider, self.available_count) {
            (ResetProvider::OpenAi, count) if count > 1 => format!("Reset limits · {count}"),
            (ResetProvider::OpenAi, _) => "Reset limits".to_string(),
            (ResetProvider::Claude, _) => "Reset session".to_string(),
        }
    }
}

pub const USAGE_ESTIMATE_NOTE: &str = "Recorded by Jcode. API-equivalent estimates, not your ChatGPT bill. Today starts at local midnight. Lifetime covers recorded history only.";

/// `extra_info` key carrying the CLI's quota fetch error for a login.
pub const USAGE_ERROR_KEY: &str = "Usage error";

impl UsageReport {
    /// The label of the API key (or saved login) this report belongs to:
    /// the daemon's `account_label`, else the `[label]` suffix of an API-key
    /// report's provider name. `None` for the provider-level aggregate.
    pub fn key_label(&self) -> Option<&str> {
        self.account_label.as_deref().or_else(|| {
            let (_, suffix) = self.provider_name.rsplit_once(" (API key) [")?;
            suffix.strip_suffix(']')
        })
    }

    /// Whether the report carries any reading at all. A provider-level
    /// aggregate with no windows and no credits is only a header for the
    /// named keys beside it.
    fn has_reading(&self) -> bool {
        !self.limits.is_empty() || self.credits.is_some()
    }

    pub fn title(&self) -> String {
        match &self.account_label {
            Some(label) => format!("{} · {label}", self.provider_name),
            None => self.provider_name.clone(),
        }
    }

    /// One short dollar figure for a usage period, e.g. `$0.02` or `$0.00`.
    /// The full token and caveat text stays in [`Self::period_detail`].
    pub fn period_amount(&self, period: &str) -> Option<String> {
        let text = self.period_detail(period)?;
        if text.starts_with("No recorded usage") {
            return Some("$0.00".into());
        }
        let start = text.find('$')?;
        let amount: String = text[start + 1..]
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        amount
            .parse::<f64>()
            .ok()
            .map(|value| format!("${value:.2}"))
    }

    pub fn period_detail(&self, period: &str) -> Option<&str> {
        self.extra_info
            .iter()
            .find(|(key, _)| key == period)
            .map(|(_, value)| value.as_str())
    }

    /// Short, human reason quota could not be fetched, if it failed.
    pub fn usage_error(&self) -> Option<String> {
        let (_, error) = self
            .extra_info
            .iter()
            .find(|(key, _)| key == USAGE_ERROR_KEY)?;
        let lower = error.to_ascii_lowercase();
        Some(if lower.contains("429") || lower.contains("rate limit") {
            "the provider's usage endpoint is rate limiting requests. Jcode will retry automatically".into()
        } else if lower.contains("expired") || lower.contains("401") {
            "the login needs to be refreshed. Sign in again from Accounts".into()
        } else {
            error
                .lines()
                .next()
                .unwrap_or(error)
                .chars()
                .take(160)
                .collect()
        })
    }

    /// The provider refused the credential itself (401/403, revoked or expired
    /// key). A rate limit or a network failure is not a credential problem and
    /// must never tell the user to sign in again.
    pub fn auth_failure(&self) -> bool {
        let Some((_, error)) = self
            .extra_info
            .iter()
            .find(|(key, _)| key == USAGE_ERROR_KEY)
        else {
            return false;
        };
        let lower = error.to_ascii_lowercase();
        [
            "401",
            "403",
            "unauthorized",
            "unauthenticated",
            "invalid api key",
            "invalid_api_key",
            "revoked",
            "expired",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageLimit {
    pub name: String,
    /// Percentage consumed, clamped by the UI when painted.
    pub usage_percent: f32,
    pub reset_in: Option<String>,
}

/// One login or API key of a provider, listed under its own name.
#[derive(Debug, Clone, Copy)]
pub struct LoginEntry<'a> {
    /// Position of the report in [`Account::usage_reports`].
    pub report_index: usize,
    pub report: &'a UsageReport,
    /// Internal key label when the report has one (`oliviadilan`).
    pub label: Option<&'a str>,
}

impl LoginEntry<'_> {
    /// What people call this login: the daemon's name, else the key label,
    /// else the report's own title.
    pub fn name(&self, siblings_named: bool) -> String {
        match (&self.report.identity, self.label) {
            (Some(identity), _) => identity.display_name.clone(),
            (None, Some(label)) => label.to_owned(),
            (None, None) if siblings_named => "Default key".to_owned(),
            (None, None) => self.report.title(),
        }
    }
}

impl Account {
    /// The logins to list one by one, or `None` when the provider keeps one
    /// compact row: a single unlabelled report. A provider-level aggregate
    /// with no reading is dropped when named logins sit beside it, so its
    /// spend is never counted twice.
    pub fn login_entries(&self) -> Option<Vec<LoginEntry<'_>>> {
        let reports = &self.usage_reports;
        let named =
            |report: &UsageReport| report.identity.is_some() || report.key_label().is_some();
        if reports.len() < 2 && !reports.iter().any(named) {
            return None;
        }
        let any_named = reports.iter().any(named);
        let entries: Vec<_> = reports
            .iter()
            .enumerate()
            .filter(|(_, report)| !any_named || named(report) || report.has_reading())
            .map(|(report_index, report)| LoginEntry {
                report_index,
                report,
                label: report
                    .identity
                    .as_ref()
                    .map(|identity| identity.label.as_str())
                    .or_else(|| report.key_label()),
            })
            .collect();
        (!entries.is_empty()).then_some(entries)
    }

    /// The CLI marks its active OAuth login with ✦. Never blend unrelated logins.
    pub fn active_limits(&self) -> Option<&[UsageLimit]> {
        self.active_report()
            .map(|report| report.limits.as_slice())
            .or_else(|| {
                self.usage_reports
                    .is_empty()
                    .then_some(self.limits.as_slice())
            })
    }

    /// The active login's quota report, never a blend of unrelated logins.
    pub fn active_report(&self) -> Option<&UsageReport> {
        let active: Vec<_> = self
            .usage_reports
            .iter()
            .filter(|report| {
                report
                    .identity
                    .as_ref()
                    .is_some_and(|identity| identity.active)
                    || report.provider_name.trim_end().ends_with('✦')
            })
            .collect();
        match active.as_slice() {
            [report] => Some(report),
            [] => match self.usage_reports.as_slice() {
                [report] => Some(report),
                _ => None,
            },
            _ => None,
        }
    }

    /// An account backend is an LLM provider only after it confirms model routes.
    pub fn is_llm_provider(&self) -> bool {
        self.id != "jcode"
            || self
                .usage_reports
                .iter()
                .any(|report| report.models == Some(true))
    }

    /// A Jcode backend credential that serves no model routes: it signs the
    /// user in to account features, and is not an LLM provider. Accounts omits
    /// it from the provider list for the same reason.
    pub fn account_only(&self) -> bool {
        self.id == "jcode" && !self.is_llm_provider()
    }

    pub fn available(&self) -> bool {
        self.status == "available"
    }

    pub fn status_label(&self) -> &'static str {
        match self.status.as_str() {
            "available" if matches!(self.auth_kind.as_str(), "OAuth" | "device code") => {
                "Signed in"
            }
            "available" => "Connected",
            "expired" => "Expired · sign in again",
            "not_configured" if matches!(self.auth_kind.as_str(), "OAuth" | "device code") => {
                "Not signed in"
            }
            "not_configured" => "Not configured",
            _ => "Status unknown",
        }
    }

    /// Resets this account can offer, one per login, in report order.
    pub fn offerable_resets(&self) -> impl Iterator<Item = &BankedReset> {
        self.usage_reports
            .iter()
            .filter_map(|report| report.banked_reset.as_ref())
            .filter(|reset| reset.offerable())
    }

    pub fn shows_oauth_history(&self) -> bool {
        self.id == "openai" && self.status != "not_configured"
    }

    /// Plan upgrade suggested by the backend's own usage report when a daily
    /// included allowance is running out: (label, url). The backend names the
    /// page; Desktop opens it only when it is https.
    pub fn upgrade_offer(&self) -> Option<(String, String)> {
        if self.id != "jcode" {
            return None;
        }
        self.usage_reports.iter().find_map(|report| {
            let (_, value) = report.extra_info.iter().find(|(key, _)| key == "Upgrade")?;
            let (label, url) = value.rsplit_once(": ")?;
            let url = url.trim();
            url.starts_with("https://")
                .then(|| (label.trim().to_owned(), url.to_owned()))
        })
    }
}

/// Resolve the credential, not the model family (Claude can use OpenRouter).
/// The daemon may report a display name (`Claude`, `Anthropic`, `OpenAI`,
/// `GitHub Copilot`) rather than a canonical id, so normalize first.
pub fn credential_id(provider: &str, auth: Option<&str>) -> String {
    let api_key = auth == Some("api key");
    let provider = provider.trim().to_ascii_lowercase();
    match provider.as_str() {
        "anthropic" | "claude" if api_key => "anthropic-api".to_owned(),
        "anthropic" | "claude" | "claude-cli" => "claude".to_owned(),
        "openai" if api_key => "openai-api".to_owned(),
        "gemini" if api_key => "gemini-api".to_owned(),
        "github copilot" => "copilot".to_owned(),
        _ => provider,
    }
}

/// Bounded MRU, updated only on completed turns, never on tokens or quota polls.
pub fn record_use(recent: &mut Vec<String>, id: String) {
    if recent.first() == Some(&id) {
        return;
    }
    recent.retain(|previous| previous != &id);
    recent.insert(0, id);
    recent.truncate(3);
}

pub fn ordered<'a>(
    accounts: &'a [Account],
    active: Option<&str>,
    recent: &[String],
) -> Vec<&'a Account> {
    let mut rows: Vec<_> = accounts.iter().collect();
    rows.sort_by_key(|account| {
        let priority = if active == Some(account.id.as_str()) {
            0
        } else if let Some(index) = recent.iter().position(|id| id == &account.id) {
            index + 1
        } else if account.available() {
            4
        } else {
            5
        };
        (!account.available(), priority)
    });
    rows
}

/// Background feed of account snapshots. The UI polls `latest()`.
#[derive(Clone)]
pub struct Feed {
    updates: Arc<Mutex<Receiver<Vec<Account>>>>,
}

impl Feed {
    /// The most recent snapshot, if any arrived since the last poll.
    pub fn latest(&self) -> Option<Vec<Account>> {
        let receiver = self.updates.lock().ok()?;
        let mut latest = None;
        while let Ok(accounts) = receiver.try_recv() {
            latest = Some(accounts);
        }
        latest
    }
}

/// Fetch accounts now and then refresh periodically. Login state changes
/// rarely, so a slow poll keeps the surface honest without burning cycles.
///
/// Every window subscribes to one process-wide poller. A shared single-panel
/// host used to run a thread and a `jcode auth status` subprocess per window,
/// which scaled memory and CPU with the number of open panels for identical
/// data. The poller survives hot reload only as long as this UI generation.
pub fn spawn() -> Feed {
    let (tx, rx) = channel();
    if crate::platform::screenshot_mode() {
        let accounts = [
            ("openai", "OpenAI", "available", "OAuth"),
            ("claude", "Claude", "available", "OAuth"),
            ("jcode", "Jcode", "available", "API key"),
            ("opencode-go", "OpenCode Go", "available", "API key"),
            ("gemini", "Gemini", "not_configured", "OAuth"),
            ("openrouter", "OpenRouter", "not_configured", "API key"),
            ("copilot", "Copilot", "expired", "device code"),
        ]
        .into_iter()
        .map(|(id, name, status, auth_kind)| Account {
            id: id.into(),
            display_name: name.into(),
            status: status.into(),
            auth_kind: auth_kind.into(),
            method: "Offline fixture".into(),
            usage_reports: if id == "claude" {
                // Three saved logins, so the offline sidebar shows each one
                // by name with its own windows, resets and credits.
                let login = |label: &str, name: &str, kind, active| {
                    Some(LoginIdentity {
                        label: label.into(),
                        display_name: name.into(),
                        icon: None,
                        kind,
                        active,
                    })
                };
                let window = |name: &str, used: f32, reset: &str| UsageLimit {
                    name: name.into(),
                    usage_percent: used,
                    reset_in: Some(reset.into()),
                };
                let resets = |label: Option<&str>, available: u64, usable: Option<u64>, session: Option<bool>, reached: bool, imported: bool| {
                    Some(BankedReset {
                        provider: ResetProvider::Claude,
                        account_label: label.map(str::to_owned),
                        available_count: available,
                        usable_count: usable,
                        expires_at: Some(fixture_expiry(12)),
                        cached_source: imported.then(|| "imported".to_owned()),
                        session_reset_available: session,
                        limit_reached: reached,
                        next_available_at: None,
                    })
                };
                vec![
                    UsageReport {
                        models: None,
                        identity: login("claude-otter", "team · Max 20x", LoginKind::Subscription, true),
                        credits: None,
                        provider_name: "Anthropic - team · Max 20x ✦".into(),
                        account_label: None,
                        limits: vec![
                            window("5-hour window", 41., "2h"),
                            window("7-day window", 59., "3d"),
                        ],
                        extra_info: Vec::new(),
                        banked_reset: resets(None, 2, Some(1), Some(true), true, false),
                    },
                    UsageReport {
                        models: None,
                        identity: login(
                            "claude-fox",
                            "m***x@example.com · Max",
                            LoginKind::Subscription,
                            false,
                        ),
                        credits: None,
                        provider_name: "Anthropic - m***x@example.com · Max".into(),
                        account_label: Some("claude-fox".into()),
                        limits: vec![
                            window("5-hour window", 12., "4h"),
                            window("7-day window", 22., "5d"),
                        ],
                        extra_info: Vec::new(),
                        banked_reset: resets(Some("claude-fox"), 1, Some(1), Some(false), false, true),
                    },
                    UsageReport {
                        models: None,
                        identity: login("claude-panda", "ent · Enterprise", LoginKind::Credits, false),
                        credits: Some(Credits {
                            known: true,
                            summary: "$130.05 left · $19.95 of $150.00 used".into(),
                            used_fraction: Some(0.133),
                            balance: Some(130.05),
                            used: Some(19.95),
                            limit: Some(150.0),
                            unit: Some(jcode_base::usage::CreditUnit::Usd),
                            resets_at: Some("2999-01-01T00:00:00Z".into()),
                            resets_estimated: true,
                        }),
                        provider_name: "Anthropic - ent · Enterprise".into(),
                        account_label: Some("claude-panda".into()),
                        limits: Vec::new(),
                        extra_info: Vec::new(),
                        banked_reset: None,
                    },
                ]
            } else if id == "openai" {
                vec![UsageReport { models: None, identity: None, credits: None,
                    provider_name: "OpenAI (ChatGPT)".into(),
                    account_label: Some("personal".into()),
                    limits: vec![UsageLimit { name: "5 hour".into(), usage_percent: 25., reset_in: Some("2h".into()) }],
                    banked_reset: None,
                    extra_info: vec![
                        ("Today".into(), "120000 input / 8000 output tokens (90000 cached input), $0.4200 API-equivalent estimate, not a bill; recorded only; since local midnight".into()),
                        ("Lifetime".into(), "2400000 input / 160000 output tokens (1800000 cached input), $8.4000 known + unknown cost (2 unpriced responses) API-equivalent estimate, not a bill; recorded only; partial token counts; since 2026-09-01 10:00 -07:00".into()),
                    ],
                }]
            } else if id == "opencode-go" {
                offline_opencode_go_reports()
            } else {
                Vec::new()
            },
            // Windows of a provider that reports its own live here. The
            // account-only Jcode backend has none.
            limits: if status == "available" && !matches!(id, "opencode-go" | "jcode") { vec![UsageLimit {
                name: "5 hour".into(),
                usage_percent: 25.0,
                reset_in: Some("2h".into()),
            }] } else { Vec::new() },
        })
        .collect();
        let _ = tx.send(accounts);
        return Feed {
            updates: Arc::new(Mutex::new(rx)),
        };
    }
    shared_poller().subscribe(tx);
    Feed {
        updates: Arc::new(Mutex::new(rx)),
    }
}

/// Process-wide account poller with fan-out to every window's feed.
#[derive(Default)]
struct Poller {
    state: Mutex<PollerState>,
}

#[derive(Default)]
struct PollerState {
    subscribers: Vec<Sender<Vec<Account>>>,
    latest: Option<Vec<Account>>,
}

impl Poller {
    fn subscribe(&self, tx: Sender<Vec<Account>>) {
        // A new window gets the current snapshot immediately instead of
        // waiting up to a minute for the next poll.
        let mut state = self.state.lock().unwrap();
        if let Some(latest) = state.latest.clone() {
            let _ = tx.send(latest);
        }
        state.subscribers.push(tx);
    }

    /// Deliver to live subscribers and drop closed windows' senders.
    fn publish(&self, accounts: Vec<Account>) {
        let mut state = self.state.lock().unwrap();
        state
            .subscribers
            .retain(|subscriber| subscriber.send(accounts.clone()).is_ok());
        state.latest = Some(accounts);
    }
}

fn shared_poller() -> &'static Poller {
    static POLLER: OnceLock<Poller> = OnceLock::new();
    POLLER.get_or_init(|| {
        std::thread::Builder::new()
            .name("jcode-accounts".into())
            .spawn(|| {
                loop {
                    let generation = *AUTH_REFRESH.0.lock().unwrap();
                    if let Some(accounts) = fetch() {
                        shared_poller().publish(accounts);
                    }
                    let _ = AUTH_REFRESH.1.wait_timeout_while(
                        AUTH_REFRESH.0.lock().unwrap(),
                        Duration::from_secs(60),
                        |current| *current == generation,
                    );
                }
            })
            .expect("spawn accounts thread");
        Poller::default()
    })
}

pub fn fetch() -> Option<Vec<Account>> {
    let output = crate::platform::no_console_window(&mut std::process::Command::new(
        crate::platform::companion_executable("jcode"),
    ))
    .args(["auth", "status", "--json"])
    .output()
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut accounts = parse(&String::from_utf8_lossy(&output.stdout))?;
    if let Ok(output) = crate::platform::no_console_window(&mut std::process::Command::new(
        crate::platform::companion_executable("jcode"),
    ))
    .args(["usage", "--json"])
    .output()
        && output.status.success()
    {
        merge_usage(&mut accounts, &String::from_utf8_lossy(&output.stdout));
    }
    Some(accounts)
}

/// Convert the daemon's OAuth-only usage report without consulting local credentials.
pub fn from_remote_usage(
    anthropic: Vec<jcode_sdk::api::AccountUsageSnapshot>,
    openai: Vec<jcode_sdk::api::AccountUsageSnapshot>,
    providers: Option<Vec<jcode_sdk::api::RemoteProviderUsage>>,
) -> Vec<Account> {
    let mut accounts: Vec<Account> = [
        (
            "claude",
            "Anthropic (Claude)",
            ResetProvider::Claude,
            anthropic,
        ),
        ("openai", "OpenAI (ChatGPT)", ResetProvider::OpenAi, openai),
    ]
    .into_iter()
    .filter(|(_, _, _, snapshots)| !snapshots.is_empty())
    .map(|(id, name, provider, snapshots)| {
        let mut account = Account {
            id: id.into(),
            display_name: name.into(),
            status: "available".into(),
            auth_kind: "OAuth".into(),
            method: String::new(),
            limits: Vec::new(),
            usage_reports: Vec::new(),
        };
        for snapshot in snapshots {
            let mut limits = Vec::new();
            for (label, ratio, reset) in [
                (
                    snapshot.primary_label.as_deref().unwrap_or("5-hour window"),
                    snapshot.five_hour_ratio,
                    snapshot.resets_at.clone(),
                ),
                (
                    snapshot
                        .secondary_label
                        .as_deref()
                        .unwrap_or("7-day window"),
                    snapshot.seven_day_ratio,
                    None,
                ),
            ] {
                if let Some(ratio) = ratio {
                    limits.push(UsageLimit {
                        name: label.into(),
                        usage_percent: ratio * 100.0,
                        reset_in: reset.as_deref().and_then(remote_reset_in),
                    });
                }
            }
            limits.extend(snapshot.additional_windows.iter().map(|window| UsageLimit {
                name: window.label.clone(),
                usage_percent: window.usage_ratio * 100.0,
                reset_in: window.resets_at.as_deref().and_then(remote_reset_in),
            }));
            account.limits.extend(limits.clone());
            let banked_reset = snapshot.banked_resets.map(|available_count| BankedReset {
                provider,
                account_label: Some(snapshot.label.clone()),
                available_count,
                usable_count: snapshot.banked_usable,
                expires_at: snapshot.banked_expires_at.clone(),
                cached_source: snapshot.banked_cached_source.clone(),
                session_reset_available: None,
                limit_reached: snapshot.exhausted,
                next_available_at: snapshot.banked_next_at.clone(),
            });
            let extra_info = snapshot
                .error
                .map(|error| vec![(USAGE_ERROR_KEY.into(), error)])
                .unwrap_or_default();
            account.usage_reports.push(UsageReport {
                models: None,
                provider_name: snapshot
                    .email
                    .map_or_else(|| name.to_owned(), |email| format!("{name} ({email})")),
                account_label: Some(snapshot.label),
                limits,
                extra_info,
                banked_reset,
                identity: None,
                credits: None,
            });
        }
        account
    })
    .collect();
    if let Some(providers) = providers {
        for provider in providers {
            let provider_id = provider
                .account
                .as_ref()
                .map(|identity| identity.provider.as_str());
            let existing = accounts.iter().position(|account| match provider_id {
                Some(id) => account.id == id,
                None => usage_provider_matches(account, &provider.provider_name),
            });
            let index = if let Some(index) = existing {
                index
            } else {
                let descriptor = jcode_base::provider_catalog::auth_status_login_providers()
                    .into_iter()
                    .filter(|descriptor| {
                        let candidate = Account {
                            id: descriptor.id.into(),
                            display_name: descriptor.display_name.into(),
                            status: String::new(),
                            auth_kind: String::new(),
                            method: String::new(),
                            limits: Vec::new(),
                            usage_reports: Vec::new(),
                        };
                        match provider_id {
                            Some(id) => descriptor.id == id,
                            None => usage_provider_matches(&candidate, &provider.provider_name),
                        }
                    })
                    .max_by_key(|descriptor| descriptor.display_name.len());
                let Some(descriptor) = descriptor else {
                    continue;
                };
                accounts.push(Account {
                    id: descriptor.id.into(),
                    display_name: descriptor.display_name.into(),
                    status: "available".into(),
                    auth_kind: descriptor.auth_kind.label().into(),
                    method: String::new(),
                    limits: Vec::new(),
                    usage_reports: Vec::new(),
                });
                accounts.len() - 1
            };
            let account = &mut accounts[index];
            let identity = provider.account.map(|identity| LoginIdentity {
                label: identity.label,
                display_name: identity.display_name,
                icon: identity.icon,
                kind: match identity.kind.as_str() {
                    "credits" => LoginKind::Credits,
                    "metered" => LoginKind::Metered,
                    _ => LoginKind::Subscription,
                },
                active: identity.active,
            });
            let label = identity
                .as_ref()
                .map(|identity| identity.label.clone())
                .filter(|label| !label.is_empty());
            let limits: Vec<_> = provider
                .limits
                .into_iter()
                .map(|limit| UsageLimit {
                    name: limit.name,
                    usage_percent: limit.usage_percent,
                    reset_in: limit.resets_at.as_deref().and_then(remote_reset_in),
                })
                .collect();
            let credits = provider.credits.map(|credits| Credits {
                known: matches!(credits.state, jcode_base::usage::CreditsState::Known),
                summary: jcode_base::usage::credits_line(&credits),
                used_fraction: credits
                    .used
                    .zip(credits.limit)
                    .filter(|(_, limit)| *limit > 0.0)
                    .map(|(used, limit)| (used / limit).clamp(0.0, 1.0) as f32),
                balance: credits.balance,
                used: credits.used,
                limit: credits.limit,
                unit: Some(credits.unit),
                resets_at: credits.resets_at,
                resets_estimated: credits.resets_estimated,
            });
            let existing = label.as_ref().and_then(|label| {
                account
                    .usage_reports
                    .iter()
                    .position(|report| report.account_label.as_ref() == Some(label))
            });
            let report = UsageReport {
                models: provider.models,
                provider_name: provider.provider_name,
                account_label: label,
                limits,
                extra_info: if provider.error {
                    vec![(USAGE_ERROR_KEY.into(), "Usage unavailable".into())]
                } else {
                    Vec::new()
                },
                banked_reset: existing.and_then(|i| account.usage_reports[i].banked_reset.clone()),
                identity,
                credits,
            };
            if let Some(index) = existing {
                account.usage_reports[index] = report;
            } else {
                account.usage_reports.push(report);
            }
        }
    }
    for account in &mut accounts {
        account.limits = match account.usage_reports.as_slice() {
            [report] => report.limits.clone(),
            _ => Vec::new(),
        };
    }
    accounts
}

fn remote_reset_in(timestamp: &str) -> Option<String> {
    let at = chrono::DateTime::parse_from_rfc3339(timestamp).ok()?;
    let minutes = (at.timestamp() - chrono::Utc::now().timestamp()).max(0) / 60;
    let days = minutes / 1440;
    let hours = minutes % 1440 / 60;
    let minutes = minutes % 60;
    Some(if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    })
}

/// The official offline OpenCode Go usage: a provider-level aggregate with no
/// windows, and two named API keys with three windows each. `xenking` has spent
/// its month, `oliviadilan` has not. Accounts and the sidebar both read it.
pub fn offline_opencode_go_reports() -> Vec<UsageReport> {
    let window = |name: &str, used: f32, reset: &str| UsageLimit {
        name: name.into(),
        usage_percent: used,
        reset_in: Some(reset.into()),
    };
    let key = |label: &str, windows: [(f32, &str); 3]| UsageReport {
        models: None,
        identity: None,
        credits: None,
        provider_name: format!("OpenCode Go (API key) [{label}]"),
        account_label: None,
        limits: ["Rolling window", "Weekly window", "Monthly window"]
            .into_iter()
            .zip(windows)
            .map(|(name, (used, reset))| window(name, used, reset))
            .collect(),
        banked_reset: None,
        extra_info: vec![("Key status".into(), "valid".into())],
    };
    vec![
        UsageReport {
            models: None,
            identity: None,
            credits: None,
            provider_name: "OpenCode Go (API key)".into(),
            account_label: None,
            limits: Vec::new(),
            banked_reset: None,
            extra_info: Vec::new(),
        },
        key(
            "xenking",
            [(0., "4h 59m"), (0., "6d 16h"), (100., "7d 22h")],
        ),
        key(
            "oliviadilan",
            [(30., "1h 49m"), (12., "6d 16h"), (66., "22d 7h")],
        ),
    ]
}

/// An RFC3339 timestamp `days` from now, for offline fixtures that must keep
/// reading as a near-term expiry.
fn fixture_expiry(days: u64) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
        + days * 86_400;
    // Civil date from days since the epoch (Howard Hinnant's algorithm).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T00:00:00Z")
}

/// Parse the complete CLI catalog, with connected providers first.
pub fn parse(json: &str) -> Option<Vec<Account>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let providers = value.get("providers")?.as_array()?;
    let mut accounts: Vec<Account> = providers
        .iter()
        .filter_map(|provider| {
            let text = |key: &str| {
                provider
                    .get(key)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            let account = Account {
                id: text("id"),
                display_name: text("display_name"),
                status: text("status"),
                auth_kind: text("auth_kind"),
                method: text("method"),
                usage_reports: Vec::new(),
                limits: Vec::new(),
            };
            (!account.id.is_empty()).then_some(account)
        })
        .collect();
    accounts.sort_by_key(|account| !account.available());
    Some(accounts)
}

#[cfg(any(test, feature = "test-support"))]
pub fn merge_usage_for_tests(accounts: &mut [Account], json: &str) {
    merge_usage(accounts, json)
}

/// Merge the usage command's provider reports into the canonical auth rows.
/// The usage schema predates stable provider ids, so names are normalized here.
fn merge_usage(accounts: &mut [Account], json: &str) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return;
    };
    let Some(providers) = value.get("providers").and_then(|value| value.as_array()) else {
        return;
    };

    for provider in providers {
        let Some(provider_name) = provider
            .get("provider_name")
            .and_then(|value| value.as_str())
        else {
            continue;
        };
        // Two services can share a name prefix (`OpenCode Zen`, `OpenCode Go`):
        // among the accounts that match, the one whose own name opens the
        // report's (the longest such name) wins, so a sibling listed first
        // never takes the reading.
        let lower = provider_name.to_ascii_lowercase();
        let named_len = |account: &Account| {
            let display = account.display_name.to_ascii_lowercase();
            if lower.starts_with(&display) {
                display.len()
            } else {
                0
            }
        };
        let Some(index) = accounts
            .iter()
            .enumerate()
            .filter(|(_, account)| usage_provider_matches(account, provider_name))
            .min_by_key(|(_, account)| std::cmp::Reverse(named_len(account)))
            .map(|(index, _)| index)
        else {
            continue;
        };
        let account = &mut accounts[index];
        let extra_info: Vec<(String, String)> = provider
            .get("extra_info")
            .and_then(|value| value.as_array())
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let pair = entry.as_array()?;
                Some((
                    pair.first()?.as_str()?.to_owned(),
                    pair.get(1)?.as_str()?.to_owned(),
                ))
            })
            .collect();
        let identity = provider.get("account").and_then(LoginIdentity::parse);
        let account_label = extra_info
            .iter()
            .find(|(key, _)| key == "Account label")
            .map(|(_, value)| value.clone())
            .or_else(|| identity.as_ref().map(|identity| identity.label.clone()));
        let mut extra_info: Vec<_> = extra_info
            .into_iter()
            .filter(|(key, _)| key != "Account label")
            .collect();
        // Keep why quota is missing so the footer can say so honestly.
        if let Some(error) = provider.get("error").and_then(|value| value.as_str()) {
            extra_info.push((USAGE_ERROR_KEY.into(), error.trim().to_owned()));
        }
        account.usage_reports.push(UsageReport {
            models: provider.get("models").and_then(|value| value.as_bool()),
            identity,
            credits: provider.get("credits").and_then(Credits::parse),
            provider_name: provider_name.to_owned(),
            account_label,
            banked_reset: provider.get("banked_reset").and_then(BankedReset::parse),
            limits: Vec::new(),
            extra_info,
        });
        let limits: Vec<_> = provider
            .get("limits")
            .and_then(|value| value.as_array())
            .into_iter()
            .flatten()
            .filter_map(|limit| {
                Some(UsageLimit {
                    name: limit.get("name")?.as_str()?.to_owned(),
                    usage_percent: limit.get("usage_percent")?.as_f64()? as f32,
                    reset_in: limit
                        .get("reset_in")
                        .and_then(|value| value.as_str())
                        .map(str::to_owned),
                })
            })
            .collect();
        account.usage_reports.last_mut().unwrap().limits = limits.clone();
        account.limits.extend(limits);
    }
}

fn usage_provider_matches(account: &Account, provider_name: &str) -> bool {
    let name = provider_name.to_ascii_lowercase();
    match account.id.as_str() {
        "claude" => name.starts_with("anthropic (claude)") || name.starts_with("anthropic - "),
        "anthropic-api" => name.starts_with("anthropic api"),
        "openai" => name.starts_with("openai (chatgpt)") || name.starts_with("openai - "),
        "openai-api" => name.starts_with("openai api"),
        "jcode" => name.starts_with("jcode subscription"),
        id => {
            let id = id.replace(['-', '_'], " ");
            name == id || name.starts_with(&format!("{id} "))
        }
    }
}

/// The provider's logo, tinted at paint time by the element's text color.
/// Logos are vendored from lobehub's MIT-licensed icon set (see
/// assets/icons/LICENSE); providers without a recognizable mark fall back to
/// a lettermark drawn by the caller. OpenCode's own mark is a bare frame that
/// reads as a missing glyph at 12px, so it takes the lettermark too.
pub fn logo(provider_id: &str) -> Option<&'static [u8]> {
    macro_rules! icon {
        ($name:literal) => {
            Some(include_bytes!(concat!("../../../assets/icons/", $name, ".svg")) as &'static [u8])
        };
    }
    match provider_id {
        "claude" => icon!("claude"),
        "jcode" => icon!("jcode"),
        "anthropic-api" => icon!("anthropic"),
        "openai" | "openai-api" | "openai-compatible" => icon!("openai"),
        "gemini" | "gemini-api" => icon!("gemini"),
        "google" => icon!("google"),
        "copilot" => icon!("githubcopilot"),
        "openrouter" => icon!("openrouter"),
        "bedrock" => icon!("bedrock"),
        "azure" => icon!("azure"),
        "cursor" => icon!("cursor"),
        "antigravity" => icon!("antigravity"),
        "grok-build" => icon!("grok"),
        "xai" => icon!("xai"),
        "mistral" => icon!("mistral"),
        "deepseek" => icon!("deepseek"),
        "moonshotai" | "kimi" => icon!("moonshot"),
        "zai" => icon!("zhipu"),
        "alibaba-coding-plan" => icon!("qwen"),
        "groq" => icon!("groq"),
        "perplexity" => icon!("perplexity"),
        "huggingface" => icon!("huggingface"),
        "togetherai" => icon!("together"),
        "deepinfra" => icon!("deepinfra"),
        "cerebras" => icon!("cerebras"),
        "minimax" => icon!("minimax"),
        "nvidia-nim" => icon!("nvidia"),
        "fireworks" => icon!("fireworks"),
        "baseten" => icon!("baseten"),
        "lmstudio" => icon!("lmstudio"),
        "ollama" => icon!("ollama"),
        _ => None,
    }
}

/// Provider display name without redundant credential words. The runtime may
/// report a canonical id (`anthropic`, `claude-api`) or a display name that
/// already names the method (`Anthropic API`). The method pill says how you
/// are signed in, so the provider half stays a plain brand name.
pub fn pretty_provider_name(provider: &str) -> String {
    let lower = provider.to_ascii_lowercase();
    let base = lower
        .trim_end_matches(" api key")
        .trim_end_matches(" api")
        .trim_end_matches(" oauth")
        .trim_end_matches("-api-key")
        .trim_end_matches("-api")
        .trim_end_matches("-oauth")
        .trim_end_matches("-key");
    match base {
        "anthropic" | "claude" => "Anthropic".into(),
        "openai" | "chatgpt" => "OpenAI".into(),
        "openrouter" => "OpenRouter".into(),
        "opencode" | "opencode-zen" | "zen" => "OpenCode Zen".into(),
        "opencode-go" | "opencodego" => "OpenCode Go".into(),
        "copilot" | "github copilot" | "github-copilot" => "Copilot".into(),
        "gemini" | "google" | "code-assist" => "Gemini".into(),
        "antigravity" => "Antigravity".into(),
        "cursor" => "Cursor".into(),
        "bedrock" | "aws bedrock" | "aws-bedrock" => "Bedrock".into(),
        "xai" | "grok" => "xAI".into(),
        "jcode" => "Jcode".into(),
        _ => {
            // Keep unknown names readable, but drop the credential suffix.
            let len = base.len().min(provider.len());
            let kept = provider[..len].trim();
            if kept.is_empty() {
                provider.to_string()
            } else {
                kept.to_string()
            }
        }
    }
}

/// The lettermark for providers without a vendored logo.
pub fn lettermark(display_name: &str) -> String {
    display_name
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jcode_model_capability_is_distinct_from_account_availability() {
        for (field, expected) in [("true", true), ("false", false), ("null", false)] {
            let mut accounts = parse(r#"{"providers":[{"id":"jcode","display_name":"Jcode Subscription","status":"available"},{"id":"cerebras","display_name":"cerebras","status":"available"}]}"#).unwrap();
            merge_usage(
                &mut accounts,
                &format!(
                    r#"{{"providers":[{{"provider_name":"Jcode Subscription","models":{field}}}]}}"#
                ),
            );
            let jcode = &accounts[0];
            assert!(jcode.available());
            assert_eq!(jcode.is_llm_provider(), expected, "models={field}");
            assert!(accounts[1].is_llm_provider());
        }
        let mut accounts = parse(r#"{"providers":[{"id":"jcode","display_name":"Jcode Subscription","status":"available"}]}"#).unwrap();
        assert!(!accounts[0].is_llm_provider());
        merge_usage(
            &mut accounts,
            r#"{"providers":[{"provider_name":"Jcode Subscription","error":"unavailable"}]}"#,
        );
        assert!(!accounts[0].is_llm_provider());
        assert!(accounts[0].available());
    }

    #[test]
    fn unreadable_credit_summary_is_unknown_even_if_provider_marks_it_known() {
        let value =
            serde_json::json!({"state":"known", "summary":"unknown", "used":0, "limit":100});
        let credits = Credits::parse(&value).unwrap();
        assert!(!credits.known);
        assert_eq!(credits.used_fraction, None);
    }

    #[test]
    fn cursor_team_report_keeps_windows_and_credit_summary() {
        let mut accounts = parse(
            r#"{"providers":[{"id":"cursor","display_name":"Cursor","status":"available"}]}"#,
        )
        .unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[{"provider_name":"Cursor Team","limits":[{"name":"Included","usage_percent":38.0,"reset_in":"20d"}],"credits":{"state":"known","summary":"$12.00 of $50.00 used","used":12.0,"limit":50.0}}]}"#,
        );
        let report = accounts[0].active_report().unwrap();
        assert_eq!(report.limits[0].usage_percent, 38.0);
        assert_eq!(report.limits[0].reset_in.as_deref(), Some("20d"));
        assert_eq!(
            report.credits.as_ref().unwrap().summary,
            "$12.00 of $50.00 used"
        );
    }

    #[test]
    fn structured_identity_selects_active_login_without_legacy_labels() {
        let mut accounts = parse(
            r#"{"providers":[{"id":"openai","display_name":"OpenAI","status":"available"}]}"#,
        )
        .unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"OpenAI (ChatGPT)","account":{"label":"work","display_name":"Work","kind":"credits","active":true},"limits":[]},
            {"provider_name":"OpenAI (ChatGPT)","account":{"label":"personal","display_name":"Personal","kind":"subscription","active":false},"limits":[]}
        ]}"#,
        );
        assert_eq!(
            accounts[0]
                .active_report()
                .unwrap()
                .account_label
                .as_deref(),
            Some("work")
        );
    }

    #[test]
    fn remote_jcode_model_capability_controls_only_provider_visibility() {
        for (field, expected) in [
            (r#", "models": true"#, true),
            (r#", "models": false"#, false),
            ("", false),
        ] {
            let json = format!(
                r#"{{"provider_name":"Jcode Subscription", "limits":[], "account":null, "credits":null, "error":false{field}}}"#
            );
            let report: jcode_sdk::api::RemoteProviderUsage = serde_json::from_str(&json).unwrap();
            let accounts = from_remote_usage(Vec::new(), Vec::new(), Some(vec![report]));
            let jcode = accounts
                .iter()
                .find(|account| account.id == "jcode")
                .unwrap();
            assert!(jcode.available());
            assert_eq!(jcode.is_llm_provider(), expected, "{field}");
        }
    }

    #[test]
    fn remote_usage_keeps_logins_separate_and_unknown_windows_absent() {
        let sample = |label: &str, ratio: Option<f32>| jcode_sdk::api::AccountUsageSnapshot {
            label: label.into(),
            email: None,
            exhausted: false,
            primary_label: None,
            five_hour_ratio: ratio,
            five_hour_resets_at: None,
            secondary_label: None,
            seven_day_ratio: None,
            seven_day_resets_at: None,
            resets_at: None,
            error: None,
            additional_windows: Vec::new(),
            banked_resets: None,
            banked_usable: None,
            banked_cached_source: None,
            banked_expires_at: None,
            banked_next_at: None,
        };
        let accounts = from_remote_usage(
            vec![sample("work", Some(0.4)), sample("other", None)],
            vec![],
            None,
        );
        assert_eq!(accounts.len(), 1);
        let reports = &accounts[0].usage_reports;
        assert_eq!(reports[0].account_label.as_deref(), Some("work"));
        assert_eq!(reports[0].limits[0].usage_percent, 40.0);
        assert_eq!(reports[1].account_label.as_deref(), Some("other"));
        assert!(reports[1].limits.is_empty());
    }

    #[test]
    fn remote_provider_usage_preserves_cursor_and_labelled_enterprise_credits() {
        let provider =
            |name: &str, id: &str, label: &str, balance: f64| jcode_sdk::api::RemoteProviderUsage {
                models: None,
                provider_name: name.into(),
                limits: vec![jcode_sdk::api::RemoteUsageLimit {
                    name: "monthly".into(),
                    usage_percent: 20.0,
                    resets_at: None,
                }],
                account: Some(jcode_base::usage::AccountIdentity {
                    provider: id.into(),
                    label: label.into(),
                    display_name: label.into(),
                    kind: jcode_base::usage::CredentialKind::Credits,
                    ..Default::default()
                }),
                credits: Some(jcode_base::usage::CreditsReport {
                    state: jcode_base::usage::CreditsState::Known,
                    balance: Some(balance),
                    ..Default::default()
                }),
                error: false,
            };
        let accounts = from_remote_usage(
            vec![],
            vec![],
            Some(vec![
                provider("Cursor", "cursor", "work", 12.0),
                provider("Anthropic (Claude)", "claude", "enterprise", 75.0),
            ]),
        );
        let cursor = accounts
            .iter()
            .find(|account| account.id == "cursor")
            .expect("cursor");
        assert_eq!(cursor.usage_reports.len(), 1);
        assert_eq!(
            cursor.usage_reports[0].identity.as_ref().unwrap().label,
            "work"
        );
        assert!(
            cursor.usage_reports[0]
                .credits
                .as_ref()
                .unwrap()
                .summary
                .contains("12")
        );
        let enterprise = accounts
            .iter()
            .find(|account| account.id == "claude")
            .unwrap();
        assert_eq!(
            enterprise.usage_reports[0].identity.as_ref().unwrap().label,
            "enterprise"
        );
        assert!(
            enterprise.usage_reports[0]
                .credits
                .as_ref()
                .unwrap()
                .summary
                .contains("75")
        );
    }

    fn credits(
        used: Option<f64>,
        limit: Option<f64>,
        resets_at: Option<&str>,
        estimated: bool,
    ) -> Credits {
        let json = serde_json::json!({
            "state": "known", "unit": "usd", "summary": "x",
            "used": used, "limit": limit, "resets_at": resets_at, "resets_estimated": estimated,
        });
        Credits::parse(&json).expect("credits")
    }

    #[test]
    fn a_credit_account_with_spend_and_allowance_has_a_bar_and_a_reset() {
        let meter = credits(
            Some(59.78),
            Some(700.0),
            Some("2999-01-01T00:00:00Z"),
            false,
        )
        .meter()
        .expect("meter");
        assert!((meter.fraction - 59.78 / 700.0).abs() < 1e-4);
        assert_eq!(meter.reading, "$59.78 of $700.00 used");
        let reset = meter.reset.expect("reset");
        assert!(
            reset.starts_with("resets in ") && !reset.contains('~'),
            "{reset}"
        );
    }

    #[test]
    fn a_credit_meter_keeps_the_balance_beside_the_spend() {
        let json = serde_json::json!({
            "state": "known", "unit": "credits", "balance": 48031.65, "used": 1968.35,
            "limit": 50000, "resets_at": "2999-01-01T00:00:00Z", "resets_estimated": true,
            "summary": "48031.65 credits left · 1968.35 of 50000 credits used",
        });
        let meter = Credits::parse(&json)
            .expect("credits")
            .meter()
            .expect("meter");
        assert_eq!(
            meter.reading,
            "48031.65 credits left · 1968.35 of 50000.00 credits used"
        );
        assert!(meter.reset.expect("reset").starts_with("resets in ~"));
    }

    #[test]
    fn a_dollar_meter_keeps_its_stated_balance_too() {
        let json = serde_json::json!({
            "state": "known", "unit": "usd", "balance": 130.05, "used": 19.95, "limit": 150,
            "summary": "$130.05 left · $19.95 of $150.00 used",
        });
        let meter = Credits::parse(&json)
            .expect("credits")
            .meter()
            .expect("meter");
        assert_eq!(meter.reading, "$130.05 left · $19.95 of $150.00 used");
    }

    #[test]
    fn monthly_budget_uses_cap_remaining_and_a_single_reading() {
        let json = serde_json::json!({
            "state": "known", "unit": "credits", "balance": 50000, "used": 5952.86,
            "limit": 50000, "resets_at": "2999-01-01T00:00:00Z", "resets_estimated": true,
            "summary": "50000 credits left · 5952.86 of 50000 credits used",
        });
        let meter = Credits::parse(&json).unwrap().monthly_meter().unwrap();
        assert_eq!(meter.reading, "44,047 of 50,000 credits left");
        assert!((meter.fraction - 5952.86 / 50000.).abs() < 1e-4);
        assert!(meter.reset.unwrap().starts_with("resets in ~"));

        let cursor = credits(Some(126.88), Some(700.), None, false)
            .monthly_meter()
            .unwrap();
        assert_eq!(cursor.reading, "$573.12 of $700 left");
        assert_eq!(cursor.reset, None);
        assert_eq!(credits(Some(5.0), None, None, false).monthly_meter(), None);
    }

    #[test]
    fn an_estimated_reset_is_marked_approximate() {
        let meter = credits(Some(19.95), Some(150.0), Some("2999-01-01T00:00:00Z"), true)
            .meter()
            .expect("meter");
        assert!(meter.reset.expect("reset").starts_with("resets in ~"));
    }

    #[test]
    fn spend_without_an_allowance_or_an_unreadable_reset_has_no_bar_or_countdown() {
        assert_eq!(credits(Some(5.0), None, None, false).meter(), None);
        assert_eq!(credits(None, Some(10.0), None, false).meter(), None);
        let no_reset = credits(Some(5.0), Some(10.0), Some("soon"), false)
            .meter()
            .unwrap();
        assert_eq!(no_reset.reset, None);
        let passed = credits(Some(5.0), Some(10.0), Some("2020-01-01T00:00:00Z"), false)
            .meter()
            .unwrap();
        assert_eq!(passed.reset.as_deref(), Some("resets now"));
    }

    #[test]
    fn remote_business_credits_never_take_personal_windows_or_other_provider_balances() {
        let oauth: jcode_sdk::api::AccountUsageSnapshot =
            serde_json::from_value(serde_json::json!({
                "label":"personal", "email":null, "exhausted":false,
                "primary_label":null,"five_hour_ratio":null,
                "secondary_label":"7-day window","seven_day_ratio":0.47,
                "resets_at":null,"error":null
            }))
            .unwrap();
        let report = |provider: &str, label: &str, balance: f64, resets_at: &str, limits| {
            jcode_sdk::api::RemoteProviderUsage {
                models: None,
                provider_name: "OpenAI (ChatGPT)".into(),
                limits,
                account: Some(jcode_base::usage::AccountIdentity {
                    provider: provider.into(),
                    label: label.into(),
                    display_name: label.into(),
                    kind: jcode_base::usage::CredentialKind::Credits,
                    ..Default::default()
                }),
                credits: Some(jcode_base::usage::CreditsReport {
                    state: jcode_base::usage::CreditsState::Known,
                    balance: Some(balance),
                    resets_at: Some(resets_at.into()),
                    ..Default::default()
                }),
                error: false,
            }
        };
        let accounts = from_remote_usage(
            vec![],
            vec![oauth],
            Some(vec![
                report(
                    "openai",
                    "personal",
                    5.0,
                    "2027-01-01T00:00:00Z",
                    vec![jcode_sdk::api::RemoteUsageLimit {
                        name: "7-day window".into(),
                        usage_percent: 47.0,
                        resets_at: None,
                    }],
                ),
                report("openai", "business", 75.0, "2027-02-01T00:00:00Z", vec![]),
                report("cursor", "business", 12.0, "2027-03-01T00:00:00Z", vec![]),
            ]),
        );
        let openai = accounts
            .iter()
            .find(|account| account.id == "openai")
            .unwrap();
        let personal = openai
            .usage_reports
            .iter()
            .find(|report| report.account_label.as_deref() == Some("personal"))
            .unwrap();
        let business = openai
            .usage_reports
            .iter()
            .find(|report| report.account_label.as_deref() == Some("business"))
            .unwrap();
        assert_eq!(personal.limits[0].usage_percent, 47.0);
        assert!(business.limits.is_empty());
        assert!(
            openai.limits.is_empty(),
            "multiple login windows cannot be flattened into one account"
        );
        assert_eq!(
            personal.credits.as_ref().unwrap().resets_at.as_deref(),
            Some("2027-01-01T00:00:00Z")
        );
        assert_eq!(
            business.credits.as_ref().unwrap().resets_at.as_deref(),
            Some("2027-02-01T00:00:00Z")
        );
        assert!(business.credits.as_ref().unwrap().summary.contains("75"));
        let cursor = accounts
            .iter()
            .find(|account| account.id == "cursor")
            .unwrap();
        assert_eq!(
            cursor.usage_reports[0]
                .credits
                .as_ref()
                .unwrap()
                .resets_at
                .as_deref(),
            Some("2027-03-01T00:00:00Z")
        );
        assert!(
            cursor.usage_reports[0]
                .credits
                .as_ref()
                .unwrap()
                .summary
                .contains("12")
        );
    }

    #[test]
    fn local_credits_preserve_billing_period_end() {
        let credits = Credits::parse(&serde_json::json!({
            "state":"known", "unit":"credits", "summary":"$40", "balance":0.0, "used":20.0, "limit":60.0,
            "resets_at":"2027-04-01T00:00:00Z"
        }))
        .unwrap();
        assert_eq!(credits.resets_at.as_deref(), Some("2027-04-01T00:00:00Z"));
        assert_eq!(
            (credits.balance, credits.used, credits.limit),
            (Some(0.0), Some(20.0), Some(60.0))
        );
        assert_eq!(credits.unit, Some(jcode_base::usage::CreditUnit::Credits));
    }

    #[test]
    fn remote_subscription_cursor_and_business_keep_separate_billing_caps() {
        let provider = |id: &str,
                        label: &str,
                        kind: jcode_base::usage::CredentialKind,
                        unit: jcode_base::usage::CreditUnit,
                        balance,
                        used,
                        limit,
                        windows| {
            jcode_sdk::api::RemoteProviderUsage {
                models: None,
                provider_name: id.into(),
                limits: windows,
                account: Some(jcode_base::usage::AccountIdentity {
                    provider: id.into(),
                    label: label.into(),
                    display_name: label.into(),
                    kind,
                    ..Default::default()
                }),
                credits: Some(jcode_base::usage::CreditsReport {
                    state: jcode_base::usage::CreditsState::Known,
                    unit,
                    balance,
                    used,
                    limit,
                    resets_at: Some("2026-12-01T00:00:00Z".into()),
                    ..Default::default()
                }),
                error: false,
            }
        };
        let accounts = from_remote_usage(
            vec![],
            vec![],
            Some(vec![
                provider(
                    "openai",
                    "business",
                    jcode_base::usage::CredentialKind::Credits,
                    jcode_base::usage::CreditUnit::Credits,
                    Some(0.0),
                    Some(125.5),
                    Some(2500.0),
                    vec![],
                ),
                provider(
                    "cursor",
                    "team",
                    jcode_base::usage::CredentialKind::Subscription,
                    jcode_base::usage::CreditUnit::Usd,
                    None,
                    Some(2.25),
                    Some(90.0),
                    vec![jcode_sdk::api::RemoteUsageLimit {
                        name: "monthly".into(),
                        usage_percent: 0.6,
                        resets_at: None,
                    }],
                ),
            ]),
        );
        let business = &accounts
            .iter()
            .find(|a| a.id == "openai")
            .unwrap()
            .usage_reports[0];
        let credits = business.credits.as_ref().unwrap();
        assert!(business.limits.is_empty());
        assert_eq!(
            (credits.balance, credits.used, credits.limit),
            (Some(0.0), Some(125.5), Some(2500.0))
        );
        assert_eq!(credits.cap_remaining(), Some(2374.5));
        assert_eq!(
            credits.monthly_meter().unwrap().reading,
            "2,374 of 2,500 credits left"
        );
        assert_eq!(credits.unit, Some(jcode_base::usage::CreditUnit::Credits));
        assert_eq!(credits.resets_at.as_deref(), Some("2026-12-01T00:00:00Z"));
        let cursor = &accounts
            .iter()
            .find(|a| a.id == "cursor")
            .unwrap()
            .usage_reports[0];
        assert_eq!(
            cursor.identity.as_ref().unwrap().kind,
            LoginKind::Subscription
        );
        assert_eq!(cursor.limits[0].usage_percent, 0.6);
        let credits = cursor.credits.as_ref().unwrap();
        assert_eq!((credits.used, credits.limit), (Some(2.25), Some(90.0)));
        assert_eq!(credits.unit, Some(jcode_base::usage::CreditUnit::Usd));
        assert_eq!(credits.resets_at.as_deref(), Some("2026-12-01T00:00:00Z"));
    }

    /// `OpenCode Go (API key)` also opens with `opencode `, the Zen account's
    /// id: with both logged in and Zen listed first, Go's windows used to land
    /// on Zen and Go showed nothing.
    #[test]
    fn a_sibling_service_never_takes_a_reading_named_for_another() {
        let mut accounts = parse(
            r#"{"providers":[
                {"id":"opencode","display_name":"OpenCode Zen","status":"available","auth_kind":"API key"},
                {"id":"opencode-go","display_name":"OpenCode Go","status":"available","auth_kind":"API key"}]}"#,
        )
        .unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[
                {"provider_name":"OpenCode Go (API key)","limits":[{"name":"Monthly window","usage_percent":100.0}],"extra_info":[],"error":null},
                {"provider_name":"OpenCode Zen (API key)","limits":[],"extra_info":[["Balance","$5.00"]],"error":null}]}"#,
        );
        let [zen, go] = &accounts[..] else {
            panic!("two accounts")
        };
        assert_eq!((zen.id.as_str(), zen.usage_reports.len()), ("opencode", 1));
        assert!(
            zen.limits.is_empty(),
            "Zen has no windows: {:?}",
            zen.limits
        );
        assert_eq!((go.id.as_str(), go.limits.len()), ("opencode-go", 1));
    }

    #[test]
    fn opencode_go_is_a_full_account_with_a_lettermark_and_quota_windows() {
        assert!(
            logo("opencode-go").is_none() && logo("opencode").is_none(),
            "OpenCode's bare frame reads as a missing glyph, so it takes the lettermark"
        );
        let mut accounts = parse(
            r#"{"providers":[{"id":"opencode-go","display_name":"OpenCode Go","status":"available",
                "method":"API key (`OPENCODE_GO_API_KEY`)","auth_kind":"API key"}]}"#,
        )
        .unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[{"provider_name":"OpenCode Go (API key)","limits":[
                {"name":"Rolling window","usage_percent":23.0,"reset_in":"4h"},
                {"name":"Weekly window","usage_percent":9.0,"reset_in":"1d"},
                {"name":"Monthly window","usage_percent":4.0,"reset_in":"30d"}
            ],"extra_info":[["Key status","valid"]],"error":null}]}"#,
        );
        let account = &accounts[0];
        assert_eq!(account.id, "opencode-go");
        assert!(account.available());
        assert_eq!(account.status_label(), "Connected");
        assert_eq!(account.usage_reports.len(), 1);
        let limits = account.active_limits().expect("quota windows attach");
        assert_eq!(limits.len(), 3);
        assert_eq!(limits[0].name, "Rolling window");
        assert_eq!(limits[0].usage_percent, 23.0);
        assert_eq!(limits[0].reset_in.as_deref(), Some("4h"));
    }

    #[test]
    fn recent_accounts_are_bounded_unique_and_stable() {
        let mut recent = Vec::new();
        for id in [
            "claude",
            "openai",
            "gemini",
            "openrouter",
            "gemini",
            "gemini",
        ] {
            record_use(&mut recent, id.into());
        }
        assert_eq!(recent, ["gemini", "openrouter", "openai"]);
    }

    #[test]
    fn credential_identity_distinguishes_oauth_from_api_keys() {
        assert_eq!(credential_id("anthropic", Some("oauth")), "claude");
        assert_eq!(credential_id("anthropic", Some("api key")), "anthropic-api");
        assert_eq!(credential_id("openai", Some("api key")), "openai-api");
        assert_eq!(credential_id("openai", Some("oauth")), "openai");
        assert_eq!(credential_id("openrouter", None), "openrouter");
        // The daemon reports display names, not canonical ids.
        assert_eq!(credential_id("Claude", Some("oauth")), "claude");
        assert_eq!(credential_id("Anthropic", Some("oauth")), "claude");
        assert_eq!(credential_id("Claude", Some("api key")), "anthropic-api");
        assert_eq!(credential_id("OpenAI", Some("oauth")), "openai");
        assert_eq!(credential_id("OpenRouter", None), "openrouter");
    }

    #[test]
    fn active_then_recent_then_available_and_expired() {
        let rows: Vec<_> = ["other", "expired", "recent", "active", "other2"]
            .into_iter()
            .map(|id| Account {
                id: id.into(),
                display_name: id.into(),
                status: if id == "expired" {
                    "expired"
                } else {
                    "available"
                }
                .into(),
                auth_kind: String::new(),
                method: String::new(),
                usage_reports: Vec::new(),
                limits: Vec::new(),
            })
            .collect();
        let recent = vec!["recent".into(), "active".into()];
        let ids: Vec<_> = ordered(&rows, Some("active"), &recent)
            .into_iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(ids, ["active", "recent", "other", "other2", "expired"]);
        let ids: Vec<_> = ordered(&rows, Some("unknown"), &[])
            .into_iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(ids, ["other", "recent", "active", "other2", "expired"]);
    }

    const SAMPLE: &str = r#"{
        "any_available": true,
        "providers": [
            {"id": "claude", "display_name": "Anthropic/Claude", "status": "expired",
             "method": "OAuth (expired)", "auth_kind": "OAuth", "recommended": true},
            {"id": "anthropic-api", "display_name": "Anthropic API", "status": "available",
             "method": "API key (`ANTHROPIC_API_KEY`)", "auth_kind": "API key"},
            {"id": "openrouter", "display_name": "OpenRouter", "status": "not_configured",
             "method": "not configured", "auth_kind": "API key"},
            {"id": "openai", "display_name": "OpenAI", "status": "available",
             "method": "OAuth", "auth_kind": "OAuth"}
        ]
    }"#;

    #[test]
    fn parse_keeps_all_providers_and_puts_available_first() {
        let accounts = parse(SAMPLE).expect("sample parses");
        assert_eq!(
            accounts
                .iter()
                .map(|account| account.id.as_str())
                .collect::<Vec<_>>(),
            vec!["anthropic-api", "openai", "claude", "openrouter"],
            "unconfigured and expired providers remain visible after connected ones"
        );
        assert!(accounts[0].available());
        assert_eq!(accounts[2].status, "expired");
        assert_eq!(accounts[2].auth_kind, "OAuth");
    }

    #[test]
    fn parse_rejects_garbage() {
        assert!(parse("not json").is_none());
        assert!(parse("{}").is_none());
    }

    #[test]
    fn signed_out_active_and_recent_accounts_do_not_split_connection_groups() {
        let accounts = parse(SAMPLE).unwrap();
        let rows = ordered(&accounts, Some("openrouter"), &["claude".into()]);
        assert_eq!(
            rows.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["anthropic-api", "openai", "openrouter", "claude"]
        );
    }

    #[test]
    fn labels_distinguish_login_key_expiry_and_unknown_status() {
        let mut account = parse(SAMPLE).unwrap().remove(0);
        for (status, kind, label) in [
            ("available", "OAuth", "Signed in"),
            ("available", "device code", "Signed in"),
            ("available", "API key", "Connected"),
            ("available", "local endpoint", "Connected"),
            ("expired", "OAuth", "Expired · sign in again"),
            ("not_configured", "OAuth", "Not signed in"),
            ("not_configured", "device code", "Not signed in"),
            ("not_configured", "API key", "Not configured"),
            ("not_configured", "local endpoint", "Not configured"),
            ("new-status", "OAuth", "Status unknown"),
        ] {
            account.status = status.into();
            account.auth_kind = kind.into();
            assert_eq!(account.status_label(), label);
        }
    }

    #[test]
    fn completely_unconfigured_catalog_is_not_an_empty_account_list() {
        let accounts = parse(
            r#"{"providers":[
            {"id":"openai","status":"not_configured","auth_kind":"OAuth"},
            {"id":"ollama","status":"not_configured","auth_kind":"local endpoint"},
            {"id":"future-provider","status":"unknown"}, {}
        ]}"#,
        )
        .unwrap();
        assert_eq!(accounts.len(), 3);
        assert!(accounts.iter().all(|a| !a.available()));
        assert!(!accounts[0].shows_oauth_history());
    }

    #[test]
    fn oauth_history_preserves_each_label_and_report_without_summing() {
        let mut accounts = parse(SAMPLE).unwrap();
        accounts.extend(parse(r#"{"providers":[{"id":"openai-api","display_name":"OpenAI API","status":"available","auth_kind":"API key"}]}"#).unwrap());
        merge_usage(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"OpenAI - personal (p***l@example.com) ✦","limits":[],"extra_info":[
                ["Account label","personal"],["Today","10 input · ~$0.01"],["Lifetime","100 input · ~$0.10"]
            ]},
            {"provider_name":"OpenAI - work (w***k@example.com)","extra_info":[
                ["Account label","work"],["Today","20 input · ~$0.02"],["Lifetime","200 input · ~$0.20"],
                ["Coverage","Recorded history only"], ["invalid"], null, [123,"bad"]
            ]},
            {"provider_name":"OpenAI API","extra_info":[["Today","999 API-key tokens"]]}
        ]}"#,
        );
        let openai = accounts
            .iter()
            .find(|account| account.id == "openai")
            .unwrap();
        assert!(openai.shows_oauth_history());
        assert_eq!(openai.usage_reports.len(), 2);
        let personal = &openai.usage_reports[0];
        let work = &openai.usage_reports[1];
        assert_eq!(personal.account_label.as_deref(), Some("personal"));
        assert_eq!(
            personal.title(),
            "OpenAI - personal (p***l@example.com) ✦ · personal"
        );
        assert_eq!(
            personal.extra_info[0],
            ("Today".into(), "10 input · ~$0.01".into())
        );
        assert_eq!(work.account_label.as_deref(), Some("work"));
        assert_eq!(work.extra_info.len(), 3);
        assert_eq!(
            work.extra_info[1],
            ("Lifetime".into(), "200 input · ~$0.20".into())
        );
        assert!(
            accounts
                .iter()
                .filter(|account| !matches!(account.id.as_str(), "openai" | "openai-api"))
                .all(|account| account.usage_reports.is_empty())
        );
        let api = accounts
            .iter()
            .find(|account| account.id == "openai-api")
            .unwrap();
        assert!(!api.shows_oauth_history());
        assert_eq!(api.usage_reports.len(), 1);
        assert_eq!(api.usage_reports[0].extra_info[0].1, "999 API-key tokens");
    }

    #[test]
    fn oauth_history_retains_no_data_and_accepts_older_reports() {
        let mut accounts = parse(SAMPLE).unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"OpenAI (ChatGPT) empty","extra_info":[
                ["Today","No recorded usage"],["Lifetime","No recorded usage"]
            ]},
            {"provider_name":"OpenAI (ChatGPT) older","limits":[]}
        ]}"#,
        );
        let openai = accounts
            .iter()
            .find(|account| account.id == "openai")
            .unwrap();
        assert_eq!(openai.usage_reports[0].extra_info[0].1, "No recorded usage");
        assert_eq!(openai.usage_reports[0].title(), "OpenAI (ChatGPT) empty");
        assert!(openai.usage_reports[1].extra_info.is_empty());
        assert!(USAGE_ESTIMATE_NOTE.contains("not your ChatGPT bill"));
        assert!(USAGE_ESTIMATE_NOTE.contains("local midnight"));
    }

    #[test]
    fn imported_saved_grants_are_not_a_live_session_offer() {
        let reset = BankedReset::parse(&serde_json::json!({
            "provider": "claude", "account_label": "claude-otter",
            "available_count": 1, "usable_count": 1, "cached_source": "imported",
            "session_reset_available": false, "limit_reached": false,
            "grants": [{"status": "redeemed"}, {"status": "available"}]
        }))
        .unwrap();
        assert!(!reset.offerable());
        assert_eq!(reset.inactive_reason(), Some("Session reset unavailable"));
        assert_eq!(reset.account_label.as_deref(), Some("claude-otter"));
        let mut live = reset.clone();
        live.session_reset_available = Some(true);
        assert_eq!(live.inactive_reason(), Some("Session limit not reached"));
        live.limit_reached = true;
        assert!(live.offerable());
        assert_eq!(live.inactive_reason(), None);
        let mut unknown = reset;
        unknown.session_reset_available = None;
        unknown.limit_reached = true;
        assert!(!unknown.offerable());
        assert_eq!(
            unknown.inactive_reason(),
            Some("Session reset availability unknown")
        );
    }

    #[test]
    fn claude_banked_reset_below_wall_is_informational_only() {
        let mut reset = BankedReset {
            provider: ResetProvider::Claude,
            account_label: Some("work".into()),
            available_count: 1,
            usable_count: None,
            expires_at: None,
            cached_source: None,
            session_reset_available: None,
            limit_reached: false,
            next_available_at: None,
        };
        assert!(!reset.offerable());
        reset.limit_reached = true;
        assert!(reset.offerable());
        reset.available_count = 0;
        assert!(!reset.offerable());
        reset.available_count = 2;
        reset.limit_reached = true;
        reset.session_reset_available = Some(false);
        assert!(
            !reset.offerable(),
            "saved grants cannot offer a session reset"
        );
        reset.available_count = 0;
        reset.session_reset_available = Some(true);
        assert!(
            reset.offerable(),
            "session offer is independent of saved grants"
        );
    }

    #[test]
    fn banked_resets_merge_per_login_and_only_redeemable_ones_are_offered() {
        let mut accounts = parse(SAMPLE).unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[
                {"provider_name":"OpenAI - work","limits":[],"extra_info":[["Account label","work"]],
                 "banked_reset":{"provider":"openai","account_label":"work","available_count":2,"limit_reached":true}},
                {"provider_name":"OpenAI - personal","limits":[],
                 "banked_reset":{"provider":"openai","account_label":"personal","available_count":1,"limit_reached":false}},
                {"provider_name":"OpenAI - broken","limits":[],"banked_reset":{"provider":"mystery","available_count":1}},
                {"provider_name":"Anthropic (Claude)","limits":[],
                 "banked_reset":{"provider":"claude","account_label":null,"available_count":0,"limit_reached":true,
                                 "next_available_at":"2099-01-08T00:00:00Z"}}
            ]}"#,
        );
        let openai = accounts
            .iter()
            .find(|account| account.id == "openai")
            .unwrap();
        let offered: Vec<_> = openai.offerable_resets().collect();
        assert_eq!(
            offered.len(),
            1,
            "unbound limits and unknown providers are not offered"
        );
        assert_eq!(offered[0].account_label.as_deref(), Some("work"));
        assert_eq!(offered[0].provider, ResetProvider::OpenAi);
        assert!(openai.usage_reports[2].banked_reset.is_none());
        let claude = accounts
            .iter()
            .find(|account| account.id == "claude")
            .unwrap();
        let spent = claude.usage_reports[0].banked_reset.as_ref().unwrap();
        assert!(!spent.offerable());
        assert_eq!(
            spent.next_available_at.as_deref(),
            Some("2099-01-08T00:00:00Z")
        );
    }

    #[test]
    fn each_login_keeps_its_own_identity_credits_and_resets() {
        let mut accounts =
            parse(r#"{"providers":[{"id":"claude","status":"available"}]}"#).unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"Anthropic - team · Max 20x ✦","limits":[{"name":"5-hour window","usage_percent":41.0}],
             "extra_info":[["Account label","claude-otter"]],
             "banked_reset":{"provider":"claude","account_label":"claude-otter","available_count":2,"usable_count":1,"expires_at":"2099-01-01T00:00:00Z"},
             "account":{"label":"claude-otter","display_name":"team · Max 20x","kind":"subscription","active":true}},
            {"provider_name":"Anthropic - ent · Enterprise","limits":[],
             "extra_info":[["Account label","claude-panda"]],
             "credits":{"state":"known","unit":"usd","balance":194.13,"used":105.87,"limit":300.0,"summary":"$194.13 left","unlimited":false},
             "account":{"label":"claude-panda","display_name":"ent · Enterprise","kind":"credits"}}
        ]}"#,
        );
        let claude = &accounts[0];
        assert_eq!(claude.usage_reports.len(), 2);
        let team = &claude.usage_reports[0];
        assert_eq!(
            team.identity.as_ref().unwrap().display_name,
            "team · Max 20x"
        );
        assert!(team.identity.as_ref().unwrap().active);
        assert_eq!(team.banked_reset.as_ref().unwrap().available_count, 2);
        assert!(team.credits.is_none());
        let ent = &claude.usage_reports[1];
        assert_eq!(ent.identity.as_ref().unwrap().kind, LoginKind::Credits);
        assert!(ent.banked_reset.is_none(), "resets never cross logins");
        let credits = ent.credits.as_ref().unwrap();
        assert!(credits.known);
        assert_eq!(credits.summary, "$194.13 left");
        assert!((credits.used_fraction.unwrap() - 0.3529).abs() < 0.001);
        // Windows stay with the login that reported them.
        assert_eq!(team.limits.len(), 1);
        assert!(ent.limits.is_empty());
    }

    #[test]
    fn usage_limits_merge_by_provider_and_preserve_every_limit() {
        let mut accounts = parse(SAMPLE).unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[{"provider_name":"OpenAI (ChatGPT) (a***@example.com)","limits":[
                {"name":"5 hour","usage_percent":24.5,"reset_in":"2h"},
                {"name":"Weekly","usage_percent":81.0,"reset_in":"4d"}
            ]}]}"#,
        );
        let openai = accounts
            .iter()
            .find(|account| account.id == "openai")
            .unwrap();
        assert_eq!(openai.limits.len(), 2);
        assert_eq!(openai.limits[0].name, "5 hour");
        assert_eq!(openai.limits[1].usage_percent, 81.0);
        assert_eq!(openai.limits[1].reset_in.as_deref(), Some("4d"));
        assert_eq!(openai.active_limits(), Some(openai.limits.as_slice()));
    }

    #[test]
    fn status_limits_select_active_login_and_refuse_ambiguous_reports() {
        let mut accounts =
            parse(r#"{"providers":[{"id":"claude","status":"available"}]}"#).unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"Anthropic - personal ✦","limits":[{"name":"5 hour","usage_percent":24.0}]},
            {"provider_name":"Anthropic - work","limits":[{"name":"5 hour","usage_percent":91.0}]}
        ]}"#,
        );
        assert_eq!(accounts[0].active_limits().unwrap()[0].usage_percent, 24.);
        accounts[0].usage_reports[0].provider_name = "Anthropic - personal".into();
        assert!(accounts[0].active_limits().is_none());
        accounts[0].usage_reports[1].provider_name.push_str(" ✦");
        assert_eq!(accounts[0].active_limits().unwrap()[0].usage_percent, 91.);
    }

    #[test]
    fn jcode_subscription_usage_attaches_daily_limits_and_upgrade_hint() {
        let mut accounts = parse(
            r#"{"any_available": true, "providers": [
                {"id": "jcode", "display_name": "Jcode", "status": "available",
                 "method": "API key", "auth_kind": "API key"}
            ]}"#,
        )
        .unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[{"provider_name":"Jcode subscription","limits":[
                {"name":"Memory recall (daily)","usage_percent":100.0,"reset_in":"20h 21m"},
                {"name":"Browser automation (daily)","usage_percent":0.05,"reset_in":"20h 21m"}
              ],"extra_info":[["Plan","Plus"],["Upgrade","Pro raises daily limits: https://plans.example.com/pricing"]]}]}"#,
        );
        let jcode = &accounts[0];
        assert_eq!(jcode.limits.len(), 2);
        assert_eq!(jcode.limits[0].usage_percent, 100.0);
        let report = &jcode.usage_reports[0];
        assert!(
            report.extra_info.iter().any(|(key, value)| key == "Upgrade"
                && value.contains("https://plans.example.com/pricing"))
        );
    }

    #[test]
    fn upgrade_offer_only_for_jcode_with_server_https_links() {
        let mut accounts = parse(
            r#"{"providers":[{"id":"jcode","display_name":"Jcode","status":"available","auth_kind":"API key"},
                             {"id":"openrouter","display_name":"OpenRouter","status":"available","auth_kind":"API key"}]}"#,
        )
        .unwrap();
        let jcode = accounts.iter().position(|a| a.id == "jcode").unwrap();
        let other = accounts.iter().position(|a| a.id == "openrouter").unwrap();
        for index in [jcode, other] {
            accounts[index].usage_reports.push(UsageReport {
                models: None,
                identity: None,
                credits: None,
                provider_name: "Jcode subscription".into(),
                account_label: None,
                banked_reset: None,
                limits: Vec::new(),
                extra_info: vec![(
                    "Upgrade".into(),
                    "Pro raises daily limits: https://plans.example.com/pricing".into(),
                )],
            });
        }
        assert_eq!(
            accounts[jcode].upgrade_offer(),
            Some((
                "Pro raises daily limits".into(),
                "https://plans.example.com/pricing".into()
            ))
        );
        assert_eq!(accounts[other].upgrade_offer(), None);
        accounts[jcode].usage_reports[0].extra_info[0].1 =
            "Pro: http://plans.example.com/pricing".into();
        assert_eq!(accounts[jcode].upgrade_offer(), None);
        accounts[jcode].usage_reports[0].extra_info[0].1 = "no link here".into();
        assert_eq!(accounts[jcode].upgrade_offer(), None);
    }

    #[test]
    fn usage_merge_handles_duplicate_reports_empty_limits_and_bad_entries() {
        let mut accounts = parse(SAMPLE).unwrap();
        merge_usage(
            &mut accounts,
            r#"{"providers":[
                {"provider_name":"OpenAI (ChatGPT) first","limits":[
                    {"name":"5 hour","usage_percent":120.0,"reset_in":null},
                    {"name":"missing percent"}
                ]},
                {"provider_name":"OpenAI (ChatGPT) second","limits":[]},
                {"provider_name":"OpenAI (ChatGPT) third","limits":[
                    {"name":"Weekly","usage_percent":10.0,"reset_in":"6d"}
                ]},
                {"provider_name":"Unknown provider","limits":[
                    {"name":"Ignored","usage_percent":50.0}
                ]}
            ]}"#,
        );
        let openai = accounts
            .iter()
            .find(|account| account.id == "openai")
            .unwrap();
        assert_eq!(
            openai
                .limits
                .iter()
                .map(|limit| limit.name.as_str())
                .collect::<Vec<_>>(),
            ["5 hour", "Weekly"],
            "valid limits from duplicate credential reports accumulate"
        );
        assert_eq!(openai.limits[0].usage_percent, 120.0);
        assert_eq!(openai.limits[0].reset_in, None);
        assert!(
            accounts
                .iter()
                .filter(|account| account.id != "openai")
                .all(|account| account.limits.is_empty()),
            "unknown providers must not leak into another account"
        );
    }

    /// The refresh path: a poll between snapshots sees the latest one, stale
    /// intermediate snapshots are skipped, and an idle feed yields nothing, so
    /// the UI only repaints when the login state actually changed.
    #[test]
    fn the_feed_drains_to_the_newest_snapshot() {
        let (tx, rx) = channel();
        let feed = Feed {
            updates: Arc::new(Mutex::new(rx)),
        };
        assert_eq!(feed.latest(), None, "an idle feed reports no change");

        let snapshot = |id: &str| {
            vec![Account {
                id: id.into(),
                display_name: id.into(),
                status: "available".into(),
                auth_kind: "OAuth".into(),
                method: "OAuth".into(),
                usage_reports: Vec::new(),
                limits: Vec::new(),
            }]
        };
        tx.send(snapshot("stale")).unwrap();
        tx.send(snapshot("fresh")).unwrap();

        let latest = feed.latest().expect("two snapshots are pending");
        assert_eq!(latest[0].id, "fresh", "the poll skips stale snapshots");
        assert_eq!(feed.latest(), None, "and the queue is now drained");
    }

    #[test]
    fn concurrent_subscription_observes_the_latest_published_snapshot() {
        for attempt in 0..1024 {
            let poller = Poller {
                state: Mutex::new(PollerState {
                    subscribers: Vec::new(),
                    latest: Some(Vec::new()),
                }),
            };
            let (tx, rx) = channel();
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|threads| {
                threads.spawn(|| {
                    start.wait();
                    poller.subscribe(tx);
                });
                start.wait();
                poller.publish(vec![Account {
                    id: "fresh".into(),
                    display_name: "Fresh account".into(),
                    status: "available".into(),
                    auth_kind: "OAuth".into(),
                    method: "OAuth".into(),
                    usage_reports: Vec::new(),
                    limits: Vec::new(),
                }]);
            });
            let latest = rx.try_iter().last().expect("initial snapshot");
            assert_eq!(
                latest.first().map(|account| account.id.as_str()),
                Some("fresh"),
                "subscription missed the completed publish at attempt {attempt}"
            );
        }
    }

    /// Acceptance path: the real CLI's real report must parse and yield the
    /// credentials the runtime actually has. Ignored by default because it
    /// needs `jcode` on PATH and the user's credentials; run explicitly with
    /// `cargo test -- --ignored live_cli`.
    #[test]
    #[ignore = "requires the jcode CLI and user credentials"]
    fn live_cli_report_parses_and_lists_all_accounts() {
        let accounts = fetch().expect("jcode auth status --json should run and parse");
        assert!(
            !accounts.is_empty(),
            "the runtime provider catalog must not be empty even without credentials"
        );
        for account in &accounts {
            assert!(matches!(
                account.status.as_str(),
                "available" | "expired" | "not_configured"
            ));
            assert!(!account.display_name.is_empty());
            assert!(!account.auth_kind.is_empty());
        }
        let mut seen_expired = false;
        for account in &accounts {
            if account.available() {
                assert!(!seen_expired, "available accounts must sort before expired");
            } else {
                seen_expired = true;
            }
        }
    }

    #[test]
    fn every_shippable_provider_has_a_logo_and_the_rest_fall_back() {
        for id in [
            "claude",
            "jcode",
            "anthropic-api",
            "openai",
            "openai-api",
            "gemini",
            "google",
            "copilot",
            "openrouter",
            "bedrock",
            "azure",
            "cursor",
            "antigravity",
            "grok-build",
            "xai",
            "mistral",
            "deepseek",
            "moonshotai",
            "groq",
            "perplexity",
            "huggingface",
            "togetherai",
            "cerebras",
            "nvidia-nim",
            "lmstudio",
            "ollama",
        ] {
            let bytes = logo(id).unwrap_or_else(|| panic!("{id} should have a logo"));
            assert!(
                bytes.starts_with(b"<svg"),
                "{id}'s logo should be an svg document"
            );
        }
        assert!(logo("unknown-provider").is_none());
        assert_eq!(lettermark("jcode router"), "J");
        assert_eq!(lettermark(""), "?");
    }

    fn opencode_go_account(usage: &str) -> Account {
        let mut accounts = parse(
            r#"{"providers":[{"id":"opencode-go","display_name":"OpenCode Go","status":"available","auth_kind":"API key"}]}"#,
        )
        .unwrap();
        merge_usage(&mut accounts, usage);
        accounts.remove(0)
    }

    #[test]
    fn two_named_keys_are_listed_apart_and_the_aggregate_is_not_a_third_login() {
        let account = opencode_go_account(
            r#"{"providers":[
            {"provider_name":"OpenCode Go (API key)","limits":[],"extra_info":[["Key status","valid"]]},
            {"provider_name":"OpenCode Go (API key)","limits":[
                {"name":"Rolling window","usage_percent":0.0,"reset_in":"4h 59m"},
                {"name":"Weekly window","usage_percent":0.0,"reset_in":"6d 16h"},
                {"name":"Monthly window","usage_percent":100.0,"reset_in":"7d 22h"}],
             "extra_info":[["Account label","xenking"]]},
            {"provider_name":"OpenCode Go (API key)","limits":[
                {"name":"Rolling window","usage_percent":30.0,"reset_in":"1h 49m"},
                {"name":"Weekly window","usage_percent":12.0,"reset_in":"6d 16h"},
                {"name":"Monthly window","usage_percent":66.0,"reset_in":"22d 7h"}],
             "extra_info":[["Account label","oliviadilan"]]}]}"#,
        );
        let entries = account.login_entries().expect("named keys are listed");
        let names: Vec<_> = entries.iter().map(|entry| entry.name(true)).collect();
        assert_eq!(names, ["xenking", "oliviadilan"]);
        assert_eq!(entries[0].report.limits[2].usage_percent, 100.0);
        assert_eq!(entries[1].report.limits[0].usage_percent, 30.0);
        assert_eq!(entries[1].report_index, 2);
    }

    #[test]
    fn bracket_suffixed_key_reports_carry_the_same_labels() {
        let reports = offline_opencode_go_reports();
        let labels: Vec<_> = reports.iter().map(UsageReport::key_label).collect();
        assert_eq!(labels, [None, Some("xenking"), Some("oliviadilan")]);
        let account = Account {
            id: "opencode-go".into(),
            display_name: "OpenCode Go".into(),
            status: "available".into(),
            auth_kind: "API key".into(),
            method: String::new(),
            limits: Vec::new(),
            usage_reports: reports,
        };
        assert_eq!(account.login_entries().unwrap().len(), 2);
    }

    #[test]
    fn a_lone_unlabelled_report_keeps_the_compact_row_and_a_default_key_is_named() {
        let one = opencode_go_account(
            r#"{"providers":[{"provider_name":"OpenCode Go (API key)","limits":[
                {"name":"Rolling window","usage_percent":23.0}]}]}"#,
        );
        assert!(one.login_entries().is_none());
        assert_eq!(one.limits.len(), 1);

        let with_default = opencode_go_account(
            r#"{"providers":[
            {"provider_name":"OpenCode Go (API key)","limits":[
                {"name":"Rolling window","usage_percent":50.0}]},
            {"provider_name":"OpenCode Go (API key)","limits":[
                {"name":"Rolling window","usage_percent":10.0}],
             "extra_info":[["Account label","work"]]}]}"#,
        );
        let names: Vec<_> = with_default
            .login_entries()
            .unwrap()
            .iter()
            .map(|entry| entry.name(true))
            .collect();
        assert_eq!(names, ["Default key", "work"]);
    }

    #[test]
    fn the_jcode_backend_is_account_only_unless_it_serves_models() {
        let jcode = |usage: &str| {
            let mut accounts = parse(
                r#"{"providers":[{"id":"jcode","display_name":"Jcode","status":"available","auth_kind":"API key"}]}"#,
            )
            .unwrap();
            merge_usage(&mut accounts, usage);
            accounts.remove(0)
        };
        assert!(
            jcode(r#"{"providers":[{"provider_name":"Jcode Subscription","models":false}]}"#)
                .account_only()
        );
        assert!(
            !jcode(r#"{"providers":[{"provider_name":"Jcode Subscription","models":true}]}"#)
                .account_only()
        );
        let other = opencode_go_account(r#"{"providers":[]}"#);
        assert!(
            !other.account_only(),
            "only the Jcode backend is account-only"
        );
    }
}
