//! Compact, truthful context and credential quota meters for the session footer.
use super::meter::{
    MeterIds, MeterTooltip, RowsTooltip, credit_color, credit_percent, meter_card, meter_row,
};
use super::*;
pub(crate) use crate::account_status::StatusAccounts;
use crate::account_status::{configured_usage_reading, usage_color, usage_reading};
use crate::accounts::{Account, UsageLimit};

/// Subscription quota shown when hovering the composer's method pill.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // hover card of the method pill, which left the composer bar
pub(crate) enum LimitsSummary {
    Limits(Vec<UsageLimit>),
    Unavailable(String),
    Details(Vec<String>),
}

/// Hover card for the method pill: the credential name plus one bar per
/// quota window with its reset time.
#[allow(dead_code)] // see LimitsSummary
#[derive(Clone)]
pub(crate) struct LimitsTooltip {
    /// The login's icon, first on the card, when the card names a login.
    pub(crate) icon: Option<String>,
    pub(crate) method: String,
    pub(crate) summary: LimitsSummary,
    /// Credit or budget spend as a bar, under the reading lines.
    pub(crate) credit: Option<crate::accounts::CreditMeter>,
    pub(crate) notes: Vec<String>,
}

impl Render for LimitsTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("LimitsTooltip");
        let theme = Theme::global();
        let body: Vec<gpui::AnyElement> = match &self.summary {
            LimitsSummary::Unavailable(reason) => vec![
                div()
                    .max_w(px(320.))
                    .text_color(theme.TEXT_DIM)
                    .child(format!("Usage limits unavailable because {reason}."))
                    .into_any_element(),
            ],
            LimitsSummary::Details(rows) => rows
                .iter()
                .map(|row| {
                    div()
                        .text_color(theme.TEXT_DIM)
                        .child(row.clone())
                        .into_any_element()
                })
                .collect(),
            LimitsSummary::Limits(limits) => limits
                .iter()
                .enumerate()
                .map(|(index, limit)| limit_row(index, limit, theme))
                .collect(),
        };
        meter_card(theme)
            .debug_selector(|| "panel-limits-tooltip".into())
            .child(
                div()
                    .flex()
                    .gap_1()
                    .text_color(theme.TEXT)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .children(self.icon.clone().map(|icon| {
                        div()
                            .debug_selector(|| "panel-limits-tooltip-icon".into())
                            .flex_none()
                            .child(icon)
                    }))
                    .child(self.method.clone()),
            )
            .children(body)
            .children(self.credit.as_ref().map(|credit| {
                meter_row(
                    MeterIds {
                        row: "panel-credit-meter".into(),
                        value: "panel-credit-meter-value".into(),
                        bar: "panel-credit-meter-bar".into(),
                    },
                    "Credits".into(),
                    format!("{:.0}% used", credit_percent(credit)),
                    Some((credit_percent(credit), credit_color(credit, theme))),
                    Some(match &credit.reset {
                        Some(reset) => format!("{} · {reset}", credit.reading),
                        None => credit.reading.clone(),
                    }),
                    theme,
                )
            }))
            .children(
                self.notes
                    .iter()
                    .map(|note| div().text_color(theme.TEXT_FAINT).child(note.clone())),
            )
    }
}

#[allow(dead_code)]
fn limit_row(index: usize, limit: &UsageLimit, theme: &Palette) -> gpui::AnyElement {
    let used = limit
        .usage_percent
        .is_finite()
        .then(|| limit.usage_percent.clamp(0., 100.));
    let value = used
        .map(configured_usage_reading)
        .unwrap_or_else(|| "not reported".into());
    meter_row(
        MeterIds {
            row: format!("panel-limit-{index}"),
            value: format!("panel-limit-value-{index}-{value}"),
            bar: format!("panel-limit-bar-{index}"),
        },
        limit.name.clone(),
        value,
        used.map(|used| (used, usage_color(used, theme))),
        limit
            .reset_in
            .as_ref()
            .map(|reset| format!("Resets in {reset}")),
        theme,
    )
    .into_any_element()
}

/// One compact footer chip per credential: its logo and the figure the
/// provider actually reports. Quota windows give a percentage; a key without a
/// quota API falls back to its real balance or the spend Jcode recorded.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct QuotaChip {
    /// Logo id for `accounts::logo`.
    pub(crate) logo: String,
    /// Index of the report within this provider, or none when none was reported.
    pub(crate) report_index: Option<usize>,
    /// `77% left` (or `23% used`) for a quota window, `$12.34` for a balance or spend figure.
    pub(crate) value: String,
    /// Tightest reported window, for the colour ramp. `None` on money chips.
    pub(crate) percent: Option<f32>,
    /// Share of the billing-cycle allowance spent, on money chips that know both
    /// figures. Colours the chip and never replaces the money figure.
    pub(crate) cycle_percent: Option<f32>,
    pub(crate) cached: bool,
    /// One hover-card line per reported fact.
    pub(crate) detail: Vec<String>,
    /// The login the figure belongs to, when the provider has named it.
    pub(crate) account: Option<String>,
}

/// Build the original limits card from the exact login represented by the chip.
pub(crate) fn banked_reset_label(reset: &crate::accounts::BankedReset) -> String {
    if let Some(usable) = reset.usable_count {
        let expiry = reset
            .expires_at
            .as_deref()
            .map(|at| format!(" · expires in {}", jcode_base::usage::format_reset_time(at)))
            .unwrap_or_default();
        // An observation another tool cached, never a live provider answer.
        let source = reset
            .cached_source
            .as_deref()
            .map(|_| " · imported")
            .unwrap_or_default();
        return format!(
            "{} saved · {usable} reported usable{expiry}{source}",
            reset.available_count
        );
    }
    if reset.provider == crate::accounts::ResetProvider::Claude
        && let Some(available) = reset.session_reset_available
    {
        if available {
            return "1 session reset available".into();
        }
        let next = reset
            .next_available_at
            .as_deref()
            .map(|at| format!(" · next in {}", jcode_base::usage::format_reset_time(at)))
            .unwrap_or_default();
        return format!("0 session resets available{next}");
    }
    let expiry = reset
        .expires_at
        .as_deref()
        .map(|at| format!(" · expires in {}", jcode_base::usage::format_reset_time(at)))
        .unwrap_or_default();
    match reset.available_count {
        1 => format!("1 reset banked{expiry}"),
        n if n > 1 => format!("{n} resets banked{expiry}"),
        _ => match reset.next_available_at.as_deref() {
            Some(at) => format!(
                "0 banked resets · next in {}",
                jcode_base::usage::format_reset_time(at)
            ),
            None => "0 banked resets".into(),
        },
    }
}

