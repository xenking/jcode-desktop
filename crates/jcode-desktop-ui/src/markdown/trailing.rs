use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, IntoElement, LayoutId, Pixels, SharedString, Style, TextAlign, TextRun,
    TextStyle, Window, div, prelude::*, px, size,
};

pub(crate) struct TrailingLabel {
    width: Pixels,
    pub(super) element: gpui::AnyElement,
    right_inset: Pixels,
}

impl TrailingLabel {
    pub(crate) fn new(width: Pixels, element: gpui::AnyElement) -> Self {
        Self {
            width,
            element,
            right_inset: px(0.),
        }
    }

    pub(super) fn past_inset(mut self, inset: Pixels) -> Self {
        self.right_inset = inset;
        self
    }
}

pub(super) struct InlineShape {
    pub(super) text: SharedString,
    pub(super) highlights: Vec<(Range<usize>, HighlightStyle)>,
    pub(super) fonts: Vec<(Range<usize>, SharedString)>,
}

impl InlineShape {
    fn runs(&self, style: &TextStyle) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let mut end = 0;
        let mut push = |range: Range<usize>, style: TextStyle| {
            let mut run = style.to_run(range.len());
            if let Some((_, family)) = self
                .fonts
                .iter()
                .find(|(font, _)| font.start <= range.start && range.end <= font.end)
            {
                run.font.family = family.clone();
            }
            runs.push(run);
        };
        for (range, highlight) in &self.highlights {
            if end < range.start {
                push(end..range.start, style.clone());
            }
            push(range.clone(), style.clone().highlight(*highlight));
            end = range.end;
        }
        if end < self.text.len() {
            push(end..self.text.len(), style.clone());
        }
        runs
    }

    pub(super) fn with_label(
        self,
        child: gpui::AnyElement,
        label: TrailingLabel,
    ) -> gpui::AnyElement {
        let right = label.width + px(6.) - label.right_inset;
        div()
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .child(child)
            .child(TrailingSpace { shape: self, right })
            .child(
                div()
                    .absolute()
                    .right(-label.right_inset)
                    .bottom(px(2.))
                    .child(label.element),
            )
            .into_any_element()
    }
}

struct TrailingSpace {
    shape: InlineShape,
    right: Pixels,
}

impl IntoElement for TrailingSpace {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for TrailingSpace {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let style = window.text_style();
        let text = self.shape.text.clone();
        let runs = self.shape.runs(&style);
        let text_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let right = self.right;
        let align = style.text_align;
        let layout =
            window.request_measured_layout(Style::default(), move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let fits = width.is_some_and(|width| {
                    let Ok(lines) = window.text_system().shape_text(
                        text.clone(),
                        text_size,
                        &runs,
                        Some(width),
                        None,
                    ) else {
                        return false;
                    };
                    let used = lines.last().map_or(px(0.), |line| {
                        line.position_for_index(line.len(), line_height)
                            .map_or(width, |end| end.x)
                    });
                    let remaining = match align {
                        TextAlign::Left => width - used,
                        TextAlign::Center => (width - used) / 2.,
                        TextAlign::Right => px(0.),
                    };
                    right <= remaining
                });
                size(
                    width.unwrap_or(px(0.)),
                    if fits { px(0.) } else { line_height },
                )
            });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}
