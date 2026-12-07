//! Retention and accounting for distinct completed model requests.

use std::collections::HashSet;
use std::time::Duration;

pub const SHORT_COUNTDOWN_MAX_SECS: u64 = 20 * 60;

/// A provider's retention window and how long is left of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheFacts {
    pub ttl_secs: u64,
    pub remaining_secs: u64,
    pub written_ago_secs: u64,
    /// The provider documents this as a retention estimate, not an expiry.
    pub is_estimate: bool,
    pub cached_tokens: Option<u64>,
}

impl CacheFacts {
    pub fn new(
        ttl_secs: u64,
        is_estimate: bool,
        touched_ms: i64,
        now_ms: i64,
        cached_tokens: Option<u64>,
    ) -> Self {
        let written_ago_secs = now_ms.saturating_sub(touched_ms).max(0) as u64 / 1000;
        Self {
            ttl_secs,
            remaining_secs: ttl_secs.saturating_sub(written_ago_secs),
            written_ago_secs,
            is_estimate,
            cached_tokens,
        }
    }

    pub fn after(self, elapsed_secs: u64) -> Self {
        Self {
            remaining_secs: self.remaining_secs.saturating_sub(elapsed_secs),
            written_ago_secs: self.written_ago_secs.saturating_add(elapsed_secs),
            ..self
        }
    }

    pub fn is_cold(&self) -> bool {
        self.remaining_secs == 0
    }

    /// `Some(0)` means the window is open but close enough to warn.
    pub fn secs_until_warning(&self) -> Option<u64> {
        if self.is_estimate || self.is_cold() {
            return None;
        }
        let boundary = if self.ttl_secs > SHORT_COUNTDOWN_MAX_SECS {
            SHORT_COUNTDOWN_MAX_SECS - 1
        } else {
            (self.ttl_secs / 10).max(60)
        };
        Some(self.remaining_secs.saturating_sub(boundary))
    }

    pub fn expiring_soon(&self) -> bool {
        self.secs_until_warning() == Some(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    prompt: Option<u64>,
    pub read: Option<u64>,
    pub written: Option<u64>,
}

impl Tokens {
    /// `prompt` is the provider-normalized prompt size, not raw input usage.
    pub fn new(prompt: Option<u64>, read: Option<u64>, written: Option<u64>) -> Self {
        Self {
            prompt,
            read,
            written,
        }
    }

    pub fn percent(self) -> Option<f32> {
        let prompt = self.prompt?;
        let read = self.read?;
        (prompt > 0 && read <= prompt).then(|| (read as f64 * 100.0 / prompt as f64) as f32)
    }

    pub fn not_read(self) -> Option<u64> {
        self.prompt?.checked_sub(self.read?)
    }

    pub fn uncached(self) -> Option<u64> {
        self.not_read()?.checked_sub(self.written?)
    }

    /// What the cache did not serve, with its name: the tokens neither read
    /// nor written when the provider reports writes, else everything unread.
    pub fn remainder(self) -> (Option<u64>, &'static str) {
        if self.written.is_none() {
            (self.not_read(), "not read")
        } else {
            (self.uncached(), "uncached")
        }
    }

    fn add(self, next: Self) -> Self {
        fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
            a?.checked_add(b?)
        }
        Self {
            prompt: sum(self.prompt, next.prompt),
            read: sum(self.read, next.read),
            written: sum(self.written, next.written),
        }
    }
}

#[derive(Clone, Default)]
pub struct Usage {
    requests: HashSet<String>,
    /// Attempts that reported a cache reading and can end first-write warming.
    reported: usize,
    pub session: Option<Tokens>,
    pub last: Option<Tokens>,
    /// The newest recorded request settled without provider usage (for example
    /// a cancelled attempt). `last` and `session` still describe the requests
    /// that did report any, so one unreported attempt cannot erase them.
    last_unreported: bool,
}

impl Usage {
    /// Returns false on redelivery, not when two different requests match.
    pub fn record(&mut self, request_id: &str, tokens: Tokens) -> bool {
        if !self.requests.insert(request_id.to_owned()) {
            return false;
        }
        self.last_unreported = false;
        if tokens.percent().is_some() {
            self.reported = self.reported.saturating_add(1);
        }
        self.session = Some(self.session.map_or(tokens, |sum| sum.add(tokens)));
        self.last = Some(tokens);
        true
    }

    /// An attempt that settled without reporting any usage, for example a
    /// cancelled request. That is not a zero-token request: it says nothing
    /// about the cache, so the session sum and the last reported request stay.
    /// Callers decide this from the event's own fields, not from normalized
    /// counters that a provider may leave unknown for other reasons.
    pub fn record_unreported(&mut self, request_id: &str) -> bool {
        if !self.requests.insert(request_id.to_owned()) {
            return false;
        }
        self.last_unreported = true;
        true
    }

    pub fn count(&self) -> usize {
        self.requests.len()
    }

