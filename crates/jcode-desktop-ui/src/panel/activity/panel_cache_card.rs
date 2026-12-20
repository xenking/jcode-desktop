//! The composer pill's prompt-cache hover card.
use super as cache_timer;
use super::*;
use crate::panel::live::Live;
use crate::panel::{cache_miss::CacheMissNotice, meter};
use jcode_desktop_model::prompt_cache::{CacheFacts, Tokens, Usage};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Default)]
pub(in crate::panel) struct CacheTelemetry {
    usage: Usage,
    session_usage: Option<jcode_sdk::UsageTotals>,
    keepalive: jcode_sdk::api::CacheKeepaliveUsage,
    route: Option<(String, String)>,
    touches: BTreeMap<(String, String), (i64, u64)>,
    misses: Misses,
    /// The request before the latest one: what the footer keeps showing while
    /// the latest is an expected rewrite.
    before_last: Option<Tokens>,
    /// Why the latest request rewrote the cache by design, when it did.
    last_rewrite: Option<&'static str>,
}

impl CacheTelemetry {
    pub(in crate::panel) fn observe(&mut self, event: &ApiEvent) {
        self.observe_at(event, cache_timer::now_ms());
    }

    pub(in crate::panel) fn observe_at(&mut self, event: &ApiEvent, at_ms: i64) {
        if let ApiEvent::CacheKeepalive { usage, .. } = event {
            // An attach snapshot can race a live settlement of the same ping.
            if usage.attempted > self.keepalive.attempted
                || (usage.attempted == self.keepalive.attempted
                    && usage.unconfirmed_micros <= self.keepalive.unconfirmed_micros)
            {
                self.keepalive = usage.clone();
            }
            return;
        }
        if let ApiEvent::RequestUsage {
            request_id,
            provider,
            model,
            input,
            output,
            cache_read_input,
            cache_creation_input,
            ..
        } = event
        {
            // Absence comes from the event's own fields. Normalized counters
            // can be unknown for a request that did report input, which is not
            // an interrupted attempt.
            let reported = input.is_some()
                || output.is_some()
                || cache_read_input.is_some()
                || cache_creation_input.is_some();
            let before = self.usage.last;
            let recorded = if reported {
                self.usage.record(
                    request_id,
                    tokens(provider, *input, *cache_read_input, *cache_creation_input),
                )
            } else {
                self.usage.record_unreported(request_id)
            };
            if !recorded {
                return;
            }
            if !reported {
                // No cache reading arrived: keep the last measured rate and the
                // rewrite reading the footer carries over from before it.
                return;
            }
            self.before_last = before;
            self.last_rewrite = None;
            let route = (provider.clone(), model.clone());
            if let Some(tokens) = cache_read_input
                .filter(|read| *read > 0)
                .or(cache_creation_input.filter(|written| *written > 0))
            {
                self.touches.insert(route.clone(), (at_ms, tokens));
            }
            self.route = Some(route);
        }
    }

    fn render_misses(&self, theme: &Palette) -> gpui::Div {
        render_misses(&self.misses, theme)
    }

    pub(in crate::panel) fn has_session_usage(&self) -> bool {
        self.session_usage.is_some()
    }

    fn set_session_usage(&mut self, totals: Option<jcode_sdk::UsageTotals>) -> bool {
        if self.session_usage == totals {
            return false;
        }
        self.session_usage = totals;
        true
    }

    fn render_session_usage(&self, theme: &Palette) -> gpui::Div {
        session_usage_row(self.session_usage.as_ref(), theme)
    }

    fn last_tokens(&self) -> Option<Tokens> {
        self.usage.last
    }

    /// The newest request settled without provider usage, so the session row is
    /// the only reading left and the last-request row must name that, not draw
    /// the previous request's figures under it.
    fn last_unreported(&self) -> bool {
        self.usage.last_unreported()
    }

    /// Requests that carried a cache reading; an attempt with no usage or no
    /// cache counters does not end first-write warming.
    pub(in crate::panel) fn reported_count(&self) -> usize {
        self.usage.reported_count()
    }

