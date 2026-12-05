use super::*;
use crate::swarm_glyph::{Icon, Mark, Motion};

pub(super) fn render(
    session: &str,
    panel: &Entity<Panel>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<CacheClock> {
    window.use_keyed_state(
        gpui::ElementId::Name(format!("sidebar-cache:{session}:{:?}", panel.entity_id()).into()),
        cx,
        |_, cx| CacheClock {
            panel: panel.downgrade(),
            _observer: cx.observe(panel, |_, _, cx| cx.notify()),
            tick: None,
        },
    )
}

pub(super) struct CacheClock {
    panel: gpui::WeakEntity<Panel>,
    _observer: gpui::Subscription,
    tick: Option<gpui::Task<()>>,
}

impl gpui::Render for CacheClock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let facts = self
            .panel
            .upgrade()
            .and_then(|panel| panel.read(cx).cache_facts());
        div().flex_none().children(facts.map(|facts| {
            let cold = facts.is_cold();
            if !cold && self.tick.is_none() {
                self.tick = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(facts.remaining_secs.min(15)))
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
            } else if facts.is_estimate {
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
                .children((!cold).then(|| crate::panel::cache_timer::label(facts.remaining_secs)))
        }))
    }
}
