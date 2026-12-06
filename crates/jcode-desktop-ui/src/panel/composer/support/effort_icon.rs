//! Drawn reasoning-effort marks.
//!
//! The composer bar, the Thinking Effort menu, the model picker and the worker
//! rows draw the level as a lightbulb, never as a text glyph. The bulb gains a
//! ray per rung and lights up (fills) at the top of the ladder, inked on the
//! heat scale (`effort::tint`). The swarm modes are a connected cluster. Each
//! mark is a hand-written 24x24 stroke SVG in `currentColor`, so the element's
//! text color is its ink and no font decides how a rung looks.

use gpui::prelude::FluentBuilder;
use gpui::{AnyElement, Rgba, svg};
use gpui::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};

use crate::theme::{Palette, Theme};

/// What a level draws as.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Glyph {
    /// Reasoning off: an outline bulb crossed by a slash.
    Off,
    /// A bulb with `rays` rays above it; `lit` fills the glass.
    Bulb { rays: u8, lit: bool },
    /// Orchestration modes: a cluster of connected nodes.
    Swarm { deep: bool },
}

/// The glyph for a level, or `None` for a value that names no known rung, so
/// an unknown level keeps its word rather than borrowing a mark.
pub(crate) fn glyph(effort: &str) -> Option<Glyph> {
    Some(match effort.trim().to_ascii_lowercase().as_str() {
        "none" => Glyph::Off,
        "minimal" => Glyph::Bulb {
            rays: 0,
            lit: false,
        },
        "low" => Glyph::Bulb {
            rays: 1,
            lit: false,
        },
        "medium" => Glyph::Bulb {
            rays: 2,
            lit: false,
        },
        "high" => Glyph::Bulb {
            rays: 3,
            lit: false,
        },
        "xhigh" => Glyph::Bulb { rays: 3, lit: true },
        "max" => Glyph::Bulb { rays: 5, lit: true },
        "swarm" => Glyph::Swarm { deep: false },
        "swarm-deep" => Glyph::Swarm { deep: true },
        _ => return None,
    })
}

// Shared SVG pieces. Macros, not consts, so `concat!` sees literals.
//
// The glass is a radius-5 arc centered at (12, 11.3) on a short neck, with two
// base lines under it. Rays sit on a radius-6.8..9.7 ring around the same center:
// up, up-left, up-right, left and right.
macro_rules! open {
    () => {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#
    };
}
macro_rules! close {
    () => {
        "</g></svg>"
    };
}
macro_rules! glass {
    ($fill:literal) => {
        concat!(
            r#"<path fill=""#,
            $fill,
            r#"" d="M9.5 18.5v-1.6c0-.8-.4-1.4-1-2A5 5 0 1 1 15.5 14.9c-.6.6-1 1.2-1 2v1.6"/>"#,
            r#"<path d="M9.5 18.5h5M10.5 21.5h3"/>"#
        )
    };
}
macro_rules! ray_up {
    () => {
        r#"<path d="M12 4.2V1.6"/>"#
    };
}
macro_rules! rays_diagonal {
    () => {
        r#"<path d="M7.2 6.5 5.3 4.6M16.8 6.5 18.7 4.6"/>"#
    };
}
macro_rules! rays_side {
    () => {
        r#"<path d="M4.8 11.3H2.5M19.2 11.3h2.3"/>"#
    };
}
macro_rules! swarm {
    ($extra:literal) => {
        concat!(
            open!(),
            r#"<path stroke-width="1.6" d="M12 5.5 5.5 17.5h13z"/>"#,
            r#"<g fill="currentColor" stroke="none"><circle cx="12" cy="5.5" r="2.8"/><circle cx="5.5" cy="17.5" r="2.8"/><circle cx="18.5" cy="17.5" r="2.8"/>"#,
            $extra,
            "</g>",
            close!()
        )
    };
}