    fn request_note(&self) -> Option<&'static str> {
        if self.last_unreported() {
            Some(INTERRUPTED_NO_USAGE)
        } else {
            self.last_rewrite
        }
    }

    fn keepalive_text(&self) -> Option<String> {
        keepalive_label(&self.keepalive)
    }

    /// Pretend the route's cache was last touched `by_ms` ago (fixtures).
    fn age_touch(&mut self, route: &(String, String), by_ms: i64) {
        if let Some(touch) = self.touches.get_mut(route) {
            touch.0 = cache_timer::now_ms() - by_ms;
        }
    }

    pub(in crate::panel) fn has_requests(&self) -> bool {
        self.usage.count() != 0
    }

    pub(in crate::panel) fn last_hit_rate(&self) -> Option<f32> {
        if self.last_rewrite.is_some() {
            // Not the 0% of a rewrite: the request before it, else the session.
            return self
                .before_last
                .and_then(Tokens::percent)
                .or_else(|| session_percent(self.session_usage.as_ref()));
        }
        self.usage.last_hit_rate()
    }

    /// The latest request rewrote the cache by design: the footer reading is a
    /// carried-over rate, not a measurement of that request.
    pub(in crate::panel) fn last_was_rewrite(&self) -> bool {
        self.last_rewrite.is_some()
    }

    pub(in crate::panel) fn miss(&mut self, notice: &CacheMissNotice) {
        if notice.is_expected_rewrite() {
            self.last_rewrite = Some(notice.rewrite_phrase());
        }
        self.misses.record(notice);
    }

    /// A usage event can establish a route and touch the cache even when the
    /// hit rate cannot be calculated. An unreported attempt does neither.
    pub(super) fn has_recorded_route(&self) -> bool {
        self.route.is_some()
    }

    /// Whether the session runs on the route the figures were recorded on.
    pub(in crate::panel) fn is_on_route(
        &self,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> bool {
        self.route
            .as_ref()
            .is_some_and(|(recorded_provider, recorded_model)| {
                provider == Some(recorded_provider.as_str())
                    && model == Some(recorded_model.as_str())
            })
    }

    /// Retention for the recorded route. `live` is the in-flight response's
    /// own touch, when the session still runs on that route.
    pub(in crate::panel) fn retention(
        &self,
        live: Option<(i64, Option<u64>)>,
    ) -> Option<CacheFacts> {
        let route = self.route.as_ref()?;
        let (provider, model) = route;
        let completed = self
            .touches
            .get(route)
            .map(|&(at, tokens)| (at, Some(tokens)));
        let latest = completed.into_iter().chain(live).max_by_key(|&(at, _)| at);
        if let Some(facts) =
            self.keepalive_retention(provider, Some(model), latest.map(|(at, _)| at))
        {
            return Some(facts);
        }
        let (at_ms, tokens) = latest?;
        Some(CacheFacts::new(
            jcode_base::provider::cache_ttl_for_provider_model(provider, Some(model))?,
            jcode_base::provider::cache_ttl_is_estimate(provider),
            at_ms,
            cache_timer::now_ms(),
            tokens,
        ))
    }

    pub(in crate::panel) fn keepalive_retention(
        &self,
        provider: &str,
        model: Option<&str>,
        latest_at: Option<i64>,
    ) -> Option<CacheFacts> {
        let hit = self.keepalive.last_hit.as_ref()?;
        let model = model?;
        ((provider.eq_ignore_ascii_case("anthropic") || provider.eq_ignore_ascii_case("claude"))
            && model.strip_suffix("[1m]").unwrap_or(model) == hit.model
            && latest_at.is_none_or(|at| hit.at_ms > at))
        .then(|| {
            CacheFacts::new(
                hit.ttl_secs,
                false,
                hit.at_ms,
                cache_timer::now_ms(),
                Some(hit.cached_tokens),
            )
        })
    }
}

impl Panel {
    /// The route the cache figures were recorded on, when the session has
    /// moved to another model since. `None` while they still match.
    pub(in crate::panel) fn cache_route_left_behind(&self) -> Option<String> {
        let (provider, model) = self.cache_telemetry.route.as_ref()?;
        let current = self.model.as_deref()?;
        let bare = |model: &str| model.strip_suffix("[1m]").unwrap_or(model).to_owned();
        (bare(current) != bare(model)).then(|| format!("{provider} · {model}"))
    }

    pub(crate) fn set_session_usage(
        &mut self,
        totals: Option<jcode_sdk::UsageTotals>,
        cx: &mut Context<Self>,
    ) {
        if self.cache_telemetry.set_session_usage(totals) {
            cx.notify();
        }
    }

    pub(crate) fn apply_cache_card_fixture(&mut self, warning: bool, cx: &mut Context<Self>) {
        let provider = self.provider.clone().unwrap_or_else(|| "anthropic".into());
        let model = self
            .model
            .clone()
            .unwrap_or_else(|| "claude-opus-5-5".into());
        let session_id = self.session_id.clone();
        for (i, (read, written, uncached, miss)) in
            std::iter::repeat_n((23_500, 310, 330, None), 210)
                .chain([
                    (19_000, 74_000, 5_000, Some((74_000, "expired", false))),
                    (23_000, 32_000, 4_500, Some((32_000, "model_switch", false))),
                    (
                        32_000,
                        306_000,
                        8_600,
                        Some((306_000, "prefix_changed", true)),
                    ),
                    if warning {
                        (98_000, 0, 2_000, None)
                    } else {
                        (92_000, 12_000, 7_000, None)
                    },
                ])
                .enumerate()
        {
            self.apply(
                &ApiEvent::RequestUsage {
                    session_id: session_id.clone(),
                    request_id: format!("cache-fixture-{i}"),
                    provider: provider.clone(),
                    model: model.clone(),
                    input: Some(uncached),
                    output: Some(95),
                    cache_read_input: Some(read),
                    cache_creation_input: Some(written),
                },
                cx,
            );
            if let Some((missed_tokens, reason, harness_caused)) = miss {
                self.apply(
                    &ApiEvent::KvCacheMiss {
                        session_id: session_id.clone(),
                        reason: reason.into(),
                        harness_caused,
                        missed_tokens,
                        read_tokens: read,
                        expected_tokens: read + missed_tokens,
                        documented_cause: None,
                        message: format!(
                            "{} prompt tokens re-billed ({})",
                            amount(Some(missed_tokens)),
                            reason.replace('_', " ")
                        ),
                    },
                    cx,
                );
            }
        }
        self.cache_telemetry
            .age_touch(&(provider, model), if warning { 48 } else { 12 } * 60_000);
        self.set_session_usage(
            Some(jcode_sdk::UsageTotals {
                requests: 214,
                input_tokens: 96_400,
                cache_read_tokens: 5_101_000,
                cache_write_tokens: 489_000,
                cache_write_reported_requests: 214,
                cache_hit_ratio: Some(0.98),
                ..Default::default()
            }),
            cx,
        );
    }
}

