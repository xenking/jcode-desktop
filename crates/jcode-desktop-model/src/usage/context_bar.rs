//! Geometry of the Context Window bar: where occupancy, the auto-compaction
//! limit and the long-context billing cutoff sit along a track that spans the
//! model's usable window, and which limit a dragged handle chooses.
//!
//! Every position is a share of the window from 0 (leading edge) to 1
//! (trailing edge), so the view only multiplies by its own width.

/// The handle never goes below this share of the context window.
const MIN_LIMIT_SHARE: f64 = 0.10;
/// The handle never goes above this share of the context window.
const MAX_LIMIT_SHARE: f64 = 0.95;

/// A bar spanning a known, non-empty context window of `window` tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextBar {
    window: u64,
}

impl ContextBar {
    /// The bar for a `window` of tokens, or `None` when the window is empty.
    pub fn new(window: u64) -> Option<Self> {
        (window > 0).then_some(Self { window })
    }

    /// Share of the track `used` tokens fill, capped at the full track.
    pub fn occupied(self, used: u64) -> f32 {
        (used as f64 / self.window as f64).min(1.) as f32
    }

    /// Where a marker for `tokens` sits, or `None` when it falls at or past
    /// the end of the window and so has no place on the track.
    pub fn marker(self, tokens: u64) -> Option<f32> {
        (tokens < self.window).then(|| (tokens as f64 / self.window as f64) as f32)
    }

    /// Room between `used` and the compaction `limit`, or `None` when the
    /// limit is off the track or already reached.
    pub fn headroom(self, used: u64, limit: u64) -> Option<f32> {
        let room = self.marker(limit)? - self.occupied(used);
        (room > 0.).then_some(room)
    }

    /// The compaction limit for a pointer at `x` over a track drawn from
    /// `left` to `left + width`: snapped to a round step and kept inside
    /// 10%-95% of the window.
    pub fn limit_at_pointer(self, x: f32, left: f32, width: f32) -> u64 {
        let share = if width > 0. {
            f64::from((x - left) / width)
        } else {
            0.
        };
        self.limit_at_share(share)
    }

    fn limit_at_share(self, share: f64) -> u64 {
        let window = self.window as f64;
        let step = self.step();
        let steps = |tokens: f64| tokens / step as f64;
        // `clamp` keeps NaN, which then casts to 0 and lands on `low`.
        let snapped = steps(share.clamp(0., 1.) * window).round() as u64 * step;
        let low = (steps(window * MIN_LIMIT_SHARE).ceil() as u64).max(1) * step;
        let high = steps(window * MAX_LIMIT_SHARE).floor() as u64 * step;
        snapped.clamp(low, high.max(low))
    }

    /// Granularity the limit snaps to.
    fn step(self) -> u64 {
        match self.window {
            100_000.. => 10_000,
            10_000.. => 1_000,
            _ => 100,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ContextBar;

    fn bar(window: u64) -> ContextBar {
        ContextBar::new(window).expect("non-empty window")
    }

    #[test]
    fn pointer_maps_to_a_snapped_limit() {
        // Half way over a 1M window is 500k.
        assert_eq!(bar(1_000_000).limit_at_pointer(250., 50., 400.), 500_000);
        // 33.3% snaps to the nearest 10k.
        assert_eq!(bar(1_000_000).limit_at_pointer(133.4, 0., 400.), 330_000);
        assert_eq!(bar(1_000_000).limit_at_pointer(133.9, 0., 400.), 330_000);
    }

    #[test]
    fn limit_is_clamped_to_ten_through_ninety_five_percent() {
        assert_eq!(bar(1_000_000).limit_at_pointer(-40., 0., 400.), 100_000);
        assert_eq!(bar(1_000_000).limit_at_pointer(10., 0., 400.), 100_000);
        assert_eq!(bar(1_000_000).limit_at_pointer(900., 0., 400.), 950_000);
        assert_eq!(bar(983_000).limit_at_pointer(399., 0., 400.), 930_000);
        assert_eq!(bar(983_000).limit_at_pointer(0., 0., 400.), 100_000);
    }

    #[test]
    fn small_windows_use_finer_steps() {
        assert_eq!(bar(200_000).step(), 10_000);
        assert_eq!(bar(65_000).step(), 1_000);
        assert_eq!(bar(65_000).limit_at_share(0.5), 33_000);
        assert_eq!(bar(4_000).step(), 100);
        // Even a tiny window keeps at least one step as its floor.
        assert_eq!(bar(1).limit_at_share(0.5), 100);
    }

    #[test]
    fn degenerate_input_does_not_panic() {
        assert_eq!(ContextBar::new(0), None);
        assert_eq!(bar(200_000).limit_at_pointer(5., 0., 0.), 20_000);
        assert_eq!(bar(200_000).limit_at_pointer(f32::NAN, 0., 400.), 20_000);
    }

    #[test]
    fn occupancy_is_capped_at_the_full_track() {
        assert_eq!(bar(1_000_000).occupied(250_000), 0.25);
        assert_eq!(bar(1_000_000).occupied(2_000_000), 1.);
    }

    #[test]
    fn markers_past_the_window_are_hidden() {
        assert_eq!(bar(400_000).marker(100_000), Some(0.25));
        assert_eq!(bar(400_000).marker(400_000), None);
        assert_eq!(bar(400_000).marker(500_000), None);
    }

    #[test]
    fn headroom_spans_occupancy_to_the_limit() {
        assert_eq!(bar(1_000_000).headroom(250_000, 750_000), Some(0.5));
        // Past the limit, or with the limit off the track, there is no room.
        assert_eq!(bar(1_000_000).headroom(800_000, 750_000), None);
        assert_eq!(bar(1_000_000).headroom(750_000, 750_000), None);
        assert_eq!(bar(1_000_000).headroom(250_000, 1_000_000), None);
    }
}