    /// Requests that reported a cache reading, not attempts. The first-write
    /// warming reading must not end because an interrupted attempt or one with
    /// unknown counters was recorded.
    pub fn reported_count(&self) -> usize {
        self.reported
    }

    /// The newest recorded request settled without reporting usage.
    pub fn last_unreported(&self) -> bool {
        self.last_unreported
    }

    /// How much of the latest request's prompt the cache served.
    pub fn last_hit_rate(&self) -> Option<f32> {
        self.last?.percent()
    }

    /// How much of the session's prompts the cache served.
    pub fn session_hit_rate(&self) -> Option<f32> {
        self.session?.percent()
    }
}

// ---- Composer bar status ----

/// Once the countdown is visible, the bar repaints this often.
pub const TICK: Duration = Duration::from_secs(15);
/// Below this share of the last prompt read from cache, the rate is poor: the
/// hover card's red band.
pub const POOR_HIT_RATE: f32 = 25.;
/// Below this the rate is fair, not healthy: the hover card's amber band.
pub const FAIR_HIT_RATE: f32 = 60.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CacheStatus {
    pub retention: Option<CacheFacts>,
    pub hit_rate: Option<f32>,
    /// The rate is carried over: the latest request was an expected rewrite.
    pub rewritten: bool,
    /// At most one reported request seen: its rate is the first write, not a
    /// miss. An attempt with no usage does not count.
    pub warming: bool,
}

/// How loudly the bar speaks about the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheLevel {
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

/// What the bar shows: a level, and a short figure unless it is quiet.
#[derive(Clone, Debug, PartialEq)]
pub struct CacheReading {
    pub level: CacheLevel,
    pub text: Option<String>,
    pub caption: &'static str,
    pub cold: bool,
}

impl CacheReading {
    pub fn quiet() -> Self {
        Self {
            level: CacheLevel::Quiet,
            text: None,
            caption: "Footer: icon only while the cache is warm and hitting well",
            cold: false,
        }
    }

    pub fn rate(level: CacheLevel, rate: f32, caption: &'static str) -> Self {
        Self {
            level,
            text: Some(format!("{rate:.0}%")),
            caption,
            cold: false,
        }
    }
}

impl CacheStatus {
    /// Retention wins over the rate: an expired or lapsing window is what the
    /// next prompt pays for. Otherwise the last request's rate speaks only when
    /// it is not healthy.
    pub fn reading(self) -> CacheReading {
        if let Some(facts) = self.retention {
            if facts.is_cold() {
                return CacheReading {
                    level: CacheLevel::Alarm,
                    text: Some(label(0)),
                    caption: "Footer: cache expired, the next prompt writes it again",
                    cold: true,
                };
            }
            if facts.expiring_soon() {
                return CacheReading {
                    level: CacheLevel::Warn,
                    text: Some(label(facts.remaining_secs)),
                    caption: "Footer: time left before cache expiry",
                    cold: false,
                };
            }
        }
        const RATE: &str = "Footer: % of last prompt read from cache";
        match self.hit_rate {
            Some(rate) if self.rewritten => CacheReading::rate(
                CacheLevel::Rewritten,
                rate,
                "Footer: % read before the latest rewrite",
            ),
            Some(_) if self.warming => CacheReading::quiet(),
            Some(rate) if rate.round() < POOR_HIT_RATE => {
                CacheReading::rate(CacheLevel::Alarm, rate, RATE)
            }
            Some(rate) if rate.round() < FAIR_HIT_RATE => {
                CacheReading::rate(CacheLevel::Warn, rate, RATE)
            }
            _ => CacheReading::quiet(),
        }
    }