impl Panel {
    /// The request right after a compaction: everything written, nothing read,
    /// and the daemon's expected-rewrite notice for it.
    pub(crate) fn apply_cache_rewrite_fixture(&mut self, cx: &mut Context<Self>) {
        let provider = self.provider.clone().unwrap_or_else(|| "anthropic".into());
        let model = self
            .model
            .clone()
            .unwrap_or_else(|| "claude-opus-5-5".into());
        self.apply(
            &ApiEvent::RequestUsage {
                session_id: self.session_id.clone(),
                request_id: "cache-fixture-rewrite".into(),
                provider,
                model,
                input: Some(4),
                output: Some(95),
                cache_read_input: Some(0),
                cache_creation_input: Some(130_000),
            },
            cx,
        );
        self.apply(
            &ApiEvent::KvCacheMiss {
                session_id: self.session_id.clone(),
                reason: "compaction".into(),
                harness_caused: false,
                missed_tokens: 130_000,
                read_tokens: 0,
                expected_tokens: 404_000,
                documented_cause: Some("session_compaction".into()),
                message: "KV cache refresh [session_compaction]".into(),
            },
            cx,
        );
    }
}

#[derive(Clone, Default)]
struct Misses {
    count: u64,
    tokens: u64,
    recent: VecDeque<CacheMissNotice>,
    /// Expected rewrites (compaction, daily rollover) are counted on their own:
    /// never as misses, so they neither alarm nor inflate the re-billed total.
    rewrites: u64,
    rewritten: u64,
}

impl Misses {
    fn record(&mut self, notice: &CacheMissNotice) {
        if notice.is_expected_rewrite() {
            self.rewrites = self.rewrites.saturating_add(1);
            self.rewritten = self.rewritten.saturating_add(notice.missed_tokens);
            return;
        }
        self.count = self.count.saturating_add(1);
        self.tokens = self.tokens.saturating_add(notice.missed_tokens);
        self.recent.push_front(notice.clone());
        self.recent.truncate(3);
    }
}

fn tokens(provider: &str, input: Option<u64>, read: Option<u64>, write: Option<u64>) -> Tokens {
    let prompt = input.and_then(|input| {
        let effective = jcode_base::compaction::effective_context_tokens_from_usage(
            provider, input, read, write,
        );
        // The shared context estimate treats unknown writes as zero. A cache
        // ratio cannot do that when writes belong in the denominator.
        let provider = provider.to_ascii_lowercase();
        let split = effective > input
            || (!(provider.contains("openai") || provider.contains("codex"))
                && (provider.contains("anthropic") || provider.contains("claude")));
        (!split || write.is_some()).then_some(effective)
    });
    Tokens::new(prompt, read, write)
}

/// Everything the hover card draws of the panel, read when it is shown.
pub(in crate::panel) struct CacheView {
    provider: Option<String>,
    model: Option<String>,
    previous_route: Option<String>,
    facts: Option<CacheFacts>,
    telemetry: CacheTelemetry,
}

impl Panel {
    pub(in crate::panel) fn cache_view(&self) -> CacheView {
        let telemetry = self.cache_telemetry.clone();
        // The title names the current model. The live request may have used a different route.
        let (provider, model) = match (self.model.as_deref(), telemetry.route.as_ref()) {
            (Some(_), _) => (self.provider.clone(), self.model.clone()),
            (None, Some((provider, model))) => (Some(provider.clone()), Some(model.clone())),
            (None, None) => (self.provider.clone(), None),
        };
        CacheView {
            provider,
            model,
            previous_route: self.cache_route_left_behind(),
            facts: self.cache_facts(),
            telemetry,
        }
    }
}

pub(in crate::panel) struct CacheTooltip {
    pub(in crate::panel) view: Live<CacheView>,
    pub(in crate::panel) pill: Live<Option<CacheFacts>>,
}

