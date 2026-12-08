//! Owner prompt text for message rail markers whose history is not paged in.
//!
//! The daemon answers `get_prompt_previews` with bounded, text-only windows
//! keyed by session-wide owner-turn ordinal (the rail's dash index). This
//! cache decides which windows to ask for and keeps the answers, so hovering
//! any marker shows the real request without pulling transcript pages.
use std::collections::{BTreeMap, BTreeSet};

/// Ordinals per request. The daemon caps a response at 256 previews of at
/// most 600 characters, so a window stays well under one frame.
pub const WINDOW: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailPrompt {
    pub text: String,
    pub truncated: bool,
    pub ask: bool,
}

#[derive(Clone, Debug, Default)]
pub struct RailPromptCache {
    prompts: BTreeMap<usize, RailPrompt>,
    /// Window starts with a request in flight.
    pending: BTreeSet<usize>,
    /// Window starts the daemon has answered.
    answered: BTreeSet<usize>,
    total: Option<usize>,
    preload_end: usize,
    next_window: usize,
    /// Bumped by [`reset`](RailPromptCache::reset); echoed by requests so an
    /// answer from before a reset never lands.
    generation: u64,
}

/// One window to fetch. Send `generation` with it and hand it back to
/// [`RailPromptCache::apply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailPromptRequest {
    pub generation: u64,
    pub from: usize,
    pub limit: usize,
}

impl RailPromptCache {
    pub fn get(&self, ordinal: usize) -> Option<&RailPrompt> {
        self.prompts.get(&ordinal)
    }

    /// Owner prompts in the session as of the last answer.
    pub fn total(&self) -> Option<usize> {
        self.total
    }

    /// The window to request so `ordinal` gets text, if none is cached or in
    /// flight, and marks it pending.
    pub fn want(&mut self, ordinal: usize) -> Option<RailPromptRequest> {
        let from = ordinal - ordinal % WINDOW;
        if self.prompts.contains_key(&ordinal)
            || self.pending.contains(&from)
            || self.answered.contains(&from)
        {
            return None;
        }
        self.pending.insert(from);
        Some(RailPromptRequest {
            generation: self.generation,
            from,
            limit: WINDOW,
        })
    }

    /// Windows covering every ordinal below `unloaded`: the dashes that only
    /// exist as placeholders until their pages load.
    pub fn preload(&mut self, unloaded: usize) -> Vec<RailPromptRequest> {
        self.preload_end = self.preload_end.max(unloaded);
        let mut ready = Vec::new();
        // Leave the session worker free for user input between batches.
        while self.pending.len() < 3 && self.next_window < self.preload_end {
            let ordinal = self.next_window;
            self.next_window = ordinal.saturating_add(WINDOW);
            if let Some(request) = self.want(ordinal) {
                ready.push(request);
            }
        }
        ready
    }

    /// Store an answer. Answers from before a [`reset`](Self::reset) are
    /// dropped. A failed window can be asked for again.
    pub fn apply(
        &mut self,
        generation: u64,
        from: usize,
        result: Result<(usize, Vec<(usize, RailPrompt)>), String>,
    ) -> bool {
        if generation != self.generation || !self.pending.remove(&from) {
            return false;
        }
        let Ok((total, prompts)) = result else {
            return false;
        };
        self.total = Some(total);
        self.answered.insert(from);
        self.prompts.extend(
            prompts
                .into_iter()
                .filter(|(ordinal, _)| (from..from + WINDOW).contains(ordinal)),
        );
        true
    }

    /// Forget everything: the session's prompts changed (rewind, edit, a new
    /// attachment) so ordinals may now name different turns.
    pub fn reset(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(text: &str) -> RailPrompt {
        RailPrompt {
            text: text.into(),
            truncated: false,
            ask: false,
        }
    }

    fn answer(from: usize, total: usize) -> Result<(usize, Vec<(usize, RailPrompt)>), String> {
        Ok((
            total,
            (from..(from + WINDOW).min(total))
                .map(|i| (i, prompt(&format!("request {i}"))))
                .collect(),
        ))
    }

    #[test]
    fn preload_covers_first_middle_and_last_unloaded_markers_in_bounded_windows() {
        let mut cache = RailPromptCache::default();
        // 1000 owner turns, the newest 40 paged in.
        let mut windows = cache.preload(960);
        assert_eq!(windows.len(), 3);
        assert!(windows.iter().all(|request| request.limit == WINDOW));
        assert!(
            cache.preload(960).is_empty(),
            "in-flight windows are not re-sent"
        );
        let mut count = 0;
        while !windows.is_empty() {
            assert!(windows.len() <= 3);
            for request in windows {
                count += 1;
                assert!(cache.apply(0, request.from, answer(request.from, 1000)));
            }
            windows = cache.preload(0);
        }
        assert_eq!(count, 8);
        for ordinal in [0, 480, 959] {
            assert_eq!(
                cache.get(ordinal).unwrap().text,
                format!("request {ordinal}")
            );
            assert_eq!(cache.want(ordinal), None);
        }
        assert_eq!(cache.total(), Some(1000));
    }

    #[test]
    fn hover_requests_only_its_window_and_failures_retry() {
        let mut cache = RailPromptCache::default();
        let window = Some(RailPromptRequest {
            generation: 0,
            from: 256,
            limit: WINDOW,
        });
        assert_eq!(cache.want(300), window);
        assert_eq!(cache.want(301), None);
        assert!(!cache.apply(0, 256, Err("offline".into())));
        assert_eq!(cache.want(300), window);
        assert!(cache.apply(0, 256, answer(256, 400)));
        assert_eq!(cache.get(300).unwrap().text, "request 300");
    }

    #[test]
    fn answers_from_before_a_reset_are_dropped() {
        let mut cache = RailPromptCache::default();
        let stale = cache.want(5).unwrap();
        cache.reset();
        let fresh = cache.want(5).unwrap();
        assert_eq!(fresh.from, stale.from);
        assert!(!cache.apply(stale.generation, stale.from, answer(0, 10)));
        assert!(cache.get(5).is_none());
        assert!(cache.apply(fresh.generation, fresh.from, answer(0, 10)));
    }

    #[test]
    fn rows_outside_the_window_are_ignored() {
        let mut cache = RailPromptCache::default();
        cache.want(0);
        cache.apply(
            0,
            0,
            Ok((500, vec![(0, prompt("a")), (WINDOW, prompt("b"))])),
        );
        assert!(cache.get(WINDOW).is_none());
    }
}
