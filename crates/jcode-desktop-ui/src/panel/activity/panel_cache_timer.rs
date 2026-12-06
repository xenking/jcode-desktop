//! Prompt-cache status for the composer bar: a quiet icon while the cache is
//! warm and hitting well, a short countdown when it is about to lapse, and a
//! short figure when something went wrong.
use super::live::Live;
use super::*;

#[path = "panel_cache_card.rs"]
pub(super) mod card;

use crate::components::styles::{TextSize, hover_bg};
use jcode_desktop_model::prompt_cache::CacheFacts;
use std::time::{SystemTime, UNIX_EPOCH};

/// Once the countdown is visible, only the leaf view repaints.
const TICK: Duration = Duration::from_secs(15);
/// Below this share of the last prompt read from cache, the rate is poor: the
/// hover card's red band.
const POOR_HIT_RATE: f32 = 25.;
/// Below this the rate is fair, not healthy: the hover card's amber band.
const FAIR_HIT_RATE: f32 = 60.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CachePillValue {
    retention: Option<CacheFacts>,
    hit_rate: Option<f32>,
    /// The rate is carried over: the latest request was an expected rewrite.
    rewritten: bool,
    /// At most one request seen: its rate is the first write, not a miss.
    warming: bool,
}

/// How loudly the bar speaks about the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    /// Warm and hitting well (or nothing measured yet): the icon alone.
    Quiet,
    /// The window closes soon, or the rate is only fair: amber figure.
    Warn,
    /// The latest request rewrote the cache by design: the rate before it, in
    /// the accent.
    Rewritten,
    /// Expired or poorly hit: red figure.
    Alarm,
}

impl Level {
    fn ink(self, theme: &Palette) -> gpui::Rgba {
        match self {
            Self::Quiet => theme.composer_secondary(),
            Self::Warn => theme.WARN,
            Self::Rewritten => theme.ACCENT,
            Self::Alarm => theme.ERROR,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::Warn => "warn",
            Self::Rewritten => "rewritten",
            Self::Alarm => "alarm",
        }
    }
}

/// What the bar shows: a level, and a short figure unless it is quiet.
#[derive(Clone, Debug, PartialEq)]
struct Reading {
    level: Level,
    text: Option<String>,
    caption: &'static str,
    cold: bool,
}

impl Reading {
    fn quiet() -> Self {
        Self {
            level: Level::Quiet,
            text: None,
            caption: "Footer: icon only while the cache is warm and hitting well",
            cold: false,
        }
    }

    fn rate(level: Level, rate: f32, caption: &'static str) -> Self {
        Self {
            level,
            text: Some(format!("{rate:.0}%")),
            caption,
            cold: false,
        }
    }
}

impl CachePillValue {
    /// Retention wins over the rate: an expired or lapsing window is what the
    /// next prompt pays for. Otherwise the last request's rate speaks only when
    /// it is not healthy.
    fn reading(self) -> Reading {
        if let Some(facts) = self.retention {
            if facts.is_cold() {
                return Reading {
                    level: Level::Alarm,
                    text: Some(label(0)),
                    caption: "Footer: cache expired, the next prompt writes it again",
                    cold: true,
                };
            }
            if facts.expiring_soon() {
                return Reading {
                    level: Level::Warn,
                    text: Some(label(facts.remaining_secs)),
                    caption: "Footer: time left before cache expiry",
                    cold: false,
                };
            }
        }
        const RATE: &str = "Footer: % of last prompt read from cache";
        match self.hit_rate {
            Some(rate) if self.rewritten => Reading::rate(
                Level::Rewritten,
                rate,
                "Footer: % read before the latest rewrite",
            ),
            Some(_) if self.warming => Reading::quiet(),
            Some(rate) if rate.round() < POOR_HIT_RATE => Reading::rate(Level::Alarm, rate, RATE),
            Some(rate) if rate.round() < FAIR_HIT_RATE => Reading::rate(Level::Warn, rate, RATE),
            _ => Reading::quiet(),
        }
    }

    /// When the reading can next change on its own. A visible countdown ticks;
    /// a quiet icon sleeps until the warning boundary (or expiry, for
    /// estimated windows that never warn); an expired window never wakes.
    fn next_refresh(self) -> Option<Duration> {
        let facts = self.retention?;
        if facts.is_cold() {
            None
        } else if facts.expiring_soon() {
            Some(TICK.min(Duration::from_secs(facts.remaining_secs)))
        } else {
            let until = facts
                .secs_until_warning()
                .unwrap_or(facts.remaining_secs);
            Some(Duration::from_secs(until))
        }
    }
}