impl Render for CacheTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view.get(cx) else {
            return div();
        };
        let telemetry = &view.telemetry;
        let (provider, model) = (view.provider.as_deref(), view.model.as_deref());
        let previous_route = view.previous_route.clone();
        let title = [Some("Prompt cache"), provider, model]
            .into_iter()
            .flatten()
            .map(one_line)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let retention = self.pill.get(cx).unwrap_or(view.facts);
        let has_last = telemetry.last_tokens().is_some() || telemetry.request_note().is_some();
        let theme = Theme::global();
        meter::meter_card(theme)
            .debug_selector(|| "panel-cache-tooltip".into())
            .w(px(336.))
            .child(
                div()
                    .truncate()
                    .text_color(theme.TEXT)
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .children(previous_route.map(|route| {
                meter::meter_detail(format!("This request ran on {route}").into(), theme)
                    .debug_selector(|| "panel-cache-previous-route".into())
            }))
            .when(telemetry.has_session_usage(), |card| {
                card.child(telemetry.render_session_usage(theme))
            })
            .when(
                !telemetry.has_session_usage() && !has_last && retention.is_none(),
                |card| {
                    card.child(
                        meter::meter_detail("Waiting for usage".into(), theme)
                            .debug_selector(|| "panel-cache-waiting".into()),
                    )
                },
            )
            .when(has_last, |card| {
                card.child(usage_row(
                    "last-request",
                    "This request",
                    if telemetry.last_unreported() {
                        None
                    } else {
                        telemetry.last_tokens()
                    },
                    telemetry.request_note(),
                    theme,
                ))
            })
            .when(retention.is_some(), |card| {
                card.child(retention_row(retention, theme))
            })
            .children(telemetry.keepalive_text().map(|text| {
                meter::meter_detail(text.into(), theme)
                    .debug_selector(|| "panel-cache-keepalive".into())
            }))
            .when(
                telemetry.misses.count > 0 || telemetry.misses.rewrites > 0,
                |card| card.child(telemetry.render_misses(theme)),
            )
    }
}

fn keepalive_label(usage: &jcode_sdk::api::CacheKeepaliveUsage) -> Option<String> {
    if usage.attempted == 0 {
        return None;
    }
    fn dollars(micros: u64) -> String {
        match micros {
            1..=9999 => "<$0.01".into(),
            _ => format!("${:.2}", micros as f64 / 1_000_000.0),
        }
    }
    let times = if usage.warmed == 1 { "time" } else { "times" };
    let mut line = format!(
        "Kept warm {} {times} · {} est.",
        usage.warmed,
        dollars(usage.cost_micros)
    );
    if usage.unconfirmed_micros > 0 {
        line.push_str(&format!(
            " · {} unconfirmed",
            dollars(usage.unconfirmed_micros)
        ));
    }
    Some(line)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

const NOT_REPORTED: &str = "not reported";
/// The newest attempt settled with no provider usage at all. It is not a
/// zero-token request: the session row keeps the requests that did report.
const INTERRUPTED_NO_USAGE: &str = "interrupted · no usage";

fn meter_ids(id: &str, value: &str) -> meter::MeterIds {
    meter::MeterIds {
        row: format!("panel-cache-{id}"),
        value: format!("panel-cache-{id}-value-{value}"),
        bar: format!("panel-cache-{id}-bar"),
    }
}

fn session_percent(totals: Option<&jcode_sdk::UsageTotals>) -> Option<f32> {
    Some((totals?.cache_hit_ratio? * 100.0) as f32)
}

fn rate_label(pct: f32) -> String {
    if (99.5..100.).contains(&pct) {
        format!("{pct:.1}% cached")
    } else {
        format!("{pct:.0}% cached")
    }
}

fn session_usage_row(totals: Option<&jcode_sdk::UsageTotals>, theme: &Palette) -> gpui::Div {
    let pct = session_percent(totals);
    let value = pct.map_or_else(|| NOT_REPORTED.into(), rate_label);
    let detail = totals.map(|totals| {
        let written =
            (totals.cache_write_reported_requests > 0).then_some(totals.cache_write_tokens);
        let mut detail = format!(
            "{} read · {} fresh",
            amount(Some(totals.cache_read_tokens)),
            amount(Some(totals.input_tokens))
        );
        if written.is_some() {
            detail.push_str(&format!(" · {} written", amount(written)));
        }
        detail
    });
    meter::meter_row(
        meter_ids("session", &value),
        totals.map_or_else(
            || "Session".into(),
            |totals| {
                let noun = if totals.requests == 1 {
                    "request"
                } else {
                    "requests"
                };
                format!("Session · {} {noun}", totals.requests).into()
            },
        ),
        value,
        pct.map(|pct| (pct, cache_color(pct, theme))),
        detail,
        theme,
    )
}

fn usage_row(
    id: &str,
    name: &str,
    tokens: Option<Tokens>,
    rewrite: Option<&'static str>,
    theme: &Palette,
) -> gpui::Div {
    let pct = tokens.and_then(Tokens::percent);
    // An expected rewrite is no 0% to alarm over: say what it was, in a neutral tone.
    let value = match rewrite {
        Some(phrase) => phrase.into(),
        None => pct.map_or_else(|| NOT_REPORTED.into(), rate_label),
    };
    let details = tokens.map(|tokens| {
        let (remainder, label) = tokens.remainder();
        format!(
            "{} read · {} written · {} {label}",
            amount(tokens.read),
            amount(tokens.written),
            amount(remainder),
        )
    });
    meter::meter_row(
        meter_ids(id, &value),
        name.into(),
        value,
        pct.map(|pct| {
            let color = if rewrite.is_some() {
                theme.TEXT_FAINT
            } else {
                cache_color(pct, theme)
            };
            (pct, color)
        }),
        details,
        theme,
    )
}

fn amount(value: Option<u64>) -> String {
    let Some(value) = value else {
        return "–".into();
    };
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1e6)
    } else if value >= 1_000 {
        format!("{:.0}K", value as f64 / 1e3)
    } else {
        value.to_string()
    }
}

