//! Drawn reasoning-effort marks.
//!
//! The composer bar, the Thinking Effort menu, the model picker and the worker
//! rows draw the level as a mark, never as a text glyph. The five rungs from
//! low to max are the Spark family (`icons/effort-*.svg`): a small plus, a
//! hollow sparkle, a heavier sparkle, a sparkle with rays and an eight-ray
//! burst. Off is a slashed ring, minimal a ring with an eighth filled, and the
//! swarm modes a connected cluster. Every mark is a monochrome SVG whose paint
//! is only an alpha mask: the element's text color is its ink, taken from the
//! heat scale (`effort::tint`), so no font or file decides the color.

use gpui::prelude::FluentBuilder;
use gpui::{AnyElement, Rgba, svg};
use gpui::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};

use crate::theme::{Palette, Theme};

#[path = "spark_assets.rs"]
mod spark_assets;
use spark_assets::SparkLevel;

/// What a level draws as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Glyph {
    /// Reasoning off: a ring crossed by a slash.
    Off,
    /// The bottom rung: a ring with its first eighth filled from 12 o'clock.
    Minimal,
    /// Low to max: the Spark family.
    Spark(SparkLevel),
    /// Orchestration modes: a cluster of connected nodes.
    Swarm { deep: bool },
}

/// The glyph for a level, or `None` for a value that names no known rung, so
/// an unknown level keeps its word rather than borrowing a mark.
pub(crate) fn glyph(effort: &str) -> Option<Glyph> {
    Some(match effort.trim().to_ascii_lowercase().as_str() {
        "none" => Glyph::Off,
        "minimal" => Glyph::Minimal,
        "low" => Glyph::Spark(SparkLevel::Low),
        "medium" => Glyph::Spark(SparkLevel::Medium),
        "high" => Glyph::Spark(SparkLevel::High),
        "xhigh" => Glyph::Spark(SparkLevel::XHigh),
        "max" => Glyph::Spark(SparkLevel::Max),
        "swarm" => Glyph::Swarm { deep: false },
        "swarm-deep" => Glyph::Swarm { deep: true },
        _ => return None,
    })
}

impl Glyph {
    /// The monochrome SVG for this glyph.
    pub(crate) fn svg(self) -> &'static [u8] {
        match self {
            Self::Off => include_bytes!("icons/effort-none.svg"),
            Self::Minimal => include_bytes!("icons/effort-minimal.svg"),
            Self::Spark(level) => level.svg(),
            Self::Swarm { deep: false } => include_bytes!("icons/effort-swarm.svg"),
            Self::Swarm { deep: true } => include_bytes!("icons/effort-swarm-deep.svg"),
        }
    }
}

/// The SVG for `effort`, or `None` for an unknown level. Menus that take raw
/// icon data (the Thinking Effort menu) draw the same mark as the bar.
pub(crate) fn svg_data(effort: &str) -> Option<&'static [u8]> {
    glyph(effort).map(Glyph::svg)
}

/// Ink for a level: the heat scale, with the swarm modes in the accent so they
/// read as their own thing rather than the faint bottom rung.
pub(crate) fn ink(effort: &str, theme: &Palette) -> Rgba {
    match glyph(effort) {
        Some(Glyph::Swarm { .. }) => theme.ACCENT,
        _ => crate::effort::tint(effort, theme),
    }
}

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

    const LEVELS: [&str; 9] = [
        "none",
        "minimal",
        "low",
        "medium",
        "high",
        "xhigh",
        "max",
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
    fn spark_shapes_match_the_five_effort_levels() {
        for (level, expected) in [
            ("low", SparkLevel::Low),
            ("medium", SparkLevel::Medium),
            ("high", SparkLevel::High),
            ("xhigh", SparkLevel::XHigh),
            (" Max ", SparkLevel::Max),
        ] {
            assert_eq!(glyph(level), Some(Glyph::Spark(expected)));
            assert!(expected.svg().starts_with(b"<svg"));
            assert_eq!(svg_data(level), Some(expected.svg()));
        }
        assert_eq!(glyph("none"), Some(Glyph::Off));
        assert_eq!(glyph("minimal"), Some(Glyph::Minimal));
        assert_eq!(glyph("swarm"), Some(Glyph::Swarm { deep: false }));
        assert_eq!(glyph("swarm-deep"), Some(Glyph::Swarm { deep: true }));
        assert_eq!(glyph("future"), None);
    }

    /// Off and minimal stay rings, not sparks: off is slashed, minimal fills
    /// an eighth. An unknown level gets no mark at all.
    #[test]
    fn off_minimal_and_unknown_levels_keep_their_own_marks() {
        let text = |level| std::str::from_utf8(svg_data(level).unwrap()).unwrap();
        for level in ["none", "minimal"] {
            assert!(text(level).contains("<circle"), "{level} is a ring");
        }
        assert!(text("none").contains("M4 12 L12 4"), "off is slashed");
        assert!(
            text("minimal").contains(" A3.9 3.9 "),
            "minimal is a sector"
        );
        for unknown in ["future", "", "ultra", "swarm-deeper"] {
            assert_eq!(glyph(unknown), None, "{unknown:?}");
            assert!(svg_data(unknown).is_none(), "{unknown:?}");
        }
    }

    /// Each level has its own well-formed monochrome SVG, painted only in an
    /// alpha mask so the caller's ink is the only color.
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
        assert_eq!(ink("high", theme), crate::effort::tint("high", theme));
    }
}
