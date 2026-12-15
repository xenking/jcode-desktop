use crate::theme::Palette;
use gpui::Rgba;

#[derive(Clone, Copy)]
enum Ink {
    Faint,
    Dim,
    Accent,
    Fixed(u32),
}

struct Level {
    key: &'static str,
    label: &'static str,
    mark: &'static [u8],
    ink: Ink,
    help: Option<&'static str>,
}

macro_rules! level {
    ($key:literal, $label:literal, $ink:expr, $help:expr) => {
        Level {
            key: $key,
            label: $label,
            mark: include_bytes!(concat!("icons/effort-", $key, ".svg")),
            ink: $ink,
            help: $help,
        }
    };
}

use Ink::*;

const LEVELS: &[Level] = &[
    level!("none", "None", Faint, None),
    level!("minimal", "Minimal", Dim, None),
    level!("low", "Low", Fixed(0x6f9ed6), None),
    level!("medium", "Medium", Fixed(0x4fb3a0), None),
    level!("high", "High", Fixed(0xe0a458), None),
    level!("xhigh", "xHigh", Fixed(0xe8734a), None),
    level!("max", "Max", Fixed(0xe0453f), None),
    level!(
        "persistent",
        "Persistent",
        Fixed(0xbd92f5),
        Some("Keeps working toward the goal within a turn deadline. Can fall back to Max.")
    ),
    level!(
        "swarm",
        "Swarm",
        Accent,
        Some(
            "Root thinks at low effort and every prompt asks it to fan work out to parallel workers"
        )
    ),
    level!("swarm-deep", "Swarm Deep", Accent, None),
];

fn level(effort: &str) -> Option<&'static Level> {
    let effort = effort.trim();
    LEVELS
        .iter()
        .find(|level| level.key.eq_ignore_ascii_case(effort))
}

pub(crate) fn label(effort: &str) -> &str {
    level(effort).map_or(effort, |level| level.label)
}

pub(crate) fn spoken(effort: &str) -> String {
    label(effort.trim()).to_owned()
}

pub(crate) fn help(effort: &str) -> Option<&'static str> {
    level(effort).and_then(|level| level.help)
}

pub(crate) fn tooltip(effort: &str) -> String {
    let label = label(effort.trim());
    match help(effort) {
        Some(help) => format!("Reasoning effort: {label}\n{help}"),
        None => format!("Reasoning effort: {label}"),
    }
}

pub(crate) fn svg_data(effort: &str) -> Option<&'static [u8]> {
    level(effort).map(|level| level.mark)
}

pub(crate) fn ink(effort: &str, theme: &Palette) -> Rgba {
    match level(effort).map_or(Faint, |level| level.ink) {
        Faint => theme.TEXT_FAINT,
        Dim => theme.TEXT_DIM,
        Accent => theme.ACCENT,
        Fixed(hex) => gpui::rgb(hex),
    }
}
