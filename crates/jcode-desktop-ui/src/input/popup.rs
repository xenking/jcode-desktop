//! Same-frame positioning for the input's out-of-flow suggestions.
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Point, Position, Size, Style, Window, point, prelude::*,
    px, relative, size,
};

const EDGE: f32 = 8.;
// One-pixel borders and p_1 (four pixels) on both vertical sides.
const CHROME: f32 = 10.;
/// Room for a group header and about three model rows.
const MIN_ABOVE: f32 = 200.;
const SIDE_GAP: f32 = 8.;
const SIDE_WIDTH: f32 = 340.;

pub(crate) fn scroll_height(viewport: Pixels, model: bool) -> Pixels {
    let height = f32::from(viewport);
    px((height * if model { 0.6 } else { 0.35 })
        .min(if model { 480. } else { 280. })
        .min((height - 2. * EDGE - CHROME).max(0.)))
}

fn origin(
    anchor: Point<Pixels>,
    popup: Size<Pixels>,
    viewport: Size<Pixels>,
    gap: Pixels,
) -> Point<Pixels> {
    let fit = |preferred: Pixels, extent: Pixels, limit: Pixels| {
        let margin = px(EDGE).min(((limit - extent) / 2.).max(px(0.)));
        preferred
            .max(margin)
            .min((limit - extent - margin).max(margin))
    };
    point(
        fit(anchor.x, popup.width, viewport.width),
        fit(anchor.y - gap - popup.height, popup.height, viewport.height),
    )
}

fn available_side(composer: Bounds<Pixels>, viewport: Size<Pixels>, gap: Pixels) -> (bool, Pixels) {
    let above = (composer.top() - gap - px(EDGE)).max(px(0.));
    let below = (viewport.height - composer.bottom() - gap - px(EDGE)).max(px(0.));
    // Always open upward when a usable list fits there, even if more room is
    // below: a menu that jumps between sides reads as unpredictable. The list
    // scrolls, so it only needs space for a few rows. Fall back to the larger
    // side only when the composer sits against the top edge.
    if above >= px(MIN_ABOVE).min(scroll_height(viewport.height, true) + px(CHROME))
        || above >= below
    {
        (true, above)
    } else {
        (false, below)
    }
}

pub(crate) struct Popup {
    child: AnyElement,
    sidecar: Option<Sidecar>,
    gap: Pixels,
    dismiss: Option<Dismiss>,
    anchor: Anchor,
    only_above: bool,
}

struct Sidecar(Option<AnyElement>);

pub(crate) struct Placement {
    main: Bounds<Pixels>,
    side: Option<Bounds<Pixels>>,
}

enum Anchor {
    SearchInput,
    Composer,
    ComposerRight,
}

pub(crate) type Dismiss = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

impl Popup {
    pub(crate) fn new(child: impl IntoElement, gap: Pixels) -> Self {
        Self {
            child: child.into_any_element(),
            sidecar: None,
            gap,
            dismiss: None,
            anchor: Anchor::SearchInput,
            only_above: false,
        }
    }

    pub(crate) fn at_composer(mut self) -> Self {
        self.anchor = Anchor::Composer;
        self
    }

    pub(crate) fn only_above(mut self) -> Self {
        self.only_above = true;
        self
    }

    pub(crate) fn at_composer_right(mut self) -> Self {
        self.anchor = Anchor::ComposerRight;
        self
    }

    pub(crate) fn dismiss_outside(mut self, dismiss: Option<Dismiss>) -> Self {
        self.dismiss = dismiss;
        self
    }

    pub(super) fn with_sidecar(mut self, detail: Option<impl IntoElement>) -> Self {
        self.sidecar = Some(Sidecar(detail.map(IntoElement::into_any_element)));
        self
    }
}