const OFF: &[u8] = concat!(
    open!(),
    glass!("none"),
    r#"<path d="M4.5 3.5 19.5 20.5"/>"#,
    close!()
)
.as_bytes();
const BULB_0: &[u8] = concat!(open!(), glass!("none"), close!()).as_bytes();
const BULB_1: &[u8] = concat!(open!(), glass!("none"), ray_up!(), close!()).as_bytes();
const BULB_2: &[u8] = concat!(open!(), glass!("none"), rays_diagonal!(), close!()).as_bytes();
const BULB_3: &[u8] = concat!(
    open!(),
    glass!("none"),
    ray_up!(),
    rays_diagonal!(),
    close!()
)
.as_bytes();
const LIT_3: &[u8] = concat!(
    open!(),
    glass!("currentColor"),
    ray_up!(),
    rays_diagonal!(),
    close!()
)
.as_bytes();
const LIT_5: &[u8] = concat!(
    open!(),
    glass!("currentColor"),
    ray_up!(),
    rays_diagonal!(),
    rays_side!(),
    close!()
)
.as_bytes();
const SWARM: &[u8] = swarm!("").as_bytes();
const SWARM_DEEP: &[u8] = swarm!(r#"<circle cx="12" cy="13.5" r="1.9"/>"#).as_bytes();

impl Glyph {
    /// The 24x24 `currentColor` SVG for this glyph.
    pub(crate) fn svg(self) -> &'static [u8] {
        match self {
            Self::Off => OFF,
            Self::Bulb { lit: false, rays } => match rays {
                0 => BULB_0,
                1 => BULB_1,
                2 => BULB_2,
                _ => BULB_3,
            },
            Self::Bulb { lit: true, rays } if rays <= 3 => LIT_3,
            Self::Bulb { lit: true, .. } => LIT_5,
            Self::Swarm { deep: false } => SWARM,
            Self::Swarm { deep: true } => SWARM_DEEP,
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
            .child(svg().data(data).size_full().text_color(ink))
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

    /// Every rung is a bulb whose rays never shrink as the level climbs, the
    /// top rungs light up, and off and the swarm modes get their own marks.
    #[test]
    fn every_level_is_a_bulb_that_brightens_with_the_rung() {
        let rungs = ["minimal", "low", "medium", "high", "xhigh", "max"];
        let bulbs: Vec<(u8, bool)> = rungs
            .iter()
            .map(|level| match glyph(level) {
                Some(Glyph::Bulb { rays, lit }) => (rays, lit),
                other => panic!("{level} draws {other:?}"),
            })
            .collect();
        assert!(
            bulbs.windows(2).all(|pair| pair[0] < pair[1]),
            "each rung adds a ray or lights the glass: {bulbs:?}"
        );
        assert_eq!(bulbs[0], (0, false), "minimal is a dark bulb, no rays");
        assert_eq!(bulbs[1].0, 1);
        assert_eq!(bulbs[2].0, 2);
        assert_eq!(bulbs[3], (3, false));
        assert!(bulbs[4].1 && bulbs[5].1, "xhigh and max are lit");
        assert_eq!(glyph("none"), Some(Glyph::Off));
        assert_eq!(glyph(" Max "), Some(Glyph::Bulb { rays: 5, lit: true }));
        assert_eq!(glyph("swarm"), Some(Glyph::Swarm { deep: false }));
        assert_eq!(glyph("swarm-deep"), Some(Glyph::Swarm { deep: true }));
        assert_eq!(glyph("future"), None);
    }

    /// Each level has its own well-formed 24x24 `currentColor` SVG.
    #[test]
    fn every_level_has_a_distinct_current_color_svg() {
        let marks: Vec<&[u8]> = LEVELS.iter().filter_map(|l| svg_data(l)).collect();
        assert_eq!(marks.len(), LEVELS.len());
        for (index, mark) in marks.iter().enumerate() {
            let text = std::str::from_utf8(mark).unwrap();
            assert!(
                text.starts_with("<svg ") && text.ends_with("</svg>"),
                "{text}"
            );
            assert!(text.contains(r#"viewBox="0 0 24 24""#));
            assert!(text.contains("currentColor"));
            assert!(
                marks[..index].iter().all(|other| other != mark),
                "{} repeats an earlier mark",
                LEVELS[index]
            );
        }
        assert!(svg_data("future").is_none());
    }

    #[test]
    fn swarm_modes_are_inked_apart_from_the_faint_bottom_rung() {
        let theme = Theme::global();
        assert_eq!(ink("swarm", theme), theme.ACCENT);
        assert_eq!(ink("high", theme), crate::effort::tint("high", theme));
    }
}