/// `47m`, `40s`, `cold`. Minutes past the first minute, so a long window
/// reads as one number instead of a clock face. The word "cache" is the drawn
/// timer (snowflake once cold) in front of it, never text.
pub(crate) fn label(remaining_secs: u64) -> String {
    match remaining_secs {
        0 => "cold".into(),
        secs if secs >= 60 => format!("{}m", secs.div_ceil(60)),
        secs => format!("{secs}s"),
    }
}

/// `1h`, `5m`, `47m`: compact spans for the hover text.
pub(super) fn span(secs: u64) -> String {
    if secs >= 3600 && secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{}s", secs)
    }
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

impl Panel {
    /// The newest usage event reporting a positive cache read or write. Its
    /// timestamp estimates when the request refreshed the provider's window.
    fn last_cache_touch(&self) -> Option<(i64, Option<u64>)> {
        self.response_stats.cache_touch().or_else(|| {
            self.items.iter().rev().find_map(|item| match item {
                Item::ResponseStats(stats) => {
                    let tokens = stats
                        .cache_read_tokens
                        .filter(|tokens| *tokens > 0)
                        .or(stats.cache_creation_tokens.filter(|tokens| *tokens > 0))?;
                    stats
                        .cache_at_ms
                        .or(stats.at_ms)
                        .map(|at| (at, Some(tokens)))
                }
                _ => None,
            })
        })
    }

    fn cache_retention(&self) -> Option<(&str, u64)> {
        let provider = self
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())?;
        let ttl =
            jcode_base::provider::cache_ttl_for_provider_model(provider, self.model.as_deref())?;
        Some((provider, ttl))
    }

    /// Match the popover's latest request route once telemetry is available.
    /// Without it, restored turns and in-flight usage can still seed retention.
    pub(crate) fn cache_facts(&self) -> Option<CacheFacts> {
        if self.cache_telemetry.has_requests() {
            let on_route = self
                .cache_telemetry
                .is_on_route(self.provider.as_deref(), self.model.as_deref());
            let live = on_route
                .then(|| self.response_stats.cache_touch())
                .flatten();
            return self.cache_telemetry.retention(live);
        }
        let (provider, ttl_secs) = self.cache_retention()?;
        let latest = self.last_cache_touch();
        if let Some(facts) = self.cache_telemetry.keepalive_retention(
            provider,
            self.model.as_deref(),
            latest.map(|(at, _)| at),
        ) {
            return Some(facts);
        }
        let (touched_ms, cached_tokens) = latest?;
        Some(CacheFacts::new(
            ttl_secs,
            jcode_base::provider::cache_ttl_is_estimate(provider),
            touched_ms,
            now_ms(),
            cached_tokens,
        ))
    }

    fn cache_pill_value(&self) -> Option<CachePillValue> {
        let retention = self.cache_facts();
        let known_ttl = retention.is_some() || self.cache_retention().is_some();
        (known_ttl || self.cache_telemetry.has_requests()).then(|| CachePillValue {
            retention,
            hit_rate: self.cache_telemetry.last_hit_rate(),
            rewritten: self.cache_telemetry.last_was_rewrite(),
            warming: self.cache_telemetry.request_count() <= 1,
        })
    }

    /// What this panel's cache pill and hover card read of it.
    fn cache_source(panel: &Entity<Self>) -> CacheSource {
        CacheSource::new(
            Live::of(panel, |panel: &Panel, _| panel.session_id.clone()),
            Live::of(panel, |panel: &Panel, _| panel.cache_view()),
        )
    }

    pub(super) fn render_cache_pill(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let value = self.cache_pill_value()?;
        let source = Self::cache_source(&cx.entity());
        Some(self.swarm_marks.pinned(
            |cx| CachePill::new(value, source, cx),
            |view, cx| view.set(value, cx),
            cx,
        ))
    }
}

impl Panel {
    pub(crate) fn seed_sidebar_cache_fixture(&mut self, age_ms: i64, cx: &mut Context<Self>) {
        self.provider = Some("anthropic".into());
        self.model = Some("claude-opus-5-5".into());
        self.items
            .push(Item::ResponseStats(super::response_stats::ResponseStats {
                at_ms: Some(now_ms() - age_ms),
                cache_read_tokens: Some(18_200),
                ..Default::default()
            }));
        cx.notify();
    }