/// `Billing cycle resets in 30d 18h (2027-01-01)`, never the provider's raw timestamp.
pub(crate) fn billing_cycle_note(reset: &str, estimated: bool) -> String {
    let approx = if estimated { "~" } else { "" };
    let date = reset
        .get(..10)
        .filter(|date| date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-')
        .map(|date| format!(" ({date})"))
        .unwrap_or_default();
    match jcode_base::usage::format_reset_time(reset).as_str() {
        "now" => format!("Billing cycle resets now{date}"),
        left if left == reset => format!("Billing cycle resets {reset}"),
        left => format!("Billing cycle resets in {approx}{left}{date}"),
    }
}

pub(crate) fn quota_card(account: &Account, chip: &QuotaChip) -> LimitsTooltip {
    let report = chip
        .report_index
        .and_then(|index| account.usage_reports.get(index));
    let method = serving_account_label(
        Some(&account.id),
        Some(&account.auth_kind),
        chip.account.as_deref(),
    );
    let credit_billed = report.is_some_and(|report| {
        report
            .identity
            .as_ref()
            .is_some_and(|identity| identity.kind == crate::accounts::LoginKind::Credits)
            || (account.id == "cursor" && report.credits.is_some())
    });
    let limits = report
        .map(|report| report.limits.as_slice())
        .unwrap_or(account.limits.as_slice());
    let summary = if !credit_billed && limits.iter().any(|limit| limit.usage_percent.is_finite()) {
        LimitsSummary::Limits(limits.to_vec())
    } else {
        LimitsSummary::Details(chip.detail.clone())
    };
    let mut notes = Vec::new();
    let mut credit = report
        .and_then(|r| r.credits.as_ref())
        .and_then(crate::accounts::Credits::meter)
        .filter(|_| credit_billed || limits.iter().all(|limit| !limit.usage_percent.is_finite()));
    if credit_billed
        && let Some(credits) = report.and_then(|r| r.credits.as_ref())
        && let Some(reset) = credits.resets_at.as_deref()
    {
        notes.push(billing_cycle_note(reset, credits.resets_estimated));
        // The note states the reset with its date, so the bar need not repeat it.
        if let Some(credit) = credit.as_mut() {
            credit.reset = None;
        }
    }
    if !credit_billed
        && !limits.is_empty()
        && let Some(credits) = report
            .and_then(|r| r.credits.as_ref())
            .filter(|credits| credits.known)
    {
        notes.push(credits.summary.clone());
    }
    if let Some(reset) = report
        .and_then(|r| r.banked_reset.as_ref())
        .filter(|r| !credit_billed && r.available_count > 0)
    {
        notes.push(banked_reset_label(reset));
    }
    if chip.cached {
        notes.push("Cached usage".into());
    }
    LimitsTooltip {
        // The caller names the login's icon where it tells logins apart.
        icon: None,
        method,
        summary,
        credit,
        notes,
    }
}

impl QuotaChip {
    /// Percent used that colours the chip: a quota window, else the billing cycle.
    pub(crate) fn ramp_percent(&self) -> Option<f32> {
        self.percent.or(self.cycle_percent)
    }

    /// The figure alone (`74%`): the chip is a glyph and a number. The word that
    /// says whether it is what is left or what is used lives in the hover card.
    pub(crate) fn label(&self) -> String {
        if self.percent.is_none()
            && let Some(amount) = first_usd(&self.value)
        {
            return amount;
        }
        match self.value.split_once(' ') {
            Some((figure, _)) => figure.to_owned(),
            None => self.value.clone(),
        }
    }
}

/// First dollar amount in a usage line, trimmed to cents.
fn first_usd(text: &str) -> Option<String> {
    let start = text.find('$')?;
    let amount: String = text[start + 1..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let value: f64 = amount.parse().ok()?;
    Some(format!("${value:.2}"))
}

pub(crate) fn quota_chips(accounts: &[Account]) -> Vec<QuotaChip> {
    quota_chips_with(
        accounts,
        jcode_base::config::config().display.usage_display_used(),
    )
}

fn usage_report_label(report: &crate::accounts::UsageReport) -> Option<String> {
    report.account_label.clone().or_else(|| {
        report
            .provider_name
            .rsplit_once(" (API key) [")
            .and_then(|(_, suffix)| suffix.strip_suffix(']'))
            .map(str::to_owned)
    })
}

fn quota_chips_with(accounts: &[Account], show_used: bool) -> Vec<QuotaChip> {
    let mut chips = Vec::new();
    for account in accounts
        .iter()
        .filter(|account| account.available() && account.is_llm_provider())
    {
        let reports: Vec<_> = if account.usage_reports.is_empty() {
            vec![(None, None)]
        } else {
            account
                .usage_reports
                .iter()
                .enumerate()
                .map(|(i, report)| (Some(i), Some(report)))
                .collect()
        };
        let has_labelled_report = account.id == "opencode-go"
            && account
                .usage_reports
                .iter()
                .any(|report| usage_report_label(report).is_some());
        for (report_index, report) in reports {
            let credit_billed =
                report.is_some_and(|report| {
                    report.identity.as_ref().is_some_and(|identity| {
                        identity.kind == crate::accounts::LoginKind::Credits
                    }) || (account.id == "cursor" && report.credits.is_some())
                });
            let label = report.and_then(usage_report_label);
            let cached = report.is_some_and(|report| {
                report
                    .extra_info
                    .iter()
                    .any(|(key, value)| key == "Last updated" && value.contains("cached;"))
            });
            let windows: Vec<(String, f32, Option<String>)> = report
                .map(|report| report.limits.as_slice())
                .unwrap_or(account.limits.as_slice())
                .iter()
                .filter(|_| !credit_billed)
                .filter(|limit| limit.usage_percent.is_finite())
                .map(|limit| {
                    (
                        limit.name.clone(),
                        limit.usage_percent.clamp(0., 100.),
                        limit.reset_in.clone(),
                    )
                })
                .collect();
            if let Some(percent) = windows
                .iter()
                .map(|(_, percent, _)| *percent)
                .reduce(f32::max)
            {
                let detail = windows
                    .iter()
                    .map(|(window, percent, reset)| {
                        let reset = reset
                            .as_deref()
                            .map(|reset| format!(", resets in {reset}"))
                            .unwrap_or_default();
                        format!("{window}: {}{reset}", usage_reading(*percent, show_used))
                    })
                    .collect();
                chips.push(QuotaChip {
                    logo: account.id.clone(),
                    report_index,
                    value: usage_reading(percent, show_used),
                    percent: Some(percent),
                    cycle_percent: None,
                    cached,
                    detail,
                    account: label,
                });
                continue;
            }
            let info = report
                .map(|report| report.extra_info.as_slice())
                .unwrap_or(&[]);
            let field = |key: &str| {
                info.iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value.as_str())
            };
            // The provider-wide local tally is not a third login. Keep any
            // individual report, quota, credit or stated balance intact.
            if has_labelled_report
                && label.is_none()
                && !credit_billed
                && report.is_some_and(|report| report.credits.is_none() && report.limits.is_empty())
                && field("Balance").is_none()
                && field("Local spend (this machine)").is_some()
            {
                continue;
            }
            let mut cycle_percent = None;
            let (value, detail) = if let Some(credits) = report
                .and_then(|report| report.credits.as_ref())
                .filter(|credits| credits.known && credits.summary != "unknown")
            {
                let cycle = credits.cycle_summary();
                cycle_percent = credit_billed
                    .then_some(credits.used_fraction)
                    .flatten()
                    .map(|fraction| fraction * 100.);
                let summary = cycle.clone().unwrap_or_else(|| credits.summary.clone());
                let mut lines = vec![summary.clone()];
                if cycle.is_some() {
                    // The CLI's own line also states what is left, any bonus and
                    // the on-demand pool. Keep those, drop the figure repeated above.
                    lines.extend(
                        credits
                            .summary
                            .split(" · ")
                            .filter(|part| {
                                part.starts_with("on-demand") || !part.ends_with(" used")
                            })
                            .map(str::to_owned),
                    );
                }
                (summary, lines)
            } else if credit_billed {
                ("—".into(), vec!["Credit balance unavailable".into()])
            } else if let Some(balance) = field("Balance").and_then(first_usd) {
                (
                    balance,
                    vec![format!("Balance: {}", field("Balance").unwrap_or(""))],
                )
            } else if let Some(spend) = field("Local spend (this machine)").and_then(first_usd) {
                (
                    spend.clone(),
                    vec![format!("Spend today: {spend} (Jcode's own accounting)")],
                )
            } else {
                // Jcode's own token tally priced at API rates is an estimate for a
                // subscription login, never a bill, so it stays out of the figure.
                let mut lines = vec![field("Usage").unwrap_or("Usage unavailable").to_owned()];
                if let Some(today) = field("Today").and_then(first_usd) {
                    lines.push(format!("Today: {today} est. (API-equivalent, not a bill)"));
                }
                ("—".into(), lines)
            };
            chips.push(QuotaChip {
                logo: account.id.clone(),
                report_index,
                value,
                percent: None,
                cycle_percent,
                cached,
                detail,
                account: label,
            });
        }
    }
    chips
}

impl Panel {
    #[allow(dead_code)] // moved to the sidebar's quota row; kept as the bar's fallback renderer
    pub(super) fn render_provider_usage_footer(&self, cx: &App) -> Option<gpui::Div> {
        if crate::harness::remote_host(&self.session_id).is_some() {
            return None;
        }
        let accounts = &cx.try_global::<StatusAccounts>()?.0;
        let chips = quota_chips(accounts);
        if chips.is_empty() {
            return None;
        }
        let theme = Theme::global();
        Some(
            div()
                .debug_selector(|| "panel-provider-usage".into())
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .whitespace_nowrap()
                .text_size(px(10.5))
                .font_family(theme.FONT_MONO)
                .children(chips.into_iter().map(|chip| {
                    let id = format!(
                        "panel-quota-{}-{}",
                        chip.logo,
                        chip.report_index.unwrap_or(0)
                    );
                    let selector = id.clone();
                    let account = accounts
                        .iter()
                        .find(|account| account.id == chip.logo && account.status == "available")
                        .expect("quota chip has a matching account");
                    let tip = quota_card(account, &chip);
                    let color = match chip.ramp_percent() {
                        Some(percent) if percent >= 70. => usage_color(percent, theme),
                        _ => theme.TEXT_DIM,
                    };
                    div()
                        .id(SharedString::from(id))
                        .debug_selector(move || selector.clone())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .h(px(22.))
                        .px_1()
                        .text_color(color)
                        .when(chip.cached, |el| el.opacity(0.6))
                        .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                        .children(crate::accounts::logo(&chip.logo).map(|bytes| {
                            gpui::svg()
                                .data(bytes)
                                .size(px(11.))
                                .flex_none()
                                .text_color(color)
                        }))
                        .child(chip.label())
                })),
        )
    }
}

/// Filled annulus segment from 12 o'clock, clockwise, `fraction` of a turn.
fn ring_path(
    center: gpui::Point<gpui::Pixels>,
    outer: f32,
    inner: f32,
    fraction: f32,
) -> Option<gpui::Path<gpui::Pixels>> {
    let fraction = fraction.clamp(0., 1.);
    if fraction <= 0. {
        return None;
    }
    let at = |r: f32, t: f32| {
        let angle = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        center + gpui::point(px(r * angle.cos()), px(r * angle.sin()))
    };
    let mut builder = gpui::PathBuilder::fill();
    if fraction >= 0.999 {
        // Two half arcs per circle: a single full-turn arc is degenerate.
        builder.move_to(at(outer, 0.));
        builder.arc_to(
            gpui::point(px(outer), px(outer)),
            px(0.),
            false,
            true,
            at(outer, 0.5),
        );
        builder.arc_to(
            gpui::point(px(outer), px(outer)),
            px(0.),
            false,
            true,
            at(outer, 0.),
        );
        builder.close();
        builder.move_to(at(inner, 0.));
        builder.arc_to(
            gpui::point(px(inner), px(inner)),
            px(0.),
            false,
            false,
            at(inner, 0.5),
        );
        builder.arc_to(
            gpui::point(px(inner), px(inner)),
            px(0.),
            false,
            false,
            at(inner, 0.),
        );
        builder.close();
    } else {
        let large = fraction > 0.5;
        builder.move_to(at(outer, 0.));
        builder.arc_to(
            gpui::point(px(outer), px(outer)),
            px(0.),
            large,
            true,
            at(outer, fraction),
        );
        builder.line_to(at(inner, fraction));
        builder.arc_to(
            gpui::point(px(inner), px(inner)),
            px(0.),
            large,
            false,
            at(inner, 0.),
        );
        builder.close();
    }
    builder.build().ok()
}

/// Ring diameter: a hair over the other bar icons, since a thin ring reads
/// smaller than a filled glyph of the same box.
const RING_SIZE: f32 = 14.;
/// Ring stroke.
const RING_STROKE: f32 = 2.;
/// Context share (of the compaction threshold, or of the window when no
/// threshold is known) where the ring warms: compaction is close.
const RING_WARN_PERCENT: f32 = 80.;
/// Where the ring turns red: at the threshold, give or take rounding and the
/// runtime's headroom.
const RING_FULL_PERCENT: f32 = 95.;

/// Arc ink: the bar's quiet grey until compaction nears, then amber, then red.
fn context_ring_color(used: f32, theme: &Palette) -> gpui::Rgba {
    let used = used.round();
    if used >= RING_FULL_PERCENT {
        theme.ERROR
    } else if used >= RING_WARN_PERCENT {
        theme.WARN
    } else {
        theme.composer_secondary()
    }
}

/// Circular context gauge: a muted full track with an arc filled to the used
/// share. No number in the bar; the reading lives in the tooltip and the
/// Context Window popover. `reading` tags the ring for tests.
fn context_ring(used: Option<f32>, reading: String) -> gpui::AnyElement {
    let theme = Theme::global();
    let used = used.filter(|p| p.is_finite()).map(|p| p.clamp(0., 100.));
    let track = theme.wash(Ink::Text, 0.16);
    div()
        .debug_selector(move || format!("context-meter-value-{reading}"))
        .flex_none()
        .size(px(RING_SIZE))
        .child(
            div()
                .debug_selector(|| "panel-context-ring".into())
                .size_full()
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let center = bounds.center();
                            let outer = RING_SIZE / 2.;
                            let inner = outer - RING_STROKE;
                            if let Some(path) = ring_path(center, outer, inner, 1.) {
                                window.paint_path(path, track);
                            }
                            if let Some(used) = used
                                && let Some(arc) = ring_path(center, outer, inner, used / 100.)
                            {
                                window.paint_path(arc, context_ring_color(used, theme));
                            }
                        },
                    )
                    .size_full(),
                ),
        )
        .into_any_element()
}

