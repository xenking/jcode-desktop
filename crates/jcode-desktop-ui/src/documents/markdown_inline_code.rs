//! Rounded inline-code fills, painted behind the original selectable text.
use std::ops::Range;

use gpui::{Bounds, Pixels, TextAlign, TextLayout, Window, point, px, size};

use crate::theme::Theme;

// A small visual inset leaves breathing room without inserting characters into
// selectable/copyable code or changing the paragraph's native wrap positions.
const HORIZONTAL_PADDING: f32 = 3.0;

pub(super) fn paint(
    layout: &TextLayout,
    ranges: &[Range<usize>],
    hover_links: &[Range<usize>],
    window: &mut Window,
    mut painted: impl FnMut(Bounds<Pixels>),
) {
    let align = window.text_style().text_align;
    range_bounds(layout, ranges, align, px(HORIZONTAL_PADDING), |bounds| {
        let quad = gpui::fill(bounds, Theme::global().INLINE_CODE_BG).corner_radii(px(3.));
        window.paint_quad(quad);
        painted(bounds);
    });
    let pointer = window.mouse_position();
    if !hover_links.is_empty()
        && window.content_mask().bounds.contains(&pointer)
        && let Ok(index) = layout.index_for_position(pointer)
        && let Some(range) = hover_links.iter().find(|range| range.contains(&index))
    {
        range_bounds(
            layout,
            std::slice::from_ref(range),
            align,
            px(0.),
            |bounds| {
                let underline = Bounds::new(
                    point(bounds.left(), bounds.bottom() - px(4.)),
                    size(bounds.size.width, px(1.)),
                );
                window.paint_quad(gpui::fill(underline, Theme::global().LINK));
            },
        );
    }
}

// Work from shaped wrap boundaries, not character widths: this keeps Unicode,
// ligatures, mixed fonts and exact wrap endpoints aligned with the text. The
// background layer neither changes layout nor intercepts links or selection.
fn range_bounds(
    layout: &TextLayout,
    ranges: &[Range<usize>],
    align: TextAlign,
    padding: Pixels,
    mut emit: impl FnMut(Bounds<Pixels>),
) {
    if ranges.is_empty() {
        return;
    }
    let bounds = layout.bounds();
    let height = layout.line_height();
    let mut origin = bounds.origin;
    let mut offset = 0;
    for line in layout.line_layouts() {
        let unwrapped = &line.unwrapped_layout;
        let ends = line
            .wrap_boundaries
            .iter()
            .map(|boundary| unwrapped.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index)
            .chain([line.len()]);
        let mut start = 0;
        for end in ends {
            let start_x = unwrapped.x_for_index(start);
            let width = unwrapped.x_for_index(end) - start_x;
            let alignment = match align {
                TextAlign::Left => px(0.),
                TextAlign::Center => (bounds.size.width - width) / 2.,
                TextAlign::Right => bounds.size.width - width,
            };
            for range in ranges {
                let lo = range.start.max(offset + start);
                let hi = range.end.min(offset + end);
                if lo >= hi {
                    continue;
                }
                let left = unwrapped.x_for_index(lo - offset) - start_x;
                let right = unwrapped.x_for_index(hi - offset) - start_x;
                if right > left {
                    emit(Bounds::new(
                        point(origin.x + alignment + left - padding, origin.y),
                        size(right - left + padding * 2., height),
                    ));
                }
            }
            start = end;
            origin.y += height;
        }
        offset += line.len() + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_selection::{self, TextSelection};
    use gpui::{Render, StyledText, div, prelude::*};
    use std::{cell::RefCell, rc::Rc};

    struct Fixture {
        selection: gpui::Entity<TextSelection>,
        layout: TextLayout,
        output: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    }
    impl Render for Fixture {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let source = "prefix diff_tool_result diff_model café🙂 tail";
            let text = StyledText::new(source);
            self.layout = text.layout().clone();
            let layout = self.layout.clone();
            let output = self.output.clone();
            let ranges = vec![7..33, 34..43];
            div()
                .w(px(160.))
                .font_family("monospace")
                .text_size(px(14.))
                .line_height(px(22.))
                .child(text_selection::selectable_with_underlay(
                    self.selection.clone(),
                    "code",
                    source,
                    layout,
                    text,
                    0,
                    Some(move |layout: &TextLayout, window: &mut Window| {
                        let mut output = output.borrow_mut();
                        output.clear();
                        paint(layout, &ranges, &[], window, |bounds| output.push(bounds));
                    }),
                    cx,
                ))
        }
    }

    #[gpui::test]
    fn rounded_code_backgrounds_follow_wrapping_and_unicode(cx: &mut gpui::TestAppContext) {
        let output = Rc::new(RefCell::new(Vec::new()));
        let (view, vcx) = cx.add_window_view(|_, cx| Fixture {
            selection: cx.new(TextSelection::new),
            layout: TextLayout::default(),
            output: output.clone(),
        });
        vcx.run_until_parked();
        let painted = output.borrow();
        assert!(
            painted.len() >= 3,
            "long code wraps into separate rounded fills: {painted:?}"
        );
        view.read_with(vcx, |view, _| {
            let text = view.layout.bounds();
            for rect in painted.iter() {
                assert_eq!(rect.size.height, px(22.));
                assert!(rect.size.width > px(0.));
                assert!(rect.left() >= text.left() - px(HORIZONTAL_PADDING));
                assert!(rect.right() <= text.right() + px(HORIZONTAL_PADDING + 1.));
                assert!(rect.top() >= text.top() && rect.bottom() <= text.bottom() + px(1.));
            }
            // Verify the fill leaves exactly three pixels on either side of
            // the shaped glyphs, while keeping the existing vertical geometry.
            // One range of six glyphs, not the six indices.
            #[allow(clippy::single_range_in_vec_init)]
            let whole = [0..6];
            let mut padded = Vec::new();
            range_bounds(
                &view.layout,
                &whole,
                TextAlign::Left,
                px(HORIZONTAL_PADDING),
                |rect| padded.push(rect),
            );
            assert_eq!(padded.len(), 1);
            let lines = view.layout.line_layouts();
            let line = &lines[0].unwrapped_layout;
            assert_eq!(padded[0].left(), text.left() + line.x_for_index(0) - px(3.));
            assert_eq!(
                padded[0].right(),
                text.left() + line.x_for_index(6) + px(3.)
            );
            assert_eq!(padded[0].top(), text.top());
            range_bounds(
                &view.layout,
                &[],
                TextAlign::Left,
                px(HORIZONTAL_PADDING),
                |_| panic!("unexpected fill"),
            );
            #[allow(clippy::single_range_in_vec_init)]
            let empty = [7..7];
            range_bounds(
                &view.layout,
                &empty,
                TextAlign::Left,
                px(HORIZONTAL_PADDING),
                |_| panic!("unexpected fill"),
            );
        });
    }
}