    /// Offline screenshot fixture (`JCODE_DESKTOP_SCREENSHOT_BAR=<effort>`):
    /// a cache-capable route, a level, a context reading and a response that
    /// touched the cache 12 minutes ago, so the bar shows every drawn mark.
    pub(crate) fn apply_bar_fixture(&mut self, effort: &str, cx: &mut Context<Self>) {
        self.provider = Some("anthropic".into());
        self.model = Some("claude-opus-5-5".into());
        self.reasoning_effort = Some(effort.into());
        self.note_context_occupancy(
            116_000,
            jcode_sdk::api::ContextOccupancySource::HistoricalReport,
        );
        // The fixture panel is narrow; the location would push the status
        // marks out of the row, and it is not what this review is about.
        self.working_dir = None;
        // The coordinator is parked on its running workers, so the swarm
        // pill shows the wait mark beside the live count.
        let running: Vec<String> = self
            .swarm_workers
            .iter()
            .filter(|worker| worker.is_live())
            .map(|worker| worker.session_id.clone())
            .collect();
        if !running.is_empty() {
            self.pending_awaits = vec![jcode_sdk::PendingAwait {
                requested_ids: running,
                deadline_unix_ms: u64::MAX,
            }];
        }
        self.items
            .push(Item::ResponseStats(super::response_stats::ResponseStats {
                at_ms: Some(now_ms() - 12 * 60_000),
                cache_read_tokens: Some(18_200),
                ..Default::default()
            }));
        // `JCODE_DESKTOP_SCREENSHOT_EFFORT_MENU=1` also opens the `/effort`
        // picker so its drawn rows can be reviewed offline.
        if std::env::var("JCODE_DESKTOP_SCREENSHOT_EFFORT_MENU").as_deref() == Ok("1") {
            self.open_picker_search(PickerKind::Effort, cx);
        }
        self.apply_speed_picker_fixture(cx);
        cx.notify();
    }
}

/// What the pill and its hover card read of the panel that owns them.
#[derive(Clone)]
pub(crate) struct CacheSource {
    session: Live<String>,
    card: Live<card::CacheView>,
}

impl CacheSource {
    pub(super) fn new(session: Live<String>, card: Live<card::CacheView>) -> Self {
        Self { session, card }
    }
}

/// A leaf view that wakes at the warning boundary, then ticks only while
/// displaying a live countdown.
pub(crate) struct CachePill {
    value: CachePillValue,
    source: CacheSource,
    anchor: Instant,
    tick: Option<Task<()>>,
}

impl CachePill {
    pub(crate) fn new(value: CachePillValue, source: CacheSource, cx: &mut Context<Self>) -> Self {
        Self {
            value,
            source,
            anchor: cx.background_executor().now(),
            tick: None,
        }
    }

    pub(crate) fn set(&mut self, value: CachePillValue, cx: &mut Context<Self>) {
        if self.value != value {
            self.value = value;
            self.anchor = cx.background_executor().now();
            self.tick = None;
            cx.notify();
        }
    }

    pub(super) fn caption(&self, now: Instant) -> &'static str {
        self.live(now).reading().caption
    }

    pub(super) fn retention(&self, now: Instant) -> Option<CacheFacts> {
        self.live(now).retention
    }

    fn live(&self, now: Instant) -> CachePillValue {
        let elapsed = now.saturating_duration_since(self.anchor).as_secs();
        CachePillValue {
            retention: self.value.retention.map(|facts| facts.after(elapsed)),
            ..self.value
        }
    }
}