fn cache_color(percent: f32, theme: &Palette) -> gpui::Rgba {
    // Thresholds match the TUI's kv_cache_optimal_color, with Desktop theme tones.
    match percent.round() as u8 {
        0..=24 => theme.ERROR,
        25..=59 => theme.WARN,
        60..=84 => gpui::rgb(0x6e9dd8).into(),
        _ => gpui::rgb(0x58a574).into(),
    }
}

fn retention_row(facts: Option<CacheFacts>, theme: &Palette) -> gpui::Div {
    let (value, bar, detail) = facts.map_or_else(
        || (NOT_REPORTED.into(), None, None),
        |facts| {
            let estimate = if facts.is_estimate {
                " · estimate"
            } else {
                ""
            };
            let (value, detail) = if facts.is_cold() {
                let expiry =
                    cache_timer::span(facts.written_ago_secs.saturating_sub(facts.ttl_secs));
                ("cold".into(), format!("Expired {expiry} ago{estimate}"))
            } else {
                (
                    format!(
                        "{} left of {}",
                        jcode_desktop_model::prompt_cache::label(facts.remaining_secs),
                        cache_timer::span(facts.ttl_secs)
                    ),
                    format!(
                        "Last use {} ago{estimate}",
                        cache_timer::span(facts.written_ago_secs)
                    ),
                )
            };
            let percent = facts.remaining_secs as f32 * 100.0 / facts.ttl_secs.max(1) as f32;
            let color = if facts.expiring_soon() {
                theme.WARN
            } else {
                cache_color(100.0, theme)
            };
            (value, Some((percent, color)), Some(detail))
        },
    );
    meter::meter_row(
        meter_ids("retention", &value),
        "Retention".into(),
        value,
        bar,
        detail,
        theme,
    )
}

