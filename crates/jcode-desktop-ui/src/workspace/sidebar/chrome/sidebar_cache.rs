use super::*;
use crate::swarm_glyph::{Icon, Mark, Motion};

pub(super) fn render(
    session: &jcode_sdk::SessionInfo,
    panel: Option<&Entity<Panel>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<CacheClock>> {
    let expires_at = session
        .context
        .as_ref()
        .and_then(|context| context.cache_expires_at_ms);
    if panel.is_none() && expires_at.is_none() {
        return None;
    }
    let entity = panel.map(Entity::entity_id);
    Some(
        window.use_keyed_state(
            gpui::ElementId::Name(
                format!(
                    "sidebar-cache:{}:{entity:?}:{expires_at:?}",
                    session.session_id
                )
                .into(),
            ),
            cx,
            |_, cx| CacheClock {
                panel: panel.map(Entity::downgrade),
                expires_at,
                _observer: panel.map(|panel| cx.observe(panel, |_, _, cx| cx.notify())),
                tick: None,
            },
        ),
    )
}

pub(super) struct CacheClock {
    panel: Option<gpui::WeakEntity<Panel>>,
    expires_at: Option<i64>,
    _observer: Option<gpui::Subscription>,
    tick: Option<gpui::Task<()>>,
}

impl gpui::Render for CacheClock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let remaining = self
            .panel
            .as_ref()
            .and_then(gpui::WeakEntity::upgrade)
            .and_then(|panel| panel.read(cx).cache_facts())
            .map(|facts| (facts.remaining_secs, facts.is_estimate))
            .or_else(|| {
                self.expires_at.map(|expiry| {
                    let now = swarm_now_ms() as i64;
                    let remaining_ms = expiry.saturating_sub(now).max(0) as u64;
                    (remaining_ms.div_ceil(1_000), true)
                })
            });
        div()
            .flex_none()
            .children(remaining.map(|(seconds, is_estimate)| {
                let cold = seconds == 0;
                if !cold && self.tick.is_none() {
                    self.tick = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(seconds.min(15)))
                            .await;
                        let _ = this.update(cx, |clock, cx| {
                            clock.tick = None;
                            cx.notify();
                        });
                    }));
                }
                let theme = Theme::global();
                let ink = if cold { theme.ERROR } else { theme.TEXT_DIM };
                let label = if cold {
                    "Prompt cache expired"
                } else if is_estimate {
                    "Estimated prompt cache lifetime remaining"
                } else {
                    "Prompt cache lifetime remaining"
                };
                div()
                    .id("sidebar-cache-clock")
                    .debug_selector(move || {
                        if cold {
                            "sidebar-cache-expired".into()
                        } else {
                            "sidebar-cache-warm".into()
                        }
                    })
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .aria_label(label)
                    .tooltip(crate::components::Tooltip::text(label).builder())
                    .text_color(ink)
                    .child(
                        Mark {
                            icon: Icon::Timer,
                            color: ink,
                            size: 10.0,
                            motion: Motion::Still,
                        }
                        .render(None),
                    )
                    .children((!cold).then(|| crate::panel::cache_timer::label(seconds)))
            }))
    }
}