/// USD with cents above a dollar and more precision for small sessions.
fn format_cost(usd: f64) -> String {
    if usd >= 1. {
        format!("${usd:.2}")
    } else if usd >= 0.01 {
        format!("${usd:.3}")
    } else if usd > 0. {
        "<$0.01".into()
    } else {
        "$0.00".into()
    }
}

/// Activity-ledger source key for a per-token (API key) route, or `None` for
/// subscription routes that show quota limits instead.
fn metered_source_key(provider: Option<&str>, auth: Option<&str>) -> Option<String> {
    let provider = provider?.trim().to_ascii_lowercase();
    let api_key = auth == Some("api key");
    Some(match provider.as_str() {
        "anthropic" | "claude" if api_key => "claude:api-key".into(),
        "anthropic-api" | "claude-api" => "claude:api-key".into(),
        "openai" if api_key => "openai:api-key".into(),
        "openai-api" => "openai:api-key".into(),
        "gemini" if api_key => "gemini".into(),
        "gemini-api" => "gemini".into(),
        "openrouter" | "bedrock" | "azure" | "azure-openai" => provider,
        other => {
            let id = other.strip_prefix("openai-compatible:").unwrap_or(other);
            if !api_key && !other.starts_with("openai-compatible:") {
                return None;
            }
            if jcode_base::model_pricing::models_dev_provider_id(id).is_some() {
                id.to_string()
            } else {
                format!("openai-compatible:{id}")
            }
        }
    })
}

/// Never substitute another credential's limits (e.g. ChatGPT for an API key).
fn active_account<'a>(
    accounts: &'a [Account],
    provider: Option<&str>,
    auth: Option<&str>,
) -> Option<&'a Account> {
    let provider = provider?;
    // Runtime identity arrives asynchronously. Ambiguous auth is not OAuth.
    if auth.is_none()
        && matches!(
            provider.trim().to_ascii_lowercase().as_str(),
            "openai" | "anthropic" | "claude" | "gemini"
        )
    {
        return None;
    }
    let id = crate::accounts::credential_id(provider, auth);
    accounts.iter().find(|account| account.id == id)
}

#[cfg(test)]
fn active_limits<'a>(
    accounts: &'a [Account],
    provider: Option<&str>,
    auth: Option<&str>,
) -> Option<&'a [UsageLimit]> {
    active_account(accounts, provider, auth).and_then(Account::active_limits)
}

impl Panel {
    /// Estimated session spend on a per-token route, summed from completed
    /// response stats (live and restored). `None` on subscription routes or
    /// when the model cannot be priced.
    pub(super) fn session_api_cost(&self) -> Option<(f64, usize)> {
        let source = metered_source_key(self.provider.as_deref(), self.auth_method.as_deref())?;
        let model = self.model.as_deref()?;
        // Probe once so unpriced routes fall back to limits, not "$0.00".
        jcode_base::provider::pricing::metered_usage_cost_usd(&source, model, 0, 0, 0, 0)?;
        let mut total = 0.;
        let mut turns = 0;
        for item in &self.items {
            let Item::ResponseStats(stats) = item else {
                continue;
            };
            let cost = jcode_base::provider::pricing::metered_usage_cost_usd(
                &source,
                model,
                stats.input_tokens.unwrap_or(0),
                stats.output_tokens.unwrap_or(0),
                stats.cache_read_tokens.unwrap_or(0),
                stats.cache_creation_tokens.unwrap_or(0),
            )?;
            total += cost;
            turns += 1;
        }
        Some((total, turns))
    }

