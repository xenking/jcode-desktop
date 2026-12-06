use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, IntoElement, LayoutId, Pixels, SharedString, Style, StyledText, TextAlign,
    TextRun, TextStyle, Window, div, prelude::*, px, size,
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

#[derive(Clone)]
pub(super) struct InlineShape {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    fonts: Vec<(Range<usize>, SharedString)>,
}

impl InlineShape {
    pub(super) fn new(
        text: SharedString,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        fonts: Vec<(Range<usize>, SharedString)>,
    ) -> Self {
        let highlights = split_highlights_at_font_boundaries(highlights, &fonts);
        Self {
            text,
            highlights,
            fonts,
        }
    }

    pub(super) fn into_styled_text(self) -> StyledText {
        StyledText::new(self.text)
            .with_highlights(self.highlights)
            .with_font_family_overrides(self.fonts)
    }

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

// StyledText only applies a family override to whole runs. Highlight
// coalescing can cross a font boundary, as with adjacent inline code and math.
fn split_highlights_at_font_boundaries(
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    fonts: &[(Range<usize>, SharedString)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    if fonts.is_empty() {
        return highlights;
    }
    let mut bounds: Vec<_> = highlights
        .iter()
        .map(|(range, _)| range)
        .chain(fonts.iter().map(|(range, _)| range))
        .flat_map(|range| [range.start, range.end])
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    let mut styles = highlights.into_iter().peekable();
    let mut fonts = fonts.iter().peekable();
    bounds
        .windows(2)
        .filter_map(|bounds| {
            let (start, end) = (bounds[0], bounds[1]);
            while styles.peek().is_some_and(|(range, _)| range.end <= start) {
                styles.next();
            }
            while fonts.peek().is_some_and(|(range, _)| range.end <= start) {
                fonts.next();
            }
            let style = styles
                .peek()
                .filter(|(range, _)| range.start <= start)
                .map(|(_, style)| *style);
            if style.is_some() || fonts.peek().is_some_and(|(range, _)| range.start <= start) {
                Some((start..end, style.unwrap_or_default()))
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_inline_code_and_math_keep_the_font_boundary_for_shaping() {
        let inline = super::super::inline_spans("`iiiiiiii`$x$");
        assert_eq!(inline.plain, "iiiiiiiix");
        let highlights = super::super::flatten_highlights(&inline.highlights);
        assert_eq!(highlights.len(), 1, "adjacent code and math share a color");
        let shape = InlineShape::new(
            inline.plain.into(),
            highlights,
            inline
                .code_ranges
                .into_iter()
                .map(|range| (range, "Code font".into()))
                .collect(),
        );
        let style = TextStyle {
            font_family: "Prose font".into(),
            ..Default::default()
        };
        let runs = shape.runs(&style);
        let families: Vec<_> = runs
            .iter()
            .map(|run| (run.len, run.font.family.as_ref()))
            .collect();
        assert_eq!(families, [(8, "Code font"), (1, "Prose font")]);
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
