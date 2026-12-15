//! Drawn reasoning-effort marks.
//!
//! The composer bar, the Thinking Effort menu, the model picker and the worker
//! rows draw the level as a mark, never as a text glyph. The five rungs from
//! low to max are the Spark family (`icons/effort-*.svg`): a small plus, a
//! hollow sparkle, a heavier sparkle, a sparkle with rays and an eight-ray
//! burst. Off is a slashed ring, minimal a ring with an eighth filled, and the
//! swarm modes a connected cluster. Every mark is a monochrome SVG whose paint
//! is only an alpha mask: the element's text color is its ink, taken from the
//! heat scale (`effort_presentation::ink`), so no font or file decides the color.

use gpui::prelude::FluentBuilder;
use gpui::{AnyElement, Rgba, svg};
use gpui::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};

use crate::theme::{Palette, Theme};

use crate::effort_presentation::{ink, svg_data};

/// The drawn mark for `effort` at `size` points, or `None` for an unknown
/// level. The element carries `effort-icon-<level>` for tests.
pub(crate) fn icon(effort: &str, size: f32) -> Option<AnyElement> {
    draw(effort, size, None)
}

/// Picker rows invert their paper on selection. The mark keeps its own opaque
/// paper and a contrast-checked ink, so neither hover nor selection washes it
/// out.
pub(crate) fn picker_icon(effort: &str, size: f32) -> Option<AnyElement> {
    draw(effort, size, Some(picker_palette(effort, Theme::global())))
}

fn draw(effort: &str, size: f32, palette: Option<(Rgba, Rgba)>) -> Option<AnyElement> {
    let data = svg_data(effort)?;
    let key = effort.trim().to_ascii_lowercase();
    let ink = palette.map_or_else(|| ink(effort, Theme::global()), |(ink, _)| ink);
    Some(
        div()
            .debug_selector(move || format!("effort-icon-{key}"))
            .flex_none()
            .size(px(size + if palette.is_some() { 4. } else { 0. }))
            .when_some(palette, |el, (_, bg)| el.rounded_full().bg(bg).p(px(2.)))
            .child(svg().data(data).size(px(size)).flex_none().text_color(ink))
            .into_any_element(),
    )
}

fn luminance(color: Rgba) -> f32 {
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn picker_palette(effort: &str, theme: &Palette) -> (Rgba, Rgba) {
    let bg = Rgba {
        a: 1.,
        ..theme.HEADER_BG
    };
    let color = Rgba {
        a: 1.,
        ..ink(effort, theme)
    };
    let paper = luminance(bg);
    let edge = if contrast(paper, 0.) >= contrast(paper, 1.) {
        0.
    } else {
        1.
    };
    let fg = (0_u8..8)
        .map(|step| {
            let toward_edge = f32::from(step) / 8.;
            let mix = |c| c + (edge - c) * toward_edge;
            Rgba {
                r: mix(color.r),
                g: mix(color.g),
                b: mix(color.b),
                a: 1.,
            }
        })
        .find(|fg| contrast(luminance(*fg), paper) >= 3.5)
        .unwrap_or(Rgba {
            r: edge,
            g: edge,
            b: edge,
            a: 1.,
        });
    (fg, bg)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVELS: [&str; 10] = [
        "none",
        "minimal",
        "low",
        "medium",
        "high",
        "xhigh",
        "max",
        "persistent",
        "swarm",
        "swarm-deep",
    ];

    #[test]
    fn picker_rung_marks_have_at_least_three_to_one_contrast() {
        let mut minimum = 21.0_f32;
        for preset in crate::theme::ThemePreset::ALL {
            let theme = Theme::preview(preset);
            for level in LEVELS {
                let (fg, bg) = picker_palette(level, theme);
                assert_eq!(
                    bg.a, 1.,
                    "backplate must isolate the mark from either row color"
                );
                assert_eq!(fg.a, 1.);
                let ratio = contrast(luminance(fg), luminance(bg));
                assert!(ratio >= 3., "{preset:?} {level}: {ratio:.2}:1");
                minimum = minimum.min(ratio);
            }
        }
        eprintln!("Minimum picker glyph contrast across all presets and levels: {minimum:.2}:1");
    }

    #[test]
    fn unknown_levels_keep_their_name_without_borrowing_a_mark() {
        for unknown in ["future", "", "ultra", "swarm-deeper"] {
            assert!(svg_data(unknown).is_none(), "{unknown}");
        }
    }

    #[test]
    fn every_level_has_a_distinct_monochrome_svg() {
        let marks: Vec<&[u8]> = LEVELS.iter().filter_map(|l| svg_data(l)).collect();
        assert_eq!(marks.len(), LEVELS.len());
        for (index, mark) in marks.iter().enumerate() {
            let text = std::str::from_utf8(mark).unwrap().trim_end();
            assert!(
                text.starts_with("<svg ") && text.ends_with("</svg>"),
                "{text}"
            );
            assert!(text.contains("viewBox="));
            assert!(
                !text.contains('#') && !text.contains("rgb"),
                "{} hardcodes a color",
                LEVELS[index]
            );
            assert!(
                marks[..index].iter().all(|other| other != mark),
                "{} repeats an earlier mark",
                LEVELS[index]
            );
        }
    }

    #[test]
    fn swarm_modes_are_inked_apart_from_the_faint_bottom_rung() {
        let theme = Theme::global();
        assert_eq!(ink("swarm", theme), theme.ACCENT);
    }
}