impl Element for Popup {
    type RequestLayoutState = ();
    type PrepaintState = Placement;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    #[allow(clippy::field_reassign_with_default)]
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // This out-of-flow marker follows the full composer's current layout,
        // not cached bounds from the previous frame (stale during resizing).
        let mut style = Style::default();
        style.position = Position::Absolute;
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Placement {
        let viewport = window.viewport_size();
        let usable_width = (viewport.width - px(2. * EDGE)).max(px(0.));
        // Reserve the same width even when a search has no selected row.
        let stacked = self.sidecar.is_some() && usable_width < px(560.);
        let side_left = bounds.center().x >= viewport.width / 2.;
        let (side_width, reserve) = if self.sidecar.is_some() && !stacked {
            let gap = px(SIDE_GAP).min(usable_width);
            let side_width = ((usable_width - gap) * 0.4).min(px(SIDE_WIDTH));
            (side_width, side_width + gap)
        } else {
            (px(0.), px(0.))
        };
        let width = if self.sidecar.is_some() {
            bounds.size.width.clamp(px(380.), px(640.))
        } else {
            bounds.size.width
        }
        .min((usable_width - reserve).max(px(0.)));
        let (above, available) = if self.only_above {
            (true, (bounds.top() - self.gap - px(EDGE)).max(px(0.)))
        } else {
            available_side(bounds, viewport, self.gap)
        };
        let below_list = if stacked { available * 0.4 } else { px(0.) };
        let available = available - below_list;
        // max_h_full on the popup resolves against this definite space. Its
        // flex/min_h_0 scroll subtree shrinks without hiding borders or rows.
        let measured = self.child.layout_as_root(
            size(
                AvailableSpace::Definite(width),
                AvailableSpace::Definite(available),
            ),
            window,
            cx,
        );
        let y = if above {
            bounds.top()
        } else {
            bounds.bottom() + measured.height + below_list + self.gap * 2.
        };
        let extent = size(measured.width + reserve, measured.height + below_list);
        let inset = if side_left { reserve } else { px(0.) };
        let x = match self.anchor {
            Anchor::ComposerRight => bounds.right() - extent.width,
            _ if self.sidecar.is_some() => bounds.center().x - measured.width / 2. - inset,
            _ => bounds.left(),
        };
        let origin = origin(point(x, y), extent, viewport, self.gap);
        let main_origin = point(origin.x + inset, origin.y);
        self.child.prepaint_at(main_origin, window, cx);
        let side = self.sidecar.as_mut().and_then(|sidecar| {
            let detail = sidecar.0.as_mut()?;
            let (side_width, height) = if stacked {
                (measured.width, (below_list - px(SIDE_GAP)).max(px(0.)))
            } else {
                (side_width, available.min(measured.height.max(px(340.))))
            };
            let measured_side = detail.layout_as_root(
                size(
                    AvailableSpace::Definite(side_width),
                    AvailableSpace::Definite(height),
                ),
                window,
                cx,
            );
            let corner = if stacked {
                point(
                    origin.x,
                    origin.y + measured.height + px(SIDE_GAP).min(below_list),
                )
            } else {
                let left = if side_left {
                    origin.x
                } else {
                    main_origin.x + measured.width + px(SIDE_GAP)
                };
                let top = if above {
                    origin.y.min(bounds.top() - self.gap - measured_side.height)
                } else {
                    origin.y
                };
                point(left, top.max(px(EDGE)))
            };
            detail.prepaint_at(corner, window, cx);
            Some(Bounds::new(corner, measured_side))
        });
        Placement {
            main: Bounds::new(main_origin, measured),
            side,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        anchor: Bounds<Pixels>,
        _: &mut (),
        popup: &mut Placement,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        if let Some(Sidecar(Some(detail))) = &mut self.sidecar {
            detail.paint(window, cx);
        }
        if let Some(dismiss) = self.dismiss.clone() {
            let dismiss = move |window: &mut Window, cx: &mut App| dismiss(window, cx);
            match self.anchor {
                Anchor::SearchInput => crate::popover::dismiss_outside(
                    window,
                    [anchor, popup.main, popup.side.unwrap_or(popup.main)],
                    dismiss,
                ),
                // The main composer is the positioning reference, not part of
                // this popover's interactive surface.
                Anchor::Composer | Anchor::ComposerRight => {
                    crate::popover::dismiss_outside(window, [popup.main], dismiss)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Entity, TestAppContext, div};
    struct Fixture {
        input: Entity<super::super::PromptInput>,
        top: f32,
    }
    impl Render for Fixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .pt(px(self.top))
                .px(px(12.))
                .child(self.input.clone())
        }
    }

    #[gpui::test]
    fn rendered_model_suggestions_stay_inside_resized_viewport(cx: &mut TestAppContext) {
        check_rendered_model_suggestions(cx);
    }

    fn check_rendered_model_suggestions(cx: &mut TestAppContext) {
        let (view, vcx) = cx.add_window_view(|_, cx| {
            let input = cx.new(|cx| super::super::PromptInput::new(cx, "test", |_, _, _, _| {}));
            input.update(cx, |input, cx| {
                input.command_models = (0..60).map(|i| format!("provider:model-{i}")).collect();
                input.command_completion = true;
                input.set_content("/model ".into(), cx);
            });
            Fixture { input, top: 20. }
        });
        let handle = vcx.update(|window, _| window.window_handle());
        for (width, height) in [(800., 600.), (320., 240.), (240., 100.), (1000., 800.)] {
            vcx.simulate_window_resize(handle, size(px(width), px(height)));
            for top in [0., height / 2., height - 40.] {
                view.update(vcx, |view, cx| {
                    view.top = top;
                    cx.notify();
                });
                vcx.run_until_parked();
                let popup = vcx
                    .debug_bounds("slash-command-overlay")
                    .expect("visible suggestions");
                assert!(popup.top() >= px(0.) && popup.left() >= px(0.), "{popup:?}");
                assert!(
                    popup.bottom() <= px(height) && popup.right() <= px(width),
                    "{popup:?} in {width}x{height}"
                );
                let scroll = vcx.debug_bounds("slash-command-scroll").unwrap();
                assert!(scroll.size.height > px(0.));
                let composer = vcx.debug_bounds("prompt-input").unwrap();
                assert!(
                    popup.bottom() <= composer.top() || popup.top() >= composer.bottom(),
                    "popup {popup:?} overlaps composer {composer:?}"
                );
            }
        }
    }

    #[test]
    fn suggestions_fit_at_top_center_bottom_and_after_resize() {
        for (width, height) in [(240., 100.), (320., 240.), (800., 600.), (1600., 1000.)] {
            for model in [false, true] {
                let viewport = size(px(width), px(height));
                let popup = size(
                    px(width - 16.),
                    scroll_height(viewport.height, model) + px(CHROME),
                );
                for y in [0., 20., height / 2., height, height + 500.] {
                    for x in [-100., 0., width / 2., width + 100.] {
                        for gap in [4., 10.] {
                            let p = origin(point(px(x), px(y)), popup, viewport, px(gap));
                            assert!(p.x >= px(0.) && p.y >= px(0.));
                            assert!(p.x + popup.width <= viewport.width);
                            assert!(p.y + popup.height <= viewport.height);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn suggestions_open_upward_unless_the_composer_hugs_the_top() {
        let viewport = size(px(1000.), px(880.));
        let composer = |top: f32| Bounds::new(point(px(0.), px(top)), size(px(800.), px(200.)));
        // More room below than above, but plenty for a scrolling list.
        assert!(available_side(composer(380.), viewport, px(4.)).0);
        assert!(available_side(composer(220.), viewport, px(4.)).0);
        // Pinned near the top: there is no usable space above.
        assert!(!available_side(composer(60.), viewport, px(4.)).0);
    }

    #[test]
    fn suggestions_remain_above_composer_when_space_allows() {
        let popup = size(px(400.), px(200.));
        assert_eq!(
            origin(
                point(px(50.), px(500.)),
                popup,
                size(px(800.), px(600.)),
                px(4.)
            ),
            point(px(50.), px(296.))
        );
    }
}