fn render_misses(misses: &Misses, theme: &Palette) -> gpui::Div {
    let (summary, color) = if misses.count == 0 {
        ("no misses".into(), cache_color(100.0, theme))
    } else {
        let noun = if misses.count == 1 { "miss" } else { "misses" };
        (
            format!(
                "{} {noun} · {} re-billed",
                misses.count,
                amount(Some(misses.tokens))
            ),
            theme.TEXT,
        )
    };
    div()
        .debug_selector(|| "panel-cache-misses".into())
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.TEXT_DIM)
                        .child("Misses"),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(color)
                        .font_family(theme.FONT_MONO)
                        .child(summary),
                ),
        )
        .children((misses.rewrites > 0).then(|| {
            let noun = if misses.rewrites == 1 {
                "expected rewrite"
            } else {
                "expected rewrites"
            };
            meter::meter_detail(
                format!(
                    "{} {noun} · {} written",
                    misses.rewrites,
                    amount(Some(misses.rewritten))
                )
                .into(),
                theme,
            )
            .debug_selector(|| "panel-cache-rewrites".into())
        }))
        .children(misses.recent.iter().enumerate().map(|(index, miss)| {
            let reason = miss.reason_label();
            meter::meter_detail(
                format!(
                    "{} · {}",
                    amount(Some(miss.missed_tokens)),
                    one_line(&reason)
                ),
                theme,
            )
            .debug_selector(move || format!("panel-cache-miss-{index}"))
            .text_color(if miss.alarming() {
                theme.WARN
            } else {
                theme.TEXT_DIM
            })
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_sdk::api::{CacheKeepaliveHit, CacheKeepaliveUsage};

    fn kept_warm(at_ms: i64) -> CacheKeepaliveUsage {
        CacheKeepaliveUsage {
            attempted: 1,
            warmed: 1,
            cost_micros: 180_000,
            unconfirmed_micros: 0,
            last_hit: Some(CacheKeepaliveHit {
                at_ms,
                model: "claude-opus-5-5".into(),
                ttl_secs: 3600,
                cached_tokens: 900_000,
            }),
        }
    }

    #[test]
    fn cache_keepalive_usage_is_separate_and_only_refreshes_matching_retention() {
        let mut telemetry = CacheTelemetry::default();
        let at = cache_timer::now_ms();
        let usage = kept_warm(at);
        let event = |usage| ApiEvent::CacheKeepalive {
            session_id: "fixture".into(),
            usage,
        };
        telemetry.observe(&event(usage.clone()));
        // The previous attach snapshot may have reserved but not settled yet.
        telemetry.observe(&event(CacheKeepaliveUsage {
            attempted: 1,
            unconfirmed_micros: 7_200_000,
            ..CacheKeepaliveUsage::default()
        }));
        assert_eq!(telemetry.keepalive, usage);
        assert!(!telemetry.has_requests());
        assert_eq!(
            keepalive_label(&telemetry.keepalive).as_deref(),
            Some("Kept warm 1 time · $0.18 est.")
        );
        let facts = telemetry
            .keepalive_retention("Claude", Some("claude-opus-5-5[1m]"), Some(at - 2000))
            .unwrap();
        assert_eq!(facts.cached_tokens, Some(900_000));
        assert_eq!(facts.ttl_secs, 3600);
        assert!(
            telemetry
                .keepalive_retention("anthropic", Some("claude-opus-5-5"), Some(at + 1))
                .is_none()
        );
        assert!(
            telemetry
                .keepalive_retention("openai", Some("claude-opus-5-5"), None)
                .is_none()
        );
        assert!(
            telemetry
                .keepalive_retention("anthropic", Some("claude-sonnet-5-5"), None)
                .is_none()
        );
    }

    #[test]
    fn provider_accounting_produces_the_same_normalized_ratio() {
        for (provider, input) in [("anthropic", 20), ("openai", 100)] {
            let totals = tokens(provider, Some(input), Some(70), Some(10));
            assert_eq!(totals.percent(), Some(70.0));
            assert_eq!(totals.uncached(), Some(20));
        }
    }

    #[test]
    fn missing_writes_only_hide_ratios_whose_denominator_needs_them() {
        let split = tokens("anthropic", Some(20), Some(70), None);
        assert_eq!(split.percent(), None);
        assert_eq!(split.read, Some(70));
        assert_eq!(tokens("anthropic", Some(20), Some(0), None).percent(), None);
        let inclusive = tokens("openai", Some(100), Some(70), None);
        assert_eq!(inclusive.percent(), Some(70.0));
        assert_eq!(inclusive.not_read(), Some(30));
        assert_eq!(inclusive.uncached(), None);
    }

    #[test]
    fn misses_keep_all_counts_but_only_the_three_newest_attributions() {
        let mut misses = Misses::default();
        assert_eq!(misses.count, 0);
        for n in 1..=4 {
            misses.record(&CacheMissNotice {
                reason: "prefix_changed".into(),
                harness_caused: true,
                documented_cause: (n != 4).then(|| "reload".into()),
                missed_tokens: n * 1000,
                expected_tokens: n * 1000,
                read_tokens: 0,
                message: String::new(),
            });
        }
        assert_eq!(misses.count, 4);
        assert_eq!(misses.tokens, 10_000);
        assert_eq!(
            misses
                .recent
                .iter()
                .map(|miss| miss.missed_tokens)
                .collect::<Vec<_>>(),
            [4000, 3000, 2000]
        );
        assert!(misses.recent[0].alarming());
        assert!(!misses.recent[1].alarming());
    }

    #[gpui::test]
    fn composer_cache_pill_hover_paints_the_completed_request_breakdown(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("cache-card", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.apply_bar_fixture("high", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-cache-tooltip").is_none());
        let position = vcx
            .debug_bounds("panel-cache")
            .expect("cache pill")
            .center();
        vcx.simulate_mouse_move(position, None, Default::default());
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        for selector in [
            "panel-cache-session-value-not reported",
            "panel-cache-last-request-value-not reported",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_none(),
                "restored usage is not request telemetry: {selector}"
            );
        }
        assert!(vcx.debug_bounds("panel-cache-session-bar").is_none());
        assert!(vcx.debug_bounds("panel-cache-footer-metric").is_none());
        assert!(vcx.debug_bounds("panel-cache-retention-bar").is_some());

        panel.update(vcx, |panel, cx| panel.apply_cache_card_fixture(false, cx));
        panel.update(vcx, |panel, cx| {
            let count = panel.items.len();
            panel.apply(
                &ApiEvent::CacheKeepalive {
                    session_id: panel.session_id.clone(),
                    usage: kept_warm(cache_timer::now_ms() + 1),
                },
                cx,
            );
            assert_eq!(panel.items.len(), count);
        });
        vcx.run_until_parked();
        for selector in [
            "panel-cache-tooltip",
            "panel-cache-session-value-98% cached",
            "panel-cache-session-bar",
            "panel-cache-last-request-value-83% cached",
            "panel-cache-last-request-bar",
            "panel-cache-retention-bar",
            "panel-cache-keepalive",
            "panel-cache-misses",
            "panel-cache-miss-0",
            "panel-cache-miss-1",
            "panel-cache-miss-2",
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "missing {selector}");
        }
    }

    #[gpui::test]
    fn hover_reads_session_usage_from_daemon_after_reopen(cx: &mut gpui::TestAppContext) {
        let totals = jcode_sdk::UsageTotals {
            requests: 5,
            input_tokens: 10,
            cache_read_tokens: 30,
            cache_write_tokens: 50,
            cache_write_reported_requests: 5,
            cache_hit_ratio: Some(0.75),
            ..Default::default()
        };
        for reopened in [false, true] {
            let (workspace, vcx) = cx.add_window_view(|_, cx| {
                let mut workspace =
                    crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
                workspace.push_test_panel("cache-card", cx);
                workspace
            });
            let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
            if !reopened {
                panel.update(vcx, |panel, cx| panel.apply(&usage("live", 9, 0, 1), cx));
            }
            workspace.update(vcx, |workspace, cx| {
                workspace.apply(
                    jcode_desktop_harness::harness::Update::SessionUsage {
                        session_id: "cache-card".into(),
                        totals: Some(totals.clone()),
                    },
                    cx,
                );
            });
            vcx.run_until_parked();
            let position = vcx
                .debug_bounds("panel-cache")
                .expect("cache pill")
                .center();
            vcx.simulate_mouse_move(position, None, Default::default());
            vcx.run_until_parked();
            vcx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            vcx.run_until_parked();
            assert!(
                vcx.debug_bounds("panel-cache-session-value-75% cached")
                    .is_some(),
                "Session must show the ledger ratio (reopened={reopened})"
            );
            let request_reading = if reopened {
                "panel-cache-last-request-value-not reported"
            } else {
                "panel-cache-last-request-value-90% cached"
            };
            assert!(
                vcx.debug_bounds(request_reading).is_some() != reopened,
                "{request_reading}"
            );
        }
    }

    /// `2026-12-07 16:48`: the owner interrupted the turn, the cancelled attempt
    /// settled with no usage, and the card showed "not reported" for both the
    /// session and the last request. The session must keep the requests that
    /// reported, and the last row must name the interruption.
    #[gpui::test]
    fn an_interrupted_request_without_usage_keeps_the_session_reading(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("cache-card", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.apply_cache_card_fixture(false, cx);
        });
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::RequestUsage {
                    session_id: panel.session_id.clone(),
                    request_id: "cache-fixture-interrupted".into(),
                    provider: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    input: None,
                    output: None,
                    cache_read_input: None,
                    cache_creation_input: None,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        let position = vcx
            .debug_bounds("panel-cache")
            .expect("cache pill")
            .center();
        vcx.simulate_mouse_move(position, None, Default::default());
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        for selector in [
            "panel-cache-session-value-98% cached",
            "panel-cache-last-request-value-interrupted · no usage",
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "missing {selector}");
        }
    }

    /// The first cold write is the warming reading, not a miss. An interrupted
    /// attempt adds an attempt but no cache reading, so warming must survive it.
    #[gpui::test]
    fn an_unreported_attempt_does_not_end_first_write_warming(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("cache-warming", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.apply(&usage("first-write", 0, 0, 5_000), cx);
            assert!(panel.cache_pill_value().expect("cache status").warming);
            panel.apply(
                &ApiEvent::RequestUsage {
                    session_id: panel.session_id.clone(),
                    request_id: "interrupted".into(),
                    provider: "anthropic".into(),
                    model: "claude-fable-5-2".into(),
                    input: None,
                    output: None,
                    cache_read_input: None,
                    cache_creation_input: None,
                },
                cx,
            );
            assert!(
                panel.cache_pill_value().expect("cache status").warming,
                "an interrupted attempt must not end first-write warming"
            );
            panel.apply(&usage("next-request", 4_000, 0, 1_000), cx);
            let status = panel.cache_pill_value().expect("cache status");
            assert!(!status.warming, "a new reading ends first-write warming");
            assert_eq!(status.hit_rate, Some(80.0));
        });
    }

    #[gpui::test]
    fn first_unreported_attempt_preserves_matching_keepalive(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("keepalive", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |p, cx| {
            p.provider = Some("anthropic".into());
            p.model = Some("claude-opus-5-5".into());
            let at = cache_timer::now_ms();
            let keepalive = |at| ApiEvent::CacheKeepalive {
                session_id: "keepalive".into(),
                usage: kept_warm(at),
            };
            p.apply(&keepalive(at - 1000), cx);
            assert_eq!(p.cache_facts().and_then(|f| f.cached_tokens), Some(900_000));
            p.apply(
                &ApiEvent::RequestUsage {
                    session_id: "keepalive".into(),
                    request_id: "unreported".into(),
                    provider: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    input: None,
                    output: None,
                    cache_read_input: None,
                    cache_creation_input: None,
                },
                cx,
            );
            assert_eq!(p.cache_facts().and_then(|f| f.cached_tokens), Some(900_000));
            p.apply(&keepalive(at), cx);
            assert_eq!(p.cache_facts().and_then(|f| f.cached_tokens), Some(900_000));
            p.model = Some("different-model".into());
            assert!(p.cache_facts().is_none());
        });
    }

    #[gpui::test]
    fn first_write_without_a_hit_rate_still_seeds_retention(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("partial-usage", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |p, cx| {
            p.provider = Some("anthropic".into());
            p.model = Some("claude-opus-5-5".into());
            p.apply(
                &ApiEvent::RequestUsage {
                    session_id: "partial-usage".into(),
                    request_id: "write-only".into(),
                    provider: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    input: None,
                    output: None,
                    cache_read_input: None,
                    cache_creation_input: Some(4_096),
                },
                cx,
            );
            assert_eq!(p.cache_telemetry.reported_count(), 0);
            assert_eq!(p.cache_facts().and_then(|f| f.cached_tokens), Some(4_096));
        });
    }

    fn compaction_notice(missed_tokens: u64) -> CacheMissNotice {
        CacheMissNotice {
            reason: "compaction".into(),
            harness_caused: false,
            documented_cause: Some("session_compaction".into()),
            missed_tokens,
            expected_tokens: 404_000,
            read_tokens: 0,
            message: "KV cache refresh [session_compaction]".into(),
        }
    }

    fn usage(id: &str, read: u64, written: u64, uncached: u64) -> ApiEvent {
        ApiEvent::RequestUsage {
            session_id: "s".into(),
            request_id: id.into(),
            provider: "anthropic".into(),
            model: "claude-fable-5-2".into(),
            input: Some(uncached),
            output: Some(10),
            cache_read_input: Some(read),
            cache_creation_input: Some(written),
        }
    }

    #[test]
    fn an_expected_rewrite_is_never_a_miss_and_is_counted_on_its_own() {
        let mut misses = Misses::default();
        misses.record(&compaction_notice(130_000));
        misses.record(&compaction_notice(90_000));
        assert_eq!(
            (misses.count, misses.tokens, misses.recent.len()),
            (0, 0, 0)
        );
        assert_eq!((misses.rewrites, misses.rewritten), (2, 220_000));
    }

    #[test]
    fn after_a_rewrite_the_footer_keeps_the_rate_before_it_until_the_next_request() {
        let mut telemetry = CacheTelemetry::default();
        telemetry.observe(&usage("warm", 9_800, 100, 100));
        telemetry.observe(&usage("rewrite", 0, 130_000, 4));
        assert_eq!(
            telemetry.last_hit_rate(),
            Some(0.0),
            "unclassified it is a plain 0%"
        );

        telemetry.miss(&compaction_notice(130_000));
        assert!(telemetry.last_was_rewrite());
        assert_eq!(telemetry.last_hit_rate().map(f32::round), Some(98.0));
        let mut first = CacheTelemetry::default();
        first.observe(&usage("only", 0, 130_000, 4));
        first.miss(&compaction_notice(130_000));
        assert_eq!(first.last_hit_rate(), None);
        first.session_usage = Some(jcode_sdk::UsageTotals {
            cache_hit_ratio: Some(0.75),
            ..Default::default()
        });
        assert_eq!(first.last_hit_rate(), Some(75.0));

        telemetry.observe(&usage("next", 130_000, 200, 100));
        assert!(!telemetry.last_was_rewrite());
        assert_eq!(telemetry.last_hit_rate().map(f32::round), Some(100.0));
    }

    #[test]
    fn an_unreported_attempt_keeps_the_footer_rewrite_reading() {
        let mut telemetry = CacheTelemetry::default();
        telemetry.observe(&usage("warm", 9_800, 100, 100));
        telemetry.observe(&usage("rewrite", 0, 130_000, 4));
        telemetry.miss(&compaction_notice(130_000));
        assert_eq!(telemetry.last_hit_rate().map(f32::round), Some(98.0));

        telemetry.observe(&ApiEvent::RequestUsage {
            session_id: "s".into(),
            request_id: "cancelled".into(),
            provider: "anthropic".into(),
            model: "claude-fable-5-2".into(),
            input: None,
            output: None,
            cache_read_input: None,
            cache_creation_input: None,
        });
        assert!(telemetry.last_was_rewrite());
        assert_eq!(
            telemetry.last_hit_rate().map(f32::round),
            Some(98.0),
            "an attempt with no usage must not turn the carried rewrite into 0%"
        );
        assert_eq!(telemetry.usage.count(), 3);
    }

    #[gpui::test]
    fn the_cache_card_says_rewritten_instead_of_a_zero_percent_miss(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("cache-rewrite", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.apply_cache_card_fixture(false, cx);
            panel.apply(&usage("compacted", 0, 130_000, 4), cx);
            panel.apply(
                &ApiEvent::KvCacheMiss {
                    session_id: panel.session_id.clone(),
                    reason: "compaction".into(),
                    harness_caused: false,
                    missed_tokens: 130_000,
                    read_tokens: 0,
                    expected_tokens: 404_000,
                    documented_cause: Some("session_compaction".into()),
                    message: "KV cache refresh [session_compaction]".into(),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("panel-cache-label-83%").is_some(),
            "the footer keeps the rate before the rewrite"
        );
        assert!(vcx.debug_bounds("panel-cache-label-0%").is_none());
        let position = vcx
            .debug_bounds("panel-cache")
            .expect("cache pill")
            .center();
        vcx.simulate_mouse_move(position, None, Default::default());
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        for selector in [
            "panel-cache-last-request-value-rewritten after compaction",
            "panel-cache-rewrites",
            "panel-cache-miss-2",
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "missing {selector}");
        }
        assert!(
            vcx.debug_bounds("panel-cache-miss-3").is_none(),
            "the rewrite is not listed as a miss"
        );
    }
}

#[test]
fn distinguish_nearly_all_from_a_full_hit() {
    assert_eq!(rate_label(99.78), "99.8% cached");
    assert_eq!(rate_label(100.), "100% cached");
}