    /// When the reading can next change on its own. A visible countdown ticks;
    /// a quiet icon sleeps until the warning boundary (or expiry, for
    /// estimated windows that never warn); an expired window never wakes.
    pub fn next_refresh(self) -> Option<Duration> {
        let facts = self.retention?;
        if facts.is_cold() {
            None
        } else if facts.expiring_soon() {
            Some(TICK.min(Duration::from_secs(facts.remaining_secs)))
        } else {
            let until = facts.secs_until_warning().unwrap_or(facts.remaining_secs);
            Some(Duration::from_secs(until))
        }
    }
}

/// `47m`, `40s`, `cold`. Minutes past the first minute, so a long window
/// reads as one number instead of a clock face. The word "cache" is the drawn
/// timer (snowflake once cold) in front of it, never text.
pub fn label(remaining_secs: u64) -> String {
    match remaining_secs {
        0 => "cold".into(),
        secs if secs >= 60 => format!("{}m", secs.div_ceil(60)),
        secs => format!("{secs}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_retention_warns_only_below_twenty_minutes() {
        let cache = CacheFacts::new(3600, false, 0, 40 * 60_000, None);
        assert_eq!(cache.secs_until_warning(), Some(1));
        assert!(!cache.expiring_soon());
        assert!(cache.after(1).expiring_soon());
        assert!(cache.after(8 * 60).expiring_soon());
        assert!(cache.after(20 * 60).is_cold());
        assert!(!cache.after(20 * 60).expiring_soon());
    }

    #[test]
    fn five_minute_retention_warns_in_its_last_minute() {
        let cache = CacheFacts::new(300, false, 0, 239_000, None);
        assert!(!cache.expiring_soon());
        assert!(cache.after(1).expiring_soon());
        assert!(!cache.after(61).expiring_soon());
    }

    #[test]
    fn estimates_have_no_warning_window() {
        let cache = CacheFacts::new(3600, true, 0, 48 * 60_000, None);
        assert_eq!(cache.remaining_secs, 12 * 60);
        assert_eq!(cache.secs_until_warning(), None);
    }

    #[test]
    fn distinct_calls_are_weighted_by_prompt_size_and_redelivery_is_ignored() {
        let mut usage = Usage::default();
        let warm = Tokens::new(Some(900), Some(810), Some(80));
        let cold = Tokens::new(Some(100), Some(0), Some(0));
        assert_eq!(usage.session, None);
        assert!(usage.record("first", warm));
        assert!(usage.record("second", cold));
        assert!(!usage.record("first", warm));
        assert_eq!(usage.count(), 2);
        assert_eq!(usage.last.unwrap().percent(), Some(0.0));
        assert_eq!(usage.session.unwrap().percent(), Some(81.0));
        assert_eq!(usage.session.unwrap().uncached(), Some(110));
    }

    #[test]
    fn an_attempt_without_usage_does_not_erase_the_session_totals() {
        let mut usage = Usage::default();
        let reported = Tokens::new(Some(100_000), Some(90_000), Some(0));
        assert!(usage.record("first", reported));
        // A cancelled attempt settles with no provider usage at all.
        assert!(usage.record_unreported("cancelled"));
        assert_eq!(usage.count(), 2);
        assert_eq!(usage.reported_count(), 1);
        assert!(usage.last_unreported());
        assert_eq!(usage.session.unwrap().percent(), Some(90.0));
        assert_eq!(usage.last.unwrap().percent(), Some(90.0));
        // A later reported request clears the interrupted reading.
        assert!(usage.record("next", Tokens::new(Some(1_000), Some(500), Some(0))));
        assert!(!usage.last_unreported());
        assert_eq!(usage.reported_count(), 2);
        assert_eq!(usage.session.unwrap().read, Some(90_500));
    }

    #[test]
    fn unknown_counters_are_not_zero() {
        let mut usage = Usage::default();
        let no_write = Tokens::new(Some(100), Some(80), None);
        let no_read = Tokens::new(Some(100), None, Some(0));
        assert_eq!(no_write.percent(), Some(80.0));
        assert_eq!(no_write.not_read(), Some(20));
        assert_eq!(no_write.uncached(), None);
        assert!(usage.record("first", no_write));
        assert!(usage.record("second", no_read));
        assert_eq!(usage.session.unwrap().percent(), None);
        assert_eq!(Tokens::new(Some(0), Some(0), Some(0)).percent(), None);
    }

    /// A healthy reading never ticks: it sleeps until the warning boundary.
    /// Only a visible countdown repaints every few seconds.
    #[test]
    fn only_a_visible_countdown_ticks() {
        let value = |remaining: u64| CacheStatus {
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
        let value = |hit_rate, rewritten, warming| CacheStatus {
            retention: None,
            hit_rate,
            rewritten,
            warming,
        };
        let shown = |value: CacheStatus| {
            let reading = value.reading();
            (reading.level, reading.text)
        };
        assert_eq!(
            shown(value(Some(92.), false, false)),
            (CacheLevel::Quiet, None)
        );
        assert_eq!(shown(value(None, false, false)), (CacheLevel::Quiet, None));
        assert_eq!(
            shown(value(Some(40.), false, false)),
            (CacheLevel::Warn, Some("40%".into()))
        );
        assert_eq!(
            shown(value(Some(3.), false, false)),
            (CacheLevel::Alarm, Some("3%".into()))
        );
        assert_eq!(
            shown(value(Some(0.), false, true)),
            (CacheLevel::Quiet, None)
        );
        assert_eq!(
            shown(value(Some(83.), true, false)),
            (CacheLevel::Rewritten, Some("83%".into()))
        );
    }

    #[test]
    fn countdown_reads_in_minutes_and_says_when_it_is_cold() {
        assert_eq!(label(47 * 60 + 12), "48m");
        assert_eq!(label(60), "1m");
        assert_eq!(label(59), "59s");
        assert_eq!(label(0), "cold");
    }

    /// No pill state spells out "cache": the drawn icon carries the word.
    #[test]
    fn the_label_never_spells_cache() {
        for secs in [0, 1, 59, 60, 300, 3600] {
            assert!(!label(secs).contains("cache"), "{}", label(secs));
        }
    }
}