impl Render for CachePill {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("CachePill");
        let value = self.live(cx.background_executor().now());
        if self.tick.is_none()
            && let Some(delay) = value.next_refresh()
        {
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |pill, cx| {
                    pill.tick = None;
                    cx.notify();
                });
            }));
        }
        let reading = value.reading();
        let theme = Theme::global();
        let source = self.source.clone();
        let card_reading = Live::of(&cx.entity(), |pill: &CachePill, cx| {
            let now = cx.background_executor().now();
            card::PillReading {
                caption: pill.caption(now),
                facts: pill.retention(now),
            }
        });
        use crate::swarm_glyph::Icon;
        let icon = if reading.cold {
            Icon::Snowflake
        } else {
            Icon::Timer
        };
        let ink = reading.level.ink(theme);
        let level = reading.level.key();
        // Cold is said by the red snowflake alone; only a countdown or a
        // poor hit rate carries a figure.
        let text = reading.text.filter(|_| !reading.cold);
        let has_text = text.is_some();
        // A bare bar mark, no pill: square while it is the icon alone, and
        // only as wide as its figure otherwise.
        div()
            .id("panel-cache")
            .debug_selector(|| "panel-cache".into())
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .h(px(super::chrome::TAB_HEIGHT))
            .min_w(px(super::chrome::TAB_HEIGHT))
            .when(has_text, |el| el.px(px(5.)))
            .rounded(crate::components::styles::Radius::MD)
            .hover(|el| el.bg(hover_bg()))
            .text_size(TextSize::XSmall.px())
            .font_family(theme.FONT_MONO)
            .whitespace_nowrap()
            .text_color(ink)
            .child(
                div()
                    .debug_selector(move || format!("panel-cache-level-{level}"))
                    .flex_none()
                    .child(
                        div()
                            .debug_selector(move || {
                                format!("panel-cache-icon-{icon:?}").to_lowercase()
                            })
                            .flex_none()
                            .child(
                                crate::swarm_glyph::Mark::still(
                                    icon,
                                    ink,
                                    super::chrome::BAR_ICON,
                                )
                                .render(None),
                            ),
                    ),
            )
            .children(text.map(|text| {
                div()
                    .debug_selector({
                        let text = text.clone();
                        move || format!("panel-cache-label-{text}")
                    })
                    .child(text)
            }))
            .children(crate::fixture_control_targets::marker(
                || "hover:panel-cache".into(),
                || source.session.get(cx),
            ))
            .tooltip(move |_, cx| {
                cx.new(|cx| {
                    source.card.follow(cx);
                    card_reading.follow(cx);
                    card::CacheTooltip {
                        view: source.card.clone(),
                        pill: card_reading.clone(),
                    }
                })
                .into()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn live_model_requests_refresh_cache_before_the_turn_finishes(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "cache-live".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("anthropic".into());
            panel.items.push(Item::ResponseStats(
                super::super::response_stats::ResponseStats {
                    at_ms: Some(now_ms() - 37 * 60_000),
                    cache_read_tokens: Some(1000),
                    ..Default::default()
                },
            ));
            panel.apply(
                &ApiEvent::TokenUsage {
                    session_id: "cache-live".into(),
                    input: 100,
                    output: 10,
                    cache_read_input: Some(1000),
                    cache_creation_input: None,
                    effective_budget: None,
                },
                cx,
            );
            let facts = panel.cache_facts().expect("cache facts");
            assert!(
                facts.written_ago_secs < 5,
                "live usage must refresh timer: {facts:?}"
            );
        });
    }

    #[test]
    fn countdown_reads_in_minutes_and_says_when_it_is_cold() {
        assert_eq!(label(47 * 60 + 12), "48m");
        assert_eq!(label(60), "1m");
        assert_eq!(label(59), "59s");
        assert_eq!(label(0), "cold");
    }

    #[gpui::test]
    fn one_hour_cache_warns_at_twelve_minutes_even_with_a_high_hit_rate(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        panel.update(vcx, |panel, _| {
            panel.provider = Some("anthropic".into());
            panel.model = Some("claude-opus-5-5".into());
            assert_eq!(panel.cache_retention().unwrap().1, 3600);
            panel.cache_telemetry.observe_at(
                &ApiEvent::RequestUsage {
                    session_id: panel.session_id.clone(),
                    request_id: "warm-claude".into(),
                    provider: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    input: Some(2000),
                    output: None,
                    cache_read_input: Some(98_000),
                    cache_creation_input: Some(0),
                },
                now_ms() - 48 * 60_000,
            );
            assert_eq!(panel.cache_telemetry.last_hit_rate(), Some(98.0));
            let reading = panel.cache_pill_value().unwrap().reading();
            assert_eq!(reading.text.as_deref(), Some("12m"));
            assert_eq!(reading.level, Level::Warn);
            assert_eq!(reading.level.ink(Theme::global()), Theme::global().WARN);
            let facts = panel.cache_facts().unwrap();
            assert_eq!(facts.written_ago_secs, 48 * 60);
        });
    }

    /// Warm and healthy is the icon alone; the countdown appears in amber at
    /// the warning boundary and turns into a red "cold" at expiry, all without
    /// input.
    #[gpui::test]
    fn cache_pill_repaints_at_warning_and_expiry_without_input(cx: &mut gpui::TestAppContext) {
        for (ttl, remaining, warning) in [
            (3600, 1200, "panel-cache-label-20m"),
            (300, 61, "panel-cache-label-1m"),
        ] {
            let (_, vcx) = cx.add_window_view(|_, cx| {
                let panel = cx.new(|cx| Panel::new_preview(PreviewState::Empty, cx));
                let value = CachePillValue {
                    retention: Some(CacheFacts::new(
                        ttl,
                        false,
                        0,
                        (ttl - remaining) as i64 * 1000,
                        None,
                    )),
                    hit_rate: Some(98.0),
                    rewritten: false,
                    warming: false,
                };
                CachePill::new(value, Panel::cache_source(&panel), cx)
            });
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("panel-cache-level-quiet").is_some());
            assert!(vcx.debug_bounds("panel-cache-icon-timer").is_some());
            assert!(
                vcx.debug_bounds("panel-cache-label-98%").is_none(),
                "a healthy rate stays out of the bar"
            );
            vcx.executor().advance_clock(Duration::from_secs(1));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds(warning).is_some(), "missing {warning}");
            assert!(vcx.debug_bounds("panel-cache-level-warn").is_some());
            vcx.executor().advance_clock(Duration::from_secs(remaining));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("panel-cache-label-cold").is_none());
            assert!(vcx.debug_bounds("panel-cache-level-alarm").is_some());
            assert!(vcx.debug_bounds("panel-cache-icon-snowflake").is_some());
        }
    }

    /// A healthy reading never ticks: it sleeps until the warning boundary.
    /// Only a visible countdown repaints every few seconds.
    #[test]
    fn only_a_visible_countdown_ticks() {
        let value = |remaining: u64| CachePillValue {
            retention: Some(CacheFacts::new(
                3600,
                false,
                0,
                (3600 - remaining) as i64 * 1000,
                None,
            )),
            hit_rate: Some(98.0),
            rewritten: false,
            warming: false,
        };
        assert_eq!(value(3000).next_refresh(), Some(Duration::from_secs(1801)));
        assert_eq!(value(600).next_refresh(), Some(TICK));
        assert_eq!(value(5).next_refresh(), Some(Duration::from_secs(5)));
        assert_eq!(value(0).next_refresh(), None);
    }

    /// Poor rates are red, fair ones amber, a carried-over rate after an
    /// expected rewrite is in the accent, and the first write is no miss.
    #[test]
    fn the_rate_speaks_only_when_it_is_not_healthy() {
        let value = |hit_rate, rewritten, warming| CachePillValue {
            retention: None,
            hit_rate,
            rewritten,
            warming,
        };
        let shown = |value: CachePillValue| {
            let reading = value.reading();
            (reading.level, reading.text)
        };
        assert_eq!(shown(value(Some(92.), false, false)), (Level::Quiet, None));
        assert_eq!(shown(value(None, false, false)), (Level::Quiet, None));
        assert_eq!(
            shown(value(Some(40.), false, false)),
            (Level::Warn, Some("40%".into()))
        );
        assert_eq!(
            shown(value(Some(3.), false, false)),
            (Level::Alarm, Some("3%".into()))
        );
        assert_eq!(shown(value(Some(0.), false, true)), (Level::Quiet, None));
        assert_eq!(
            shown(value(Some(83.), true, false)),
            (Level::Rewritten, Some("83%".into()))
        );
        let theme = Theme::global();
        assert_eq!(Level::Quiet.ink(theme), theme.composer_secondary());
        assert_eq!(Level::Alarm.ink(theme), theme.ERROR);
        assert_eq!(Level::Rewritten.ink(theme), theme.ACCENT);
    }

    #[gpui::test]
    fn hit_rate_uses_the_last_completed_request_even_if_zero_or_missing(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        panel.update(vcx, |panel, cx| {
            panel.apply_bar_fixture("high", cx);
            let value = panel.cache_pill_value().unwrap();
            assert_eq!(value.hit_rate, None);
            assert_eq!(value.reading(), Reading::quiet());
            panel.apply_cache_card_fixture(false, cx);
            let rate = |panel: &Panel| panel.cache_pill_value().unwrap().hit_rate.map(f32::round);
            assert_eq!(rate(panel), Some(83.0));
            assert_eq!(panel.cache_pill_value().unwrap().reading().text, None);

            panel.provider = Some("openai".into());
            assert_eq!(rate(panel), Some(83.0));
            for (request_id, read, rate, expected) in [
                ("openai-warm", Some(60), Some(60.0), None),
                ("openai-cold", Some(0), Some(0.0), Some("0%")),
                ("openai-unreported", None, None, None),
            ] {
                panel.apply(
                    &ApiEvent::RequestUsage {
                        session_id: panel.session_id.clone(),
                        request_id: request_id.into(),
                        provider: "openai".into(),
                        model: "gpt-5.6-sol".into(),
                        input: Some(100),
                        output: None,
                        cache_read_input: read,
                        cache_creation_input: None,
                    },
                    cx,
                );
                let value = panel.cache_pill_value().unwrap();
                assert_eq!(value.hit_rate.map(f32::round), rate, "{request_id}");
                assert_eq!(value.reading().text.as_deref(), expected, "{request_id}");
            }
        });
    }

    /// No pill state spells out "cache": the drawn icon carries the word.
    #[test]
    fn the_label_never_spells_cache() {
        for secs in [0, 1, 59, 60, 300, 3600] {
            assert!(!label(secs).contains("cache"), "{}", label(secs));
        }
    }

    #[test]
    fn facts_count_down_from_the_last_touch() {
        let warm = CacheFacts::new(
            3600,
            false,
            1_000_000,
            1_000_000 + 47 * 60_000,
            Some(18_200),
        );
        assert_eq!(warm.remaining_secs, 3600 - 47 * 60);
        assert_eq!(warm.written_ago_secs, 47 * 60);
        assert!(!warm.is_cold());
        assert!(
            warm.expiring_soon(),
            "47m since last use leaves 13m and warns"
        );

        let cold = CacheFacts::new(300, false, 0, 600_000, None);
        assert!(cold.is_cold());
        assert_eq!(label(cold.remaining_secs), "cold");
    }

    #[test]
    fn retention_duration_formats_hours_minutes_and_seconds() {
        assert_eq!(span(3600), "1h");
        assert_eq!(span(300), "5m");
        assert_eq!(span(20), "20s");
    }

    /// The bar shows the countdown for a provider whose retention is known,
    /// built from the newest settled response's cache tokens.
    #[gpui::test]
    fn the_bar_shows_the_countdown_for_a_cache_capable_provider(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("cache-bar", cx);
            workspace
        });
        let panel = workspace.update(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("gemini".into());
            panel.model = Some("gemini-3.1-pro".into());
            panel.items.push(Item::ResponseStats(
                super::super::response_stats::ResponseStats {
                    at_ms: Some(now_ms() - 2 * 60_000),
                    cache_read_tokens: Some(18_200),
                    ..Default::default()
                },
            ));
            cx.notify();
        });
        vcx.run_until_parked();
        // A warm window three minutes from expiry is fine: the bar shows the
        // drawn timer alone, the size of the other bar marks, centered on a
        // square bar button with no pill fill.
        assert!(vcx.debug_bounds("panel-cache-level-quiet").is_some());
        assert!(vcx.debug_bounds("panel-cache-label-3m").is_none());
        let pill = vcx.debug_bounds("panel-cache").expect("pill");
        let icon = vcx
            .debug_bounds("panel-cache-icon-timer")
            .expect("timer icon");
        assert_eq!(icon.size.width, px(super::super::chrome::BAR_ICON));
        assert_eq!(
            pill.size,
            gpui::size(
                px(super::super::chrome::TAB_HEIGHT),
                px(super::super::chrome::TAB_HEIGHT)
            )
        );
        assert_eq!(icon.center(), pill.center());
        let reading = panel.read_with(vcx, |panel, _| panel.cache_pill_value().unwrap().reading());
        assert_eq!(reading, Reading::quiet());
        let facts = panel
            .read_with(vcx, |panel, _| panel.cache_facts())
            .expect("facts");
        assert!(facts.remaining_secs > 0, "{facts:?}");
        assert_eq!(facts.written_ago_secs, 2 * 60, "{facts:?}");
        assert_eq!(facts.cached_tokens, Some(18_200));

        // A provider with no documented retention shows nothing rather than an
        // invented window.
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("cursor".into());
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-cache").is_none());
        assert!(
            panel
                .read_with(vcx, |panel, _| panel.cache_facts())
                .is_none()
        );
    }
}
