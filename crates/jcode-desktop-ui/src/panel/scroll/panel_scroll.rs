//! Wheel scrolling of the transcript with momentum.
use super::*;

impl Panel {
    // Programmatic list offsets do not invoke the user-scroll callback.
    // Release live following before either a direct offset or the first frame.
    pub(super) fn begin_transcript_scroll(&mut self, toward_history: bool) {
        self.release_startup_preview();
        if toward_history {
            self.stick_to_bottom = false;
            self.prefetch_older_history();
        }
    }

    fn prefetch_older_history(&mut self) {
        // The virtual list has no heights for distant rows. Bound the
        // lookahead by both logical rows and the visible page.
        if self
            .history_paging
            .as_ref()
            .is_some_and(|p| p.has_older() && !p.in_flight)
            && self.transcript_list.logical_scroll_top().item_ix <= 12
            && -self.transcript_list.scroll_px_offset_for_scrollbar().y
                <= self.transcript_list.viewport_bounds().size.height
        {
            self.request_older_history();
        }
    }

    pub(crate) fn scroll_transcript_direct(&mut self, delta_y: f32, cx: &mut Context<Self>) {
        self.cancel_transcript_momentum();
        self.begin_transcript_scroll(delta_y > 0.);
        let current = self.transcript_list.scroll_px_offset_for_scrollbar();
        self.transcript_list
            .set_offset_from_scrollbar(point(current.x, current.y + px(delta_y)));
        if delta_y > 0.0 {
            self.prefetch_older_history();
        }
        if delta_y <= 0.0 || self.transcript_list.max_offset_for_scrollbar().y == px(0.) {
            self.resume_transcript_follow_after_scroll(cx);
        }
        self.flicker_diagnostics
            .borrow_mut()
            .scroll_applied(f32::from(
                current.y - self.transcript_list.scroll_px_offset_for_scrollbar().y,
            ));
        cx.notify();
    }

    pub(crate) fn schedule_transcript_wheel_frame(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.transcript_wheel_frame.is_none() || self.transcript_wheel_frame_pending {
            return;
        }
        self.transcript_wheel_frame_pending = true;
        let panel = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = panel.update(cx, |panel, cx| {
                panel.transcript_wheel_frame_pending = false;
                let Some(previous) = panel.transcript_wheel_frame else {
                    return;
                };
                let now = cx.background_executor().now();
                let elapsed = now.saturating_duration_since(previous);
                // Do not replay stale momentum after a suspended/hidden window.
                if elapsed > Duration::from_millis(250) {
                    panel.cancel_transcript_momentum();
                    return;
                }
                panel.transcript_wheel_frame = Some(now);
                if !panel.advance_transcript_wheel_by(elapsed, cx) {
                    panel.cancel_transcript_momentum();
                }
            });
        });
    }

    #[cfg(test)]
    pub(crate) fn advance_transcript_wheel(&mut self, cx: &mut Context<Self>) -> bool {
        self.advance_transcript_wheel_by(Duration::from_millis(16), cx)
    }

    pub(crate) fn advance_transcript_wheel_by(
        &mut self,
        elapsed: Duration,
        cx: &mut Context<Self>,
    ) -> bool {
        if elapsed.is_zero() {
            cx.notify();
            return true;
        }
        let current = self.transcript_list.scroll_px_offset_for_scrollbar();
        if current.y >= px(0.)
            && self.transcript_wheel_glide.toward_history()
            && self.history_paging.as_ref().is_some_and(|p| p.in_flight)
        {
            // A page boundary is temporary. Hold up to one screen of the
            // current gesture while the daemon fetches the preceding rows.
            if self.transcript_wheel_glide.await_history(
                elapsed,
                f32::from(self.transcript_list.viewport_bounds().size.height),
            ) {
                cx.notify();
                return true;
            }
            return false;
        }
        let Some(step) = self.transcript_wheel_glide.take_step(elapsed) else {
            return false;
        };
        let max = f32::from(self.transcript_list.max_offset_for_scrollbar().y).max(0.0);
        let target = (f32::from(current.y) - step).clamp(-max, 0.0);
        self.transcript_list
            .set_offset_from_scrollbar(point(current.x, px(target)));
        if step < 0.0 && current.y < px(0.) {
            self.prefetch_older_history();
        }
        // The first glide step can still be within the bottom tolerance.
        // Only movement toward the tail should use that tolerance to reattach.
        if step > 0.0 || max == 0.0 {
            self.resume_transcript_follow_after_scroll(cx);
        }
        self.flicker_diagnostics
            .borrow_mut()
            .scroll_applied(f32::from(current.y) - target);
        if step < 0. && target >= 0. && self.history_paging.as_ref().is_some_and(|p| p.in_flight) {
            self.transcript_wheel_glide.retain_overshoot(
                step,
                f32::from(current.y),
                f32::from(self.transcript_list.viewport_bounds().size.height),
            );
        } else if (step < 0.0 && target >= 0.0) || (step > 0.0 && target <= -max) {
            self.transcript_wheel_glide.cancel();
        }
        cx.notify();
        self.transcript_wheel_glide.is_gliding()
    }
}