    /// The bar's context gauge: a ring alone on a square Delta bar button.
    /// Hover names the reading; a click toggles the Context Window popover.
    pub(super) fn render_context_meter(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use crate::components::styles::{Radius, accent_tint_bg, hover_bg};
        if self.model.is_none() && self.provider.is_none() {
            return None;
        }
        let display = self.context_display();
        let percent = display.percent();
        let label = display.pill_label();
        let tooltip = if percent.is_some() {
            format!("Context usage · {label} · {}", display.description())
        } else {
            format!("Context usage · {}", display.description())
        };
        let open = self.context_usage.is_open();
        Some(
            crate::keyboard::button(div().id("panel-context-meter"))
                .debug_selector(|| "panel-context-meter".into())
                .relative()
                .children(crate::fixture_control_targets::marker(
                    || "panel-context-meter".into(),
                    || Some(self.session_id.clone()),
                ))
                .role(gpui::Role::Button)
                .aria_label("Context window")
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(super::chrome::TAB_HEIGHT))
                .rounded(Radius::MD)
                .cursor_pointer()
                .when(open, |el| el.bg(accent_tint_bg()))
                .when(!open, |el| {
                    el.hover(|el| el.bg(hover_bg()))
                        .tooltip(move |_, cx| cx.new(|_| MeterTooltip(tooltip.clone())).into())
                })
                .child(context_ring(percent, label))
                .on_click(cx.listener(|panel, _, window, cx| {
                    panel.toggle_context_usage(window, cx);
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }

    #[allow(dead_code)] // session spend no longer sits in the bar
    pub(super) fn render_usage_meters(&self) -> Option<gpui::Div> {
        if self.model.is_none() && self.provider.is_none() {
            return None;
        }
        let theme = Theme::global();
        let mut row = div()
            .debug_selector(|| "panel-usage".into())
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .flex_nowrap()
            .overflow_hidden();
        // Subscription quota lives in the method pill's hover card. Only
        // per-token spend stays inline.
        if let Some((cost, turns)) = self.session_api_cost() {
            let account = serving_account_label(
                self.provider.as_deref(),
                self.auth_method.as_deref(),
                self.account_label.as_deref(),
            );
            row = row.child(
                div()
                    .id("panel-api-cost")
                    .debug_selector(|| "panel-api-cost".into())
                    .flex_none()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .text_color(theme.TEXT_DIM)
                    .tooltip(move |_, cx| {
                        cx.new(|_| RowsTooltip {
                            title: "API estimate · not a bill".into(),
                            rows: vec![
                                account.clone(),
                                format!("Responses: {turns}"),
                                "Pricing: list rates".into(),
                            ],
                        })
                        .into()
                    })
                    .child(format_cost(cost)),
            );
        }
        Some(row)
    }

    /// Quota for the active subscription credential, for the method pill's
    /// hover card. `None` on per-token routes or when nothing is known.
    #[allow(dead_code)]
    pub(super) fn limits_summary(&self, cx: &App) -> Option<LimitsSummary> {
        if self.model.is_none() && self.provider.is_none() {
            return None;
        }
        let metered =
            metered_source_key(self.provider.as_deref(), self.auth_method.as_deref()).is_some();
        // Local account snapshots cannot describe credentials on a remote host.
        let account = if crate::harness::remote_host(&self.session_id).is_none() {
            cx.try_global::<StatusAccounts>().and_then(|snapshot| {
                active_account(
                    &snapshot.0,
                    self.provider.as_deref(),
                    self.auth_method.as_deref(),
                )
            })
        } else {
            None
        };
        let limits = account.and_then(Account::active_limits);
        // An API-key route that reports quota windows (OpenCode Zen / Go)
        // gives real percentages, so its hover card is not empty just because
        // the route is also priced per token.
        if let Some(limits) = limits.filter(|limits| !limits.is_empty()) {
            return Some(LimitsSummary::Limits(limits.to_vec()));
        }
        // Per-token routes without quota have no limits to show.
        if metered {
            return None;
        }
        // A subscription login whose quota fetch failed says so rather than
        // silently omitting its meters.
        account
            .and_then(Account::active_report)
            .and_then(crate::accounts::UsageReport::usage_error)
            .map(|reason| LimitsSummary::Unavailable(reason.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ring stays the bar's quiet grey until compaction nears, warms to
    /// amber close to the threshold and turns red at it.
    #[test]
    fn context_ring_warns_only_near_the_compaction_threshold() {
        let theme = Theme::global();
        for used in [0., 41., 79.4] {
            assert_eq!(context_ring_color(used, theme), theme.composer_secondary());
        }
        for used in [79.5, 80., 94.] {
            assert_eq!(context_ring_color(used, theme), theme.WARN, "{used}");
        }
        for used in [95., 100.] {
            assert_eq!(context_ring_color(used, theme), theme.ERROR, "{used}");
        }
    }

    #[gpui::test]
    fn quota_tooltip_uses_shared_bar_and_tui_labels(cx: &mut gpui::TestAppContext) {
        let mut accounts = crate::accounts::parse(
            r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"}]}"#,
        )
        .unwrap();
        accounts[0].limits = vec![UsageLimit {
            name: "Weekly".into(),
            usage_percent: 41.,
            reset_in: Some("2h".into()),
        }];
        let chip = quota_chips(&accounts).remove(0);
        let card = quota_card(&accounts[0], &chip);
        let (_, vcx) = cx.add_window_view(|_, _| card);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-limit-bar-0").is_some());
        let label = if jcode_base::config::config().display.usage_display_used() {
            "panel-limit-value-0-41% used"
        } else {
            "panel-limit-value-0-59% left"
        };
        assert!(vcx.debug_bounds(label).is_some());
        let theme = Theme::global();
        assert_eq!(usage_color(69., theme), gpui::rgb(0x64c864).into());
        assert_eq!(usage_color(70., theme), theme.WARN);
        assert_eq!(usage_color(89., theme), theme.WARN);
        assert_eq!(usage_color(90., theme), theme.ERROR);
    }

    #[gpui::test]
    fn rows_tooltip_wrapped_rows_do_not_overlap(cx: &mut gpui::TestAppContext) {
        let (_, vcx) = cx.add_window_view(|_, _| RowsTooltip {
            title: "Workers".into(),
            rows: vec![
                "Waiting for spider, swan, squid, elephant, hummingbird, octopus, kangaroo".into(),
                "5 running · 41 done".into(),
            ],
        });
        vcx.run_until_parked();
        let first = vcx.debug_bounds("rows-tooltip-row-0").expect("first row");
        let second = vcx.debug_bounds("rows-tooltip-row-1").expect("second row");
        assert!(first.size.height > px(16.), "first row must wrap");
        assert!(second.top() >= first.bottom(), "tooltip rows overlap");
    }

    #[test]
    fn quota_card_tracks_the_active_login_and_banked_resets() {
        let mut accounts = crate::accounts::parse(
            r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"}]}"#,
        )
        .unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[{"provider_name":"Anthropic (Claude)","limits":[{"name":"7-day window","usage_percent":41.0,"reset_in":"1d 11h"}],"extra_info":[["Account label","claude-otter"]],"banked_reset":{"provider":"claude","account_label":"claude-otter","available_count":2,"usable_count":1,"cached_source":"imported","expires_at":"2099-01-01T00:00:00Z","limit_reached":false}}]}"#,
        );
        let chip = quota_chips(&accounts).remove(0);
        let card = quota_card(&accounts[0], &chip);
        assert_eq!(card.method, "Anthropic · OAuth · claude-otter");
        assert_eq!(
            card.icon, None,
            "the caller names the icon where logins need telling apart"
        );
        assert!(
            card.notes
                .iter()
                .any(|note| note.contains("2 saved · 1 reported usable")
                    && note.contains("expires")
                    && note.contains("imported")),
            "{:?}",
            card.notes
        );
        let LimitsSummary::Limits(limits) = card.summary else {
            panic!("quota windows missing")
        };
        assert_eq!(limits[0].name, "7-day window");
        assert_eq!(limits[0].usage_percent, 41.0);
        assert_eq!(limits[0].reset_in.as_deref(), Some("1d 11h"));
    }

    #[test]
    fn each_login_uses_its_own_quota_and_credit_tooltip() {
        let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"},{"id":"cursor","status":"available"}]}"#).unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"Anthropic (Claude)","limits":[{"name":"Weekly","usage_percent":41}],"extra_info":[["Account label","work"]]},
            {"provider_name":"Anthropic (Claude)","limits":[],"extra_info":[["Account label","enterprise"]],"credits":{"state":"known","summary":"$194.13 left"}},
            {"provider_name":"Cursor Team","limits":[],"credits":{"state":"known","summary":"on-demand $12.00 of $50.00"}}
        ]}"#,
        );
        let chips = quota_chips_with(&accounts, false);
        assert_eq!(chips.len(), 3);
        assert_eq!(chips[0].label(), "59%");
        assert_eq!(chips[1].label(), "$194.13");
        assert_eq!(chips[2].label(), "$12.00");
        let first = quota_card(&accounts[0], &chips[0]);
        let second = quota_card(&accounts[0], &chips[1]);
        assert!(first.method.contains("work"));
        assert!(second.method.contains("enterprise"));
        assert_eq!(
            second.summary,
            LimitsSummary::Details(vec!["$194.13 left".into()])
        );
    }

    #[test]
    fn business_and_cursor_chips_use_billing_cycle_not_rolling_windows() {
        let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"openai","status":"available"},{"id":"cursor","status":"available"}]}"#).unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"OpenAI (ChatGPT)","account":{"label":"personal","display_name":"Personal","kind":"subscription","active":true},"limits":[{"name":"Weekly","usage_percent":53}]},
            {"provider_name":"OpenAI (ChatGPT)","account":{"label":"business","display_name":"Business","kind":"credits","active":false},"limits":[{"name":"Weekly","usage_percent":53}],"credits":{"state":"known","unit":"credits","balance":2374.5,"used":125.5,"limit":2500,"summary":"2374.5 credits left · 125.5 of 2500 credits used","resets_at":"2026-12-01T00:00:00Z"}},
            {"provider_name":"Cursor Team","limits":[{"name":"Included","usage_percent":0.6}],"credits":{"state":"known","unit":"usd","balance":87.75,"used":2.25,"limit":90,"summary":"$87.75 left · $2.25 of $90.00 used · on-demand $0.00 of $25000.00","resets_at":"2099-01-01T00:00:00.000Z"}}
        ]}"#,
        );
        let chips = quota_chips_with(&accounts, false);
        assert_eq!(chips[0].label(), "47%");
        assert_eq!(chips[1].label(), "125.50");
        assert_eq!(chips[2].label(), "$2.25");
        let card = quota_card(&accounts[0], &chips[1]);
        assert_eq!(
            card.summary,
            LimitsSummary::Details(vec![
                "125.50 of 2500.00 credits used".into(),
                "2374.5 credits left".into(),
            ])
        );
        assert!(
            card.notes
                .iter()
                .any(|note| note == "Billing cycle resets now (2026-12-01)")
        );
        let bar = card
            .credit
            .as_ref()
            .expect("a credit-billed card draws a bar");
        assert!((bar.fraction - 125.5 / 2500.).abs() < 1e-4);
        assert_eq!(bar.reset, None, "the note states the reset, with its date");
        let cursor = quota_card(&accounts[1], &chips[2]);
        assert_eq!(
            cursor.summary,
            LimitsSummary::Details(vec![
                "$2.25 of $90.00 used".into(),
                "$87.75 left".into(),
                "on-demand $0.00 of $25000.00".into(),
            ])
        );
        let note = cursor
            .notes
            .iter()
            .find(|note| note.starts_with("Billing cycle resets in "))
            .expect("relative cycle note");
        assert!(note.ends_with("(2099-01-01)"), "{note}");
        assert!(
            !cursor.notes.iter().any(|note| note.contains("T00:00")),
            "raw timestamp leaked"
        );
    }

    #[test]
    fn billed_chips_take_their_colour_from_the_cycle_spend() {
        let mut accounts =
            crate::accounts::parse(r#"{"providers":[{"id":"openai","status":"available"}]}"#)
                .unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"OpenAI (ChatGPT)","account":{"label":"business","display_name":"Business","kind":"credits","active":true},"limits":[],"credits":{"state":"known","unit":"credits","balance":250,"used":2250,"limit":2500,"summary":"250 credits left · 2250 of 2500 credits used"}}
        ]}"#,
        );
        let chip = &quota_chips_with(&accounts, false)[0];
        assert_eq!(chip.label(), "2250.00");
        assert_eq!(chip.percent, None);
        assert!((chip.ramp_percent().unwrap() - 90.).abs() < 0.01);
    }

    #[test]
    fn a_login_without_limits_never_shows_estimated_cost_as_spend() {
        let mut accounts = crate::accounts::parse(
            r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"}]}"#,
        )
        .unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"Anthropic (Claude)","limits":[],"extra_info":[["Account label","spare"],["Usage","Unknown (this account reports no limits)"],["Today","15.978 Mil in · 94,665 out · $4.38 est."]]}
        ]}"#,
        );
        let chip = &quota_chips_with(&accounts, false)[0];
        assert_eq!(chip.label(), "—");
        assert_eq!(
            chip.detail,
            vec![
                "Unknown (this account reports no limits)".to_string(),
                "Today: $4.38 est. (API-equivalent, not a bill)".to_string(),
            ]
        );
    }

    #[test]
    fn footer_chips_show_tightest_window_and_tooltip_lists_all() {
        let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"claude","status":"available"},{"id":"openai","status":"available"}]}"#).unwrap();
        accounts[0].limits = vec![
            UsageLimit {
                name: "5-hour window".into(),
                usage_percent: 0.,
                reset_in: Some("4h".into()),
            },
            UsageLimit {
                name: "7-day window".into(),
                usage_percent: 28.,
                reset_in: Some("1d 18h".into()),
            },
        ];
        accounts[1].limits.push(UsageLimit {
            name: "7-day window".into(),
            usage_percent: 99.,
            reset_in: Some("7h".into()),
        });
        let chips = quota_chips_with(&accounts, false);
        let labels: Vec<_> = chips.iter().map(|c| (c.logo.as_str(), c.label())).collect();
        assert_eq!(
            labels,
            vec![("claude", "72%".into()), ("openai", "1%".into())]
        );
        assert_eq!(quota_chips_with(&accounts, true)[0].value, "28% used");
        assert!(chips[0].detail.iter().all(|line| line.contains("% left")));
        let LimitsSummary::Limits(windows) = quota_card(&accounts[0], &chips[0]).summary else {
            panic!("missing quota windows")
        };
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].reset_in.as_deref(), Some("4h"));
        assert_eq!(windows[1].reset_in.as_deref(), Some("1d 18h"));
        // Unreported windows are never fabricated.
        accounts[1].limits[0].usage_percent = f32::NAN;
        assert_eq!(quota_chips(&accounts)[1].label(), "—");
    }

    #[gpui::test]
    fn context_overlay_keeps_long_draft_and_scrolled_transcript_in_place(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, _) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("usage-scroll".into(), None, None, bridge, cx));
        let window = vcx.update(|window, cx| {
            Panel::connect_input(&panel, cx);
            window.window_handle()
        });
        let draft = "An unsent draft with a long editor.\n".repeat(70);
        vcx.simulate_window_resize(window, gpui::size(px(1100.), px(650.)));
        panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-sonnet-4-6".into());
            *panel.items = (0..80)
                .map(|index| Item::Assistant(format!("Transcript row {index}")))
                .collect();
            panel
                .input
                .update(cx, |input, cx| input.set_content(draft.clone().into(), cx));
            cx.notify();
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        panel.update(vcx, |panel, cx| panel.scroll_transcript_direct(400.0, cx));
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);

        let geometry = |panel: &Panel, _app: &App| {
            let top = panel.transcript_list.logical_scroll_top();
            (
                panel.transcript_list.viewport_bounds(),
                panel.test_scroll_offset_y(),
                top.item_ix,
                top.offset_in_item,
                panel.transcript_end_pad,
            )
        };
        let before = panel.read_with(vcx, geometry);
        assert_ne!(before.1, px(0.), "exercise a scrolled transcript");
        let composer = vcx.debug_bounds("composer").unwrap();
        let input = vcx.debug_bounds("prompt-input").unwrap();
        let trigger = vcx.debug_bounds("panel-context-meter").unwrap();

        for open in [true, false] {
            vcx.simulate_click(trigger.center(), Default::default());
            vcx.run_until_parked();
            scroll_momentum_tests::settle(vcx);
            assert_eq!(vcx.debug_bounds("composer").unwrap(), composer);
            assert_eq!(vcx.debug_bounds("prompt-input").unwrap(), input);
            assert_eq!(panel.read_with(vcx, geometry), before);
            panel.read_with(vcx, |panel, cx| {
                assert_eq!(panel.input.read(cx).content.as_ref(), draft);
            });
            let overlay = vcx.debug_bounds("context-usage");
            assert_eq!(overlay.is_some(), open);
            if let Some(overlay) = overlay {
                assert_eq!(overlay.left(), composer.left());
                assert_eq!(overlay.right(), composer.right());
                assert!(overlay.bottom() < composer.top());
            }
        }
    }

    #[gpui::test]
    fn work_context_without_compact_threshold_shows_model_window_before_click(
        cx: &mut gpui::TestAppContext,
    ) {
        let id = crate::harness::remote_session_id("work", "session-context");
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new(id.clone(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("cursor".into());
            panel.prime_context_meter(cx);
        });
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("expected meter")
        };
        let breakdown = serde_json::from_value(serde_json::json!({"session_id":"session-context", "estimated":false, "total_tokens":117658,"categories":[],"meter":{"state":"saved", "source":"provider_reported", "occupied_tokens":117658,"model_window_tokens":200000}})).unwrap();
        reply
            .try_send(crate::harness::ContextInspection {
                breakdown: Some(breakdown),
                shake_supported: false,
            })
            .unwrap();
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-meter-value-59%").is_some());
        assert!(vcx.debug_bounds("context-usage").is_none());
        panel.read_with(vcx, |p, _| {
            assert!(p.context_display().description().ends_with("model window"))
        });
    }

    #[gpui::test]
    fn remote_context_meter_tracks_usage_and_unlocks_actions_on_idle(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::harness::{ContextBreakdownTarget, ContextInspection};
        use jcode_sdk::api::{
            ContextActionForecast, ContextActionStatus, ContextBreakdown, ContextMeter,
            ContextMeterState, ContextOccupancySource, ShakeToolsAction,
        };

        let session_id = crate::harness::remote_session_id("work", "session-context");
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new(session_id.clone(), None, None, bridge, cx));
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("anthropic".into());
            panel.prime_context_meter(cx);
        });
        vcx.run_until_parked();

        let inspection = |tokens, state, status: Option<ContextActionStatus>| ContextInspection {
            breakdown: Some(ContextBreakdown {
                session_id: Some("session-context".into()),
                model: None,
                total_tokens: Some(tokens),
                limit_tokens: Some(500_000),
                estimated: true,
                categories: Vec::new(),
                meter: Some(ContextMeter {
                    state,
                    occupied_tokens: Some(tokens),
                    compaction_threshold_tokens: Some(400_000),
                    source: ContextOccupancySource::ProviderReported,
                    ..Default::default()
                }),
                residual_tokens: None,
                on_demand_tools: None,
                action_forecast: status.map(ContextActionForecast::unavailable),
                conversation: None,
            }),
            shake_supported: true,
        };
        let Ok(Command::ReadContextBreakdown { target, reply }) = commands.try_recv() else {
            panic!("attached remote ring did not request its policy");
        };
        assert!(matches!(target, ContextBreakdownTarget::SessionMeter(id) if id == session_id));
        reply
            .try_send(inspection(300_000, ContextMeterState::Live, None))
            .unwrap();
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-meter-value-75%").is_some());

        let status = |status: &str| ApiEvent::SessionStatus {
            session_id: session_id.clone(),
            status: status.into(),
            pending_soft_interrupts: None,
        };
        panel.update(vcx, |panel, cx| {
            panel.apply(&status("running"), cx);
            for output in [0, 4_000] {
                panel.apply(
                    &ApiEvent::TokenUsage {
                        session_id: session_id.clone(),
                        input: 7_600,
                        output,
                        cache_read_input: Some(370_000),
                        cache_creation_input: Some(5_000),
                        effective_budget: Some(500_000),
                    },
                    cx,
                );
            }
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage").is_none());
        assert!(vcx.debug_bounds("context-meter-value-96%").is_some());
        assert!(commands.try_recv().is_err(), "usage pushes must not poll");

        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), Default::default());
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { target, reply }) = commands.try_recv() else {
            panic!("opened remote Context Usage did not request a breakdown");
        };
        assert!(matches!(target, ContextBreakdownTarget::Session(id) if id == session_id));
        reply
            .try_send(inspection(
                300_000,
                ContextMeterState::Saved,
                Some(ContextActionStatus::Busy),
            ))
            .unwrap();
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("context-usage-value-382.6K / 400K")
                .is_some()
        );
        for action in ["context-usage-compact", "context-usage-shake"] {
            let button = vcx.debug_bounds(action).unwrap();
            vcx.simulate_click(button.center(), Default::default());
        }
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "active context cannot be mutated"
        );

        // A remote idle snapshot can settle activity without a TurnDone.
        panel.update(vcx, |panel, cx| panel.apply(&status("idle"), cx));
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { target, reply }) = commands.try_recv() else {
            panic!("idle did not replace the Busy breakdown without reopening it");
        };
        assert!(matches!(target, ContextBreakdownTarget::Session(id) if id == session_id));
        for action in ["context-usage-compact", "context-usage-shake"] {
            let button = vcx.debug_bounds(action).unwrap();
            vcx.simulate_click(button.center(), Default::default());
        }
        vcx.run_until_parked();
        assert!(commands.try_recv().is_err(), "runtime still reported Busy");
        reply
            .try_send(inspection(382_600, ContextMeterState::Live, None))
            .unwrap();
        vcx.run_until_parked();
        assert!(commands.try_recv().is_err(), "Busy clicks must not queue");
        let shake = vcx.debug_bounds("context-usage-shake").unwrap();
        vcx.simulate_click(shake.center(), Default::default());
        vcx.run_until_parked();
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::ShakeTools { session_id: target, action: ShakeToolsAction::Preview, .. })
                if target == session_id
        ));
    }

    #[gpui::test]
    fn context_meter_opens_read_only_usage_and_can_reopen(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("usage-session".into(), None, None, bridge, cx));
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-sonnet-4-6".into());
            panel.provider = Some("anthropic".into());
            panel.apply(
                &ApiEvent::ContextOccupancy {
                    session_id: "usage-session".into(),
                    prompt_tokens: 41_000,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        let item_count = panel.read_with(vcx, |panel, _| panel.items.len());
        assert!(vcx.debug_bounds("context-usage").is_none());
        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage").is_some());
        assert!(vcx.debug_bounds("context-usage-compact").is_some());
        assert!(vcx.debug_bounds("context-usage-shake").is_some());
        assert!(vcx.debug_bounds("context-usage-billing-marker").is_none());
        let Ok(Command::ReadContextBreakdown { target, reply }) = commands.try_recv() else {
            panic!("Context Usage did not inspect the session");
        };
        assert!(
            matches!(target, crate::harness::ContextBreakdownTarget::Session(id) if id == "usage-session")
        );
        reply
            .try_send(crate::harness::ContextInspection {
                breakdown: Some(jcode_sdk::api::ContextBreakdown {
                    meter: Some(jcode_sdk::api::ContextMeter {
                        occupied_tokens: Some(41_000),
                        compaction_threshold_tokens: Some(65_000),
                        model_window_tokens: Some(200_000),
                        long_context_pricing_above_input_tokens: Some(30_000),
                        source: jcode_sdk::api::ContextOccupancySource::ProviderReported,
                        ..Default::default()
                    }),
                    residual_tokens: Some(-3_000),
                    on_demand_tools: None,
                    conversation: Some(jcode_sdk::api::ContextConversationBreakdown {
                        total_tokens: Some(25_000),
                        parts: vec![
                            jcode_sdk::api::ContextConversationPart {
                                kind: jcode_sdk::api::ConversationPart::ToolResults,
                                tokens: 20_000,
                                tools: vec![jcode_sdk::api::ContextConversationTool {
                                    name: "bash".into(),
                                    tokens: 12_000,
                                }],
                            },
                            jcode_sdk::api::ContextConversationPart {
                                kind: jcode_sdk::api::ConversationPart::ToolCalls,
                                tokens: 5_000,
                                tools: Vec::new(),
                            },
                        ],
                    }),
                    session_id: Some("usage-session".into()),
                    model: Some("claude-sonnet-4-6".into()),
                    total_tokens: Some(41_000),
                    limit_tokens: Some(200_000),
                    estimated: true,
                    action_forecast: Some(jcode_sdk::api::ContextActionForecast {
                        current_tokens: Some(44_000),
                        compact: None,
                        shake: None,
                        compact_measurement: None,
                        compact_status: Some(jcode_sdk::api::ContextActionStatus::SavingsUnknown),
                        shake_status: Some(jcode_sdk::api::ContextActionStatus::Unsupported),
                    }),
                    categories: vec![
                        jcode_sdk::api::ContextBreakdownCategory {
                            kind: jcode_sdk::api::ContextBreakdownKind::BuiltinTools,
                            tokens: Some(11_000),
                        },
                        jcode_sdk::api::ContextBreakdownCategory {
                            kind: jcode_sdk::api::ContextBreakdownKind::Conversation,
                            tokens: Some(25_000),
                        },
                        jcode_sdk::api::ContextBreakdownCategory {
                            kind: jcode_sdk::api::ContextBreakdownKind::Snapcompact,
                            tokens: Some(8_000),
                        },
                    ],
                }),
                shake_supported: false,
            })
            .unwrap();
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-breakdown").is_some());
        assert!(vcx.debug_bounds("context-usage-row-Tool results").is_none());
        assert!(vcx.debug_bounds("context-usage-row-bash").is_none());
        assert!(vcx.debug_bounds("context-usage-row-Tool calls").is_none());
        assert!(
            vcx.debug_bounds("context-usage-provider-side-note")
                .is_none()
        );
        assert!(vcx.debug_bounds("context-usage-value-41K / 200K").is_some());
        assert!(vcx.debug_bounds("context-usage-threshold-label").is_some());
        // The bar shows the ring alone: a 14pt gauge centered on a square
        // 22pt button, tagged with the reading the tooltip spells out.
        let reading = vcx.debug_bounds("context-meter-value-63%").unwrap();
        let ring = vcx.debug_bounds("panel-context-ring").unwrap();
        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        assert_eq!(ring.size, gpui::size(px(14.), px(14.)));
        assert_eq!(reading, ring, "no text beside the ring");
        assert_eq!(meter.size, gpui::size(px(22.), px(22.)));
        assert_eq!(ring.center(), meter.center());
        assert!(vcx.debug_bounds("context-meter-value-41k / 65k").is_none());
        let bar = vcx.debug_bounds("context-usage-bar").unwrap();
        let tools = vcx
            .debug_bounds("context-usage-segment-Tool definitions")
            .unwrap();
        let chat = vcx
            .debug_bounds("context-usage-segment-Conversation")
            .unwrap();
        assert!((1. ..=3.).contains(&f32::from(chat.left() - tools.right())));
        let checkpoint = vcx
            .debug_bounds("context-usage-segment-Snapcompact checkpoint")
            .unwrap();
        assert!((1. ..=3.).contains(&f32::from(checkpoint.left() - chat.right())));
        let occupied_width = f32::from(bar.size.width) * (41. / 200.);
        assert!((f32::from(checkpoint.right() - bar.left()) - occupied_width + 2.).abs() <= 1.);
        let marker = vcx.debug_bounds("context-usage-billing-marker").unwrap();
        let marker_offset = f32::from(bar.size.width) * (30. / 200.);
        assert!((f32::from(marker.left() - bar.left()) - marker_offset).abs() <= 1.);
        assert!(vcx.debug_bounds("context-usage-billing-label").is_some());
        let compact = vcx.debug_bounds("context-usage-compact").unwrap();
        let shake = vcx.debug_bounds("context-usage-shake").unwrap();
        let status = vcx.debug_bounds("context-usage-compact-savings").unwrap();
        assert!(compact.contains(&status.center()));
        assert!(compact.bottom() <= shake.top());
        assert_eq!(compact.left(), shake.left());
        assert!(bar.bottom() < compact.top());
        let threshold = vcx.debug_bounds("context-usage-threshold-marker").unwrap();
        let threshold_offset = f32::from(bar.size.width) * (65. / 200.);
        assert!((f32::from(threshold.left() - bar.left()) - threshold_offset).abs() <= 1.);
        let tool_row = vcx
            .debug_bounds("context-usage-row-Tool definitions")
            .unwrap();
        let chat_row = vcx.debug_bounds("context-usage-row-Conversation").unwrap();
        let tools_count = vcx
            .debug_bounds("context-usage-count-Tool definitions-11K")
            .unwrap();
        let chat_count = vcx
            .debug_bounds("context-usage-count-Conversation-25K")
            .unwrap();
        let checkpoint_count = vcx
            .debug_bounds("context-usage-count-Snapcompact checkpoint-8K")
            .unwrap();
        let free_count = vcx
            .debug_bounds("context-usage-count-Remaining-24K")
            .unwrap();
        assert!(tool_row.bottom() <= chat_row.top());
        assert!(tool_row.contains(&tools_count.center()));
        assert!(chat_row.contains(&chat_count.center()));
        assert_eq!(tools_count.right(), chat_count.right());
        assert_eq!(tools_count.right(), checkpoint_count.right());
        assert_eq!(tools_count.right(), free_count.right());
        assert!(checkpoint_count.top() > chat_count.bottom());
        assert!(free_count.top() > checkpoint_count.bottom());
        let click_row = |vcx: &mut gpui::VisualTestContext, selector: &'static str| {
            let row = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_click(row.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
        };
        click_row(vcx, "context-usage-row-Conversation");
        assert!(
            vcx.debug_bounds("context-usage-segment-Conversation")
                .is_none()
        );
        let results = vcx
            .debug_bounds("context-usage-segment-Tool results")
            .unwrap();
        let calls = vcx
            .debug_bounds("context-usage-segment-Tool calls")
            .unwrap();
        assert_eq!(results.left(), chat.left());
        assert!((f32::from(calls.right() - chat.right())).abs() <= 1.);
        assert!(
            vcx.debug_bounds("context-usage-count-Tool results-20K")
                .is_some()
        );
        assert!(vcx.debug_bounds("context-usage-row-bash").is_none());
        click_row(vcx, "context-usage-row-Tool results");
        let bash = vcx.debug_bounds("context-usage-segment-bash").unwrap();
        assert!(bash.size.width < results.size.width);
        assert!(vcx.debug_bounds("context-usage-count-bash-12K").is_some());
        let other = vcx.debug_bounds("context-usage-segment-Other").unwrap();
        assert!(bash.right() <= other.left());
        assert_eq!(other.right(), results.right());
        assert!(vcx.debug_bounds("context-usage-count-Other-8K").is_some());
        click_row(vcx, "context-usage-row-Conversation");
        assert!(vcx.debug_bounds("context-usage-row-bash").is_none());
        assert_eq!(
            vcx.debug_bounds("context-usage-segment-Conversation"),
            Some(chat)
        );
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.items.len()),
            item_count
        );
        assert!(commands.try_recv().is_err());
        let shake = vcx.debug_bounds("context-usage-shake").unwrap();
        vcx.simulate_click(shake.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "unavailable Shake must not run Compact"
        );
        assert!(vcx.debug_bounds("context-usage-close").is_none());
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage").is_none());
        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage").is_some());
        assert!(vcx.debug_bounds("context-usage-breakdown").is_none());
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("Context Usage did not refresh when reopened");
        };

        use jcode_sdk::api::{ShakeToolsAction, ShakeToolsResult, ShakeToolsStats};
        let shake = vcx.debug_bounds("context-usage-shake").unwrap();
        vcx.simulate_click(shake.center(), gpui::Modifiers::default());
        vcx.simulate_click(shake.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "an early Shake click must wait for inspection"
        );
        reply
            .try_send(crate::harness::ContextInspection {
                shake_supported: true,
                ..Default::default()
            })
            .unwrap();
        vcx.run_until_parked();
        let Ok(Command::ShakeTools {
            session_id,
            action: ShakeToolsAction::Preview,
            reply: shake_reply,
        }) = commands.try_recv()
        else {
            panic!("Shake tools did not preview the selected session");
        };
        assert_eq!(session_id, "usage-session");
        assert!(
            commands.try_recv().is_err(),
            "a pending preview cannot run twice"
        );
        shake_reply
            .try_send(Ok(ShakeToolsResult::Preview {
                confirmation: "only-this-preview".into(),
                cache_at_risk: true,
                stats: ShakeToolsStats {
                    outputs_elided: 1,
                    estimated_tokens_saved: 5_000,
                },
            }))
            .unwrap();
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "preview must not apply without confirmation"
        );
        let confirm = vcx.debug_bounds("context-usage-shake-confirm").unwrap();
        vcx.simulate_click(confirm.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let Ok(Command::ShakeTools {
            session_id,
            action: ShakeToolsAction::Apply { confirmation },
            reply,
        }) = commands.try_recv()
        else {
            panic!("the confirmation did not apply Shake");
        };
        assert_eq!(session_id, "usage-session");
        assert_eq!(confirmation, "only-this-preview");
        reply.try_send(Err("Session is busy".into())).unwrap();
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-result").is_some());
        assert!(commands.try_recv().is_err());

        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown {
            reply: stale_breakdown,
            ..
        }) = commands.try_recv()
        else {
            panic!("missing breakdown request before the early Compact click");
        };
        let compact = vcx.debug_bounds("context-usage-compact").unwrap();
        vcx.simulate_click(compact.center(), gpui::Modifiers::default());
        vcx.simulate_click(compact.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "an early Compact click must wait for inspection"
        );
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(
            stale_breakdown
                .try_send(crate::harness::ContextInspection::default())
                .is_err()
        );
        assert!(
            commands.try_recv().is_err(),
            "closing cancels an unsent Compact action"
        );

        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("missing breakdown request after cancellation");
        };
        let compact = vcx.debug_bounds("context-usage-compact").unwrap();
        vcx.simulate_click(compact.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        reply
            .try_send(crate::harness::ContextInspection::default())
            .unwrap();
        vcx.run_until_parked();
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SessionOperation { session_id, operation: SessionOperation::Compact })
                if session_id == "usage-session"
        ));
        let compact = vcx.debug_bounds("context-usage-compact").unwrap();
        vcx.simulate_click(compact.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "a pending action cannot run twice"
        );
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::Compacted {
                    session_id: "usage-session".into(),
                    message: "Context compaction queued.".into(),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-result").is_none());
        assert!(
            vcx.debug_bounds("context-usage-compact-Compact queued…")
                .is_some()
        );
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::CompactionDivider {
                    session_id: "usage-session".into(),
                    content: "compacting".into(),
                    running: true,
                    method: None,
                    trigger: Some("manual".into()),
                    pre_tokens: None,
                    post_tokens: None,
                },
                cx,
            )
        });
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("context-usage-compact-Compacting…")
                .is_some()
        );
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::CompactionDivider {
                    session_id: "usage-session".into(),
                    content: "compacted · 41k→10k".into(),
                    running: false,
                    method: Some("summary".into()),
                    trigger: Some("manual".into()),
                    pre_tokens: Some(41_000),
                    post_tokens: Some(10_000),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-result").is_some());
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("completion must refresh the open popover");
        };
        let inspection = |tokens| crate::harness::ContextInspection {
            breakdown: Some(jcode_sdk::api::ContextBreakdown {
                meter: Some(jcode_sdk::api::ContextMeter {
                    occupied_tokens: Some(tokens),
                    state: jcode_sdk::api::ContextMeterState::Live,
                    source: jcode_sdk::api::ContextOccupancySource::ProviderReported,
                    compaction_threshold_tokens: Some(65_000),
                    ..Default::default()
                }),
                session_id: Some("usage-session".into()),
                model: Some("claude-sonnet-4-6".into()),
                total_tokens: Some(tokens),
                limit_tokens: Some(200_000),
                estimated: true,
                residual_tokens: None,
                on_demand_tools: None,
                action_forecast: None,
                conversation: None,
                categories: vec![],
            }),
            shake_supported: false,
        };
        reply.try_send(inspection(10_000)).unwrap();
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-value-10K / 65K").is_some());
        let compact = vcx.debug_bounds("context-usage-compact").unwrap();
        vcx.simulate_click(compact.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SessionOperation {
                operation: SessionOperation::Compact,
                ..
            })
        ));
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::BackgroundProgress {
                    session_id: "usage-session".into(),
                    task_id: "context-compaction".into(),
                    label: "Context compaction".into(),
                    summary: "Compaction failed: provider unavailable".into(),
                    detail: None,
                    percent: None,
                    done: true,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage").is_some());
        assert!(vcx.debug_bounds("context-usage-result").is_some());
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("failure must refresh the open popover");
        };
        reply.try_send(inspection(12_000)).unwrap();
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-value-12K / 65K").is_some());
        assert!(vcx.debug_bounds("context-usage-result").is_some());
        let input = vcx.debug_bounds("prompt-input").unwrap();
        vcx.simulate_click(input.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage").is_none());
    }

    #[gpui::test]
    fn context_usage_discards_waiting_shake_on_session_switch(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("old-session".into(), None, None, bridge, cx));
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-sonnet-4-6".into());
            panel.provider = Some("anthropic".into());
            panel.apply(
                &ApiEvent::ContextOccupancy {
                    session_id: "old-session".into(),
                    prompt_tokens: 41_000,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown {
            target: crate::harness::ContextBreakdownTarget::Session(session_id),
            reply,
        }) = commands.try_recv()
        else {
            panic!("missing old-session breakdown request");
        };
        assert_eq!(session_id, "old-session");
        let shake = vcx.debug_bounds("context-usage-shake").unwrap();
        vcx.simulate_click(shake.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(commands.try_recv().is_err());

        panel.update(vcx, |panel, cx| {
            let session = serde_json::from_value(
                serde_json::json!({ "session_id": "new-session", "status": "idle" }),
            )
            .unwrap();
            panel.attach_startup_session(session, cx);
        });
        vcx.run_until_parked();
        assert!(
            reply
                .try_send(crate::harness::ContextInspection {
                    shake_supported: true,
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            commands.try_recv().is_err(),
            "a stale click must not run Shake in either session"
        );
        assert!(vcx.debug_bounds("context-usage-shake-confirm").is_none());
    }

    #[gpui::test]
    fn context_meter_uses_prompt_occupancy_not_billing_totals(cx: &mut gpui::TestAppContext) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("usage-session", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, cx| {
                for (provider, input, read, write, expected) in [
                    ("openai", 100_000, Some(28_000), None, 100_000),
                    ("anthropic", 10_000, Some(80_000), Some(5_000), 95_000),
                    ("openai", 5_000, None, None, 5_000),
                ] {
                    panel.provider = Some(provider.into());
                    panel.apply(
                        &ApiEvent::TokenUsage {
                            session_id: "usage-session".into(),
                            input,
                            output: 8_000,
                            cache_read_input: read,
                            cache_creation_input: write,
                            effective_budget: None,
                        },
                        cx,
                    );
                    assert_eq!(panel.context_display().occupied_tokens(), Some(expected));
                }
            });
            workspace
        });
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn replayed_context_occupancy_paints_the_meter_without_turn_usage(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("restored-context", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, cx| {
                panel.provider = Some("anthropic".into());
                // The daemon replays this when the panel attaches after a
                // restart, so the ring is filled before the next turn.
                panel.apply(
                    &ApiEvent::ContextOccupancy {
                        session_id: "restored-context".into(),
                        prompt_tokens: 41_000,
                    },
                    cx,
                );
                assert_eq!(panel.context_display().occupied_tokens(), Some(41_000));
                assert!(
                    panel.response_stats.finish().is_none(),
                    "a replayed snapshot must not claim a turn's usage"
                );
            });
            workspace
        });
        vcx.run_until_parked();
    }

    #[test]
    fn remote_jcode_capability_reaches_the_provider_strip() {
        for (models, visible) in [(true, true), (false, false)] {
            let report: jcode_sdk::api::RemoteProviderUsage =
                serde_json::from_value(serde_json::json!({
                    "provider_name": "Jcode Subscription", "models": models,
                    "limits": [], "account": null, "credits": null, "error": false
                }))
                .unwrap();
            let accounts =
                crate::accounts::from_remote_usage(Vec::new(), Vec::new(), Some(vec![report]));
            assert_eq!(
                quota_chips_with(&accounts, false)
                    .iter()
                    .any(|chip| chip.logo == "jcode"),
                visible
            );
        }
    }

    #[test]
    fn labelled_opencode_go_quotas_hide_only_the_unlabelled_local_tally() {
        let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"opencode-go","display_name":"OpenCode Go","status":"available"}]}"#).unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[
            {"provider_name":"OpenCode Go (API key)","limits":[],"extra_info":[["Local spend (this machine)","$0.00 today"]]},
            {"provider_name":"OpenCode Go (API key) [first]","limits":[{"name":"Weekly","usage_percent":25.0}]},
            {"provider_name":"OpenCode Go (API key) [second]","limits":[{"name":"Weekly","usage_percent":60.0}]}
        ]}"#,
        );
        let chips = quota_chips_with(&accounts, false);
        assert_eq!(chips.len(), 2);
        assert_eq!(chips[0].account.as_deref(), Some("first"));
        assert_eq!(chips[0].percent, Some(25.0));
        assert_eq!(chips[1].account.as_deref(), Some("second"));
        assert_eq!(chips[1].percent, Some(60.0));
        // A real unlabelled quota remains visible and no labelled report means
        // the standalone local tally remains unchanged.
        accounts[0].usage_reports[0].limits.push(UsageLimit {
            name: "Weekly".into(),
            usage_percent: 10.0,
            reset_in: None,
        });
        assert_eq!(quota_chips_with(&accounts, false).len(), 3);
        // A non-finite reading is not drawable, but its report still carries a
        // quota and must not be mistaken for a synthetic spend-only report.
        accounts[0].usage_reports[0].limits[0].usage_percent = f32::NAN;
        assert_eq!(quota_chips_with(&accounts, false).len(), 3);
        accounts[0].usage_reports.truncate(1);
        accounts[0].usage_reports[0].limits.clear();
        assert_eq!(quota_chips_with(&accounts, false)[0].label(), "$0.00");
    }

    #[test]
    fn provider_strip_requires_confirmed_jcode_models_without_hiding_other_providers() {
        for (field, visible) in [("true", true), ("false", false), ("null", false)] {
            let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"jcode","display_name":"Jcode Subscription","status":"available"},{"id":"cerebras","display_name":"cerebras","status":"available"}]}"#).unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                &format!(
                    r#"{{"providers":[{{"provider_name":"Jcode Subscription","models":{field}}}]}}"#
                ),
            );
            let chips = quota_chips_with(&accounts, false);
            assert_eq!(chips.iter().any(|chip| chip.logo == "jcode"), visible);
            assert!(chips.iter().any(|chip| chip.logo == "cerebras"));
        }
    }

    #[test]
    fn footer_chips_show_opencode_go_windows_and_money_when_no_quota() {
        let mut accounts = crate::accounts::parse(
            r#"{"providers":[
                {"id":"opencode-go","status":"available","auth_kind":"API key"},
                {"id":"openrouter","status":"available","auth_kind":"API key"},
                {"id":"deepseek","status":"available","auth_kind":"API key"}
            ]}"#,
        )
        .unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[
                {"provider_name":"OpenCode Go (API key)","limits":[
                    {"name":"Rolling window","usage_percent":23.0,"reset_in":"4h"},
                    {"name":"Weekly window","usage_percent":9.0,"reset_in":"1d"},
                    {"name":"Monthly window","usage_percent":4.0,"reset_in":"30d"}
                ],"extra_info":[],"error":null},
                {"provider_name":"OpenRouter","limits":[],
                 "extra_info":[["Balance","$12.34 / $20.00"],["Today","$0.42"]],"error":null}
            ]}"#,
        );
        let chips = quota_chips_with(&accounts, false);
        let labels: Vec<(&str, String)> = chips
            .iter()
            .map(|chip| (chip.logo.as_str(), chip.label()))
            .collect();
        assert_eq!(
            labels,
            vec![
                ("opencode-go", "77%".to_string()),
                ("openrouter", "$12.34".to_string()),
                ("deepseek", "—".to_string())
            ]
        );
        let LimitsSummary::Limits(windows) = quota_card(&accounts[0], &chips[0]).summary else {
            panic!("missing quota windows")
        };
        assert_eq!(windows[0].name, "Rolling window");
        assert_eq!(windows[0].usage_percent, 23.0);
        assert_eq!(windows[2].name, "Monthly window");
        assert_eq!(windows[2].reset_in.as_deref(), Some("30d"));
        assert_eq!(chips[2].detail, ["Usage unavailable"]);
    }

    /// The strip lists a key provider only for a reading it really has: an
    /// exhausted window is a true 0% left and stays; a pay-per-token key with
    /// no window and no balance has nothing to say and is not listed.
    #[test]
    fn an_exhausted_key_window_stays_and_a_quotaless_key_is_not_listed() {
        let mut accounts = crate::accounts::parse(
            r#"{"providers":[
                {"id":"opencode","display_name":"OpenCode Zen","status":"available","auth_kind":"API key"},
                {"id":"opencode-go","display_name":"OpenCode Go","status":"available","auth_kind":"API key"},
                {"id":"openrouter","display_name":"OpenRouter","status":"available","auth_kind":"API key"}
            ]}"#,
        )
        .unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[
                {"provider_name":"OpenCode Go (API key)","limits":[
                    {"name":"Rolling window","usage_percent":0.0},
                    {"name":"Weekly window","usage_percent":75.0},
                    {"name":"Monthly window","usage_percent":100.0}
                ],"extra_info":[["Last used","today"]],"error":null},
                {"provider_name":"OpenCode Zen (API key)","limits":[],"extra_info":[["Last used","today"]],"error":null},
                {"provider_name":"OpenRouter","limits":[],"extra_info":[],"error":null}
            ]}"#,
        );
        let chips = quota_chips_with(&accounts, false);
        let listed: Vec<_> = chips
            .iter()
            .map(|chip| (chip.logo.as_str(), chip.label()))
            .collect();
        assert_eq!(
            listed,
            vec![
                ("opencode", "—".to_string()),
                ("opencode-go", "0%".to_string()),
                ("openrouter", "—".to_string())
            ]
        );
    }

    #[gpui::test]
    fn opencode_go_quota_pill_paints_in_the_composer(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"opencode-go","status":"available","auth_kind":"API key","method":"API key (`OPENCODE_GO_API_KEY`)"}]}"#,
            )
            .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"OpenCode Go (API key)","limits":[
                    {"name":"Rolling window","usage_percent":23.0,"reset_in":"4h"},
                    {"name":"Weekly window","usage_percent":9.0,"reset_in":"1d"}
                ],"extra_info":[],"error":null}]}"#,
            );
            cx.set_global(StatusAccounts(accounts));
        });
        let (_workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("opencode-go-session", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, _| {
                panel.provider = Some("opencode-go".into());
                panel.auth_method = Some("api key".into());
                panel.model = Some("kimi-k2.5".into());
            });
            workspace
        });
        vcx.run_until_parked();
        // Quota moved to the sidebar's bottom block; the composer bar paints
        // no provider figure at all now.
        assert!(vcx.debug_bounds("panel-quota-opencode-go").is_none());
        let chips = vcx.update(|_, cx| {
            quota_chips_with(
                &cx.try_global::<StatusAccounts>().expect("accounts").0,
                false,
            )
        });
        let chip = chips
            .iter()
            .find(|chip| chip.logo == "opencode-go")
            .expect("OpenCode Go reports a quota window");
        assert_eq!(chip.value, "77% left");
    }

    #[test]
    fn active_limits_match_credentials_not_model_family() {
        let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"openai","status":"available"},{"id":"openai-api","status":"available"},{"id":"openrouter","status":"available"}]}"#).unwrap();
        accounts[0].limits.push(UsageLimit {
            name: "5 hour".into(),
            usage_percent: 25.,
            reset_in: Some("2h".into()),
        });
        assert_eq!(
            active_limits(&accounts, Some("openai"), Some("oauth"))
                .unwrap()
                .len(),
            1
        );
        assert!(
            active_limits(&accounts, Some("openai"), Some("api key"))
                .unwrap()
                .is_empty()
        );
        assert!(
            active_limits(&accounts, Some("openrouter"), Some("api key"))
                .unwrap()
                .is_empty()
        );
        assert!(active_limits(&accounts, Some("openai"), None).is_none());
        assert!(active_limits(&accounts, None, None).is_none());
    }

    #[gpui::test]
    fn status_rows_wrap_with_bounded_height_and_visible_controls(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("fixed-status-row", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        let handle = vcx.update(|window, _| window.window_handle());
        for width in [1440., 640., 400., 320.] {
            vcx.simulate_window_resize(handle, gpui::size(px(width), px(600.)));
            for populated in [false, true] {
                for status in [
                    "idle",
                    "running_tools",
                    "disconnected with a long status message",
                ] {
                    panel.update(vcx, |panel, cx| {
                        panel.model = populated.then(|| "a-very-long-model-name".repeat(4));
                        panel.provider = populated.then(|| "openai".into());
                        panel.auth_method = populated.then(|| "oauth".into());
                        panel.working_dir = Some("/a/very/long/working/directory".repeat(4));
                        panel.reasoning_effort = Some("high".into());
                        panel.status = status.into();
                        cx.notify();
                    });
                    vcx.run_until_parked();
                    let row = vcx.debug_bounds("panel-meta").expect("status row");
                    // Three bounded groups may wrap, but long metadata/status
                    // text must never create unbounded footer height.
                    assert!(
                        row.size.height >= px(22.) && row.size.height <= px(90.),
                        "width={width}, status={status}: {row:?}"
                    );
                    for selector in ["panel-build", "panel-status", "panel-usage"] {
                        if let Some(child) = vcx.debug_bounds(selector) {
                            assert!(child.top() >= row.top(), "{selector}: {child:?}");
                            assert!(child.bottom() <= row.bottom(), "{selector}: {child:?}");
                        }
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn footer_meters_paint_and_follow_credential_switches(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"openai","status":"available"},{"id":"openai-api","status":"available"}]}"#).unwrap();
            accounts[0].limits = vec![
                UsageLimit { name: "5-hour window".into(), usage_percent: 25., reset_in: Some("2h".into()) },
                UsageLimit { name: "7-day window".into(), usage_percent: 75., reset_in: Some("3d".into()) },
            ];
            cx.set_global(StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("usage-session", cx);
            let panel = workspace.test_panel(0).unwrap();
            panel.update(cx, |panel, _| {
                panel.provider = Some("openai".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("gpt-5.6-sol".into());
                panel.note_context_occupancy(
                    100_000,
                    jcode_sdk::api::ContextOccupancySource::HistoricalReport,
                );
            });
            workspace
        });
        vcx.run_until_parked();
        let bounds = vcx.debug_bounds("panel-context-meter").unwrap();
        assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
        // Quota bars live in the method pill's hover card, not the pill row.
        assert!(vcx.debug_bounds("panel-limit-0").is_none());
        let summary = workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
        });
        let Some(LimitsSummary::Limits(limits)) = summary else {
            panic!("expected limits, got {summary:?}");
        };
        assert_eq!(limits.len(), 2);
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(640.), px(480.)));
        vcx.run_until_parked();
        let context = vcx.debug_bounds("panel-context-meter").unwrap();
        // Quota moved to the sidebar's bottom block; the bar keeps context usage
        // and no provider figure.
        assert!(vcx.debug_bounds("panel-provider-usage").is_none());
        assert!(vcx.debug_bounds("panel-login").is_none());
        assert!(vcx.debug_bounds("panel-model").unwrap().size.width > px(20.));
        assert!(context.size.width > px(0.));
        workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().update(cx, |panel, cx| {
                panel.auth_method = Some("api key".into());
                // No catalog (static or cached) prices this id.
                panel.model = Some("unpriced-desktop-test-model".into());
                cx.notify();
            });
        });
        vcx.run_until_parked();
        assert_eq!(
            workspace.update(vcx, |workspace, cx| {
                workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
            }),
            None
        );
        // Unpriced API routes stay honest: no fake $0 and no "Limits" label.
        assert!(vcx.debug_bounds("panel-limits-unavailable").is_none());
        assert!(vcx.debug_bounds("panel-api-cost").is_none());
        // Priced API routes show session spend instead of quota limits.
        workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().update(cx, |panel, cx| {
                panel.provider = Some("anthropic".into());
                panel.model = Some("claude-sonnet-4-5".into());
                *panel.items = vec![Item::ResponseStats(response_stats::ResponseStats {
                    input_tokens: Some(1_000_000),
                    output_tokens: Some(100_000),
                    ..Default::default()
                })];
                assert_eq!(panel.session_api_cost(), Some((4.5, 1)));
                cx.notify();
            });
        });
        vcx.run_until_parked();
        // Session spend reads in the accounts page; the bar keeps identity and
        // session state only.
        assert!(vcx.debug_bounds("panel-api-cost").is_none());
        assert!(vcx.debug_bounds("panel-limits-unavailable").is_none());
        assert!(vcx.debug_bounds("panel-context-meter").is_some());
    }

    #[gpui::test]
    fn claude_oauth_limits_paint_with_daemon_display_name(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"},{"id":"anthropic-api","status":"available","auth_kind":"API key"}]}"#,
            )
            .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"Anthropic (Claude) (j***5@gmail.com)","limits":[{"name":"5-hour window","usage_percent":1.0,"reset_in":"3h 56m"},{"name":"7-day window","usage_percent":15.0,"reset_in":"1d 13h"}],"extra_info":[],"error":null}]}"#,
            );
            cx.set_global(StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("claude-session", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, _| {
                // The daemon reports `Claude`, not the canonical `claude` id.
                panel.provider = Some("Claude".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("claude-opus-4-5".into());
            });
            workspace
        });
        vcx.run_until_parked();
        let summary = workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
        });
        assert!(matches!(summary, Some(LimitsSummary::Limits(ref limits)) if limits.len() == 2));
    }

    #[gpui::test]
    fn throttled_claude_oauth_quota_says_limits_are_unavailable(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"}]}"#,
            )
            .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"Anthropic (Claude) (j***5@gmail.com)","limits":[],"error":"Usage API error (429 Too Many Requests): {}"}]}"#,
            );
            cx.set_global(StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("claude-session", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, _| {
                panel.provider = Some("anthropic".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("claude-opus-4-5".into());
            });
            workspace
        });
        vcx.run_until_parked();
        let summary = workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
        });
        assert!(
            matches!(summary, Some(LimitsSummary::Unavailable(_))),
            "{summary:?}"
        );
    }

    #[test]
    fn metered_source_keys_only_for_per_token_routes() {
        assert_eq!(
            metered_source_key(Some("anthropic"), Some("api key")).as_deref(),
            Some("claude:api-key")
        );
        assert_eq!(
            metered_source_key(Some("openai"), Some("api key")).as_deref(),
            Some("openai:api-key")
        );
        assert_eq!(
            metered_source_key(Some("openrouter"), None).as_deref(),
            Some("openrouter")
        );
        assert_eq!(metered_source_key(Some("anthropic"), Some("oauth")), None);
        assert_eq!(metered_source_key(Some("openai"), Some("oauth")), None);
        assert_eq!(metered_source_key(Some("copilot"), None), None);
        assert_eq!(metered_source_key(None, Some("api key")), None);
    }

    #[test]
    fn cost_labels_are_bounded() {
        assert_eq!(format_cost(0.), "$0.00");
        assert_eq!(format_cost(0.004), "<$0.01");
        assert_eq!(format_cost(0.123), "$0.123");
        assert_eq!(format_cost(12.345), "$12.35");
    }
}
