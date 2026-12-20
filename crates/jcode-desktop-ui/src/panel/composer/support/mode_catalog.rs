use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{AnyElement, Rgba, Svg, div, prelude::*, px, svg};
use jcode_base::skill::SkillSource;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ModeMetadata {
    pub icon: Option<String>,
    pub mode: Option<bool>,
    pub source: Option<SkillSource>,
    pub package: Option<String>,
    pub phase: Option<(String, Option<String>)>,
    pub path: Option<PathBuf>,
}

impl ModeMetadata {
    pub(crate) fn mode_phase(&self, mode: &str, ink: gpui::Rgba) -> Option<AnyElement> {
        let (label, icon) = self.phase.as_ref()?;
        let mark = state_mark(icon.as_deref()).map(|mark| match mark {
            StateMark::Glyph(glyph) => div()
                .debug_selector(move || format!("panel-mode-state-glyph-{}", glyph.name()))
                .flex_none()
                .flex()
                .child(glyph.render(13., ink))
                .into_any_element(),
            StateMark::Text(text) => div()
                .debug_selector(|| "panel-mode-state-text".into())
                .flex_none()
                .child(text)
                .into_any_element(),
        });
        let mode = mode.to_owned();
        Some(
            div()
                .debug_selector(move || format!("panel-mode-state-{mode}"))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(3.))
                .children(mark)
                .child(
                    div()
                        .debug_selector(|| "panel-mode-state-label".into())
                        .min_w_0()
                        .truncate()
                        .child(label.clone()),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn origin(&self) -> &str {
        self.package.as_deref().unwrap_or(match self.source {
            Some(SkillSource::Project) => "Project",
            Some(SkillSource::Bundled) => "Bundled",
            Some(SkillSource::User) => "User",
            None => "Skill",
        })
    }
}

pub(crate) type ModeCatalog = HashMap<String, ModeMetadata>;

/// Skill names with their descriptions, and the mode metadata the `+` menu
/// shows, from `/skills` listing entries a runtime reports.
pub(crate) fn skill_listing(entries: &[serde_json::Value]) -> (Vec<(String, String)>, ModeCatalog) {
    let mut skills = Vec::with_capacity(entries.len());
    let mut catalog = ModeCatalog::with_capacity(entries.len());
    for skill in entries {
        let Some(name) = skill["name"].as_str() else {
            continue;
        };
        let description = skill["description"].as_str().unwrap_or("");
        skills.push((name.to_owned(), description.to_owned()));
        catalog.insert(
            name.to_owned(),
            ModeMetadata {
                mode: skill["mode"].as_bool(),
                icon: skill["icon"].as_str().map(str::to_owned),
                package: skill["package"].as_str().map(str::to_owned),
                phase: None,
                path: skill["path"].as_str().map(Into::into),
                source: serde_json::from_value(skill["source"].clone()).ok(),
            },
        );
    }
    (skills, catalog)
}

pub(crate) fn is_mode(name: &str, metadata: Option<&ModeMetadata>) -> bool {
    metadata
        .and_then(|item| item.mode)
        .unwrap_or_else(|| jcode_base::skill::name_implies_mode(name))
}

macro_rules! mode_icons {
    ($($variant:ident => $name:literal, $path:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum ModeIcon { $($variant,)* }

        impl ModeIcon {
            fn named(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub(crate) fn name(self) -> &'static str {
                match self { $(Self::$variant => $name,)* }
            }

            /// The icon's own colour in a picker row, from the active palette.
            pub(crate) fn tint(self, theme: &crate::theme::Palette) -> Rgba {
                match self {
                    Self::Selfdev => theme.CODE_FUNCTION,
                    Self::Swarm => theme.CODE_KEYWORD,
                    Self::Crown | Self::Plan => theme.WARN,
                    Self::Moon => theme.CODE_TYPE,
                    Self::Trash | Self::Bug => theme.ERROR,
                    Self::Todo | Self::Check | Self::Help => theme.OK,
                    Self::Pencil | Self::Layers => theme.CODE_STRING,
                    Self::Cloud | Self::Monitor | Self::Zap => theme.CODE_FUNCTION,
                    Self::Search | Self::Document | Self::Book | Self::Compass => theme.CODE_CONSTANT,
                    Self::Multitask => theme.CODE_CONTROL,
                    Self::Flask => theme.CODE_TYPE,
                    Self::Bulb => theme.CODE_NUMBER,
                    Self::Sparkles => theme.CODE_KEYWORD,
                    Self::Terminal
                    | Self::Star
                    | Self::Generic
                    | Self::Paperclip
                    | Self::Plug
                    | Self::ChevronRight
                    | Self::ChevronLeft => theme.TEXT_DIM,
                }
            }

            pub(crate) fn render(self, size: f32, ink: Rgba) -> Svg {
                let data = match self {
                    $(Self::$variant => include_bytes!(concat!("../../../../../../assets/icons/", $path)).as_slice(),)*
                };
                svg().data(data).size(px(size)).flex_none().text_color(ink)
            }
        }
    };
}

mode_icons! {
    Generic => "generic", "tools/generic.svg";
    Selfdev => "selfdev", "tools/selfdev.svg";
    Swarm => "swarm", "swarm.svg";
    Crown => "crown", "crown.svg";
    Moon => "moon", "moon.svg";
    Trash => "trash", "trash.svg";
    Todo => "todo", "tools/todo.svg";
    Pencil => "pencil", "pencil.svg";
    Cloud => "cloud", "cloud.svg";
    Search => "search", "tools/session_search.svg";
    Document => "document", "tools/read.svg";
    Book => "book", "tools/jcode_docs.svg";
    Terminal => "terminal", "tools/bash.svg";
    Monitor => "monitor", "computer.svg";
    Star => "star", "tools/skill_manage.svg";
    Check => "check", "swarm/check.svg";
    Plan => "plan", "modes/plan.svg";
    Bug => "bug", "modes/bug.svg";
    Multitask => "multitask", "modes/multitask.svg";
    Help => "help", "modes/help.svg";
    Paperclip => "paperclip", "modes/paperclip.svg";
    Plug => "plug", "plug.svg";
    Zap => "zap", "modes/zap.svg";
    Compass => "compass", "modes/compass.svg";
    Layers => "layers", "modes/layers.svg";
    Flask => "flask", "modes/flask.svg";
    Bulb => "bulb", "modes/bulb.svg";
    Sparkles => "sparkles", "modes/sparkles.svg";
    ChevronRight => "chevron-right", "modes/chevron-right.svg";
    ChevronLeft => "chevron-left", "modes/chevron-left.svg";
}

/// Glyphs a mode with no known meaning is spread over. Each carries its own
/// colour, so a name always lands on the same icon and the same hue.
const SPREAD: [ModeIcon; 6] = [
    ModeIcon::Sparkles,
    ModeIcon::Zap,
    ModeIcon::Compass,
    ModeIcon::Layers,
    ModeIcon::Flask,
    ModeIcon::Bulb,
];

/// FNV-1a: stable across runs and releases, unlike `DefaultHasher`.
fn stable_hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(crate) fn icon(name: &str, metadata: Option<&ModeMetadata>) -> ModeIcon {
    use ModeIcon::*;
    if let Some(override_name) = metadata.and_then(|item| item.icon.as_deref()) {
        return ModeIcon::named(override_name.trim()).unwrap_or(Generic);
    }
    match name {
        "selfdev" => Selfdev,
        "swarm" => Swarm,
        "poteto-mode" => Crown,
        "off" => Trash,
        _ => name
            .split('-')
            .find_map(|word| match word {
                "plan" | "planning" | "planner" => Some(Plan),
                "debug" | "bug" | "bugfix" => Some(Bug),
                "multitask" | "parallel" | "orchestrate" | "orchestrator" => Some(Multitask),
                "ask" | "question" | "questions" | "qa" => Some(Help),
                "quiet" | "brief" | "silent" => Some(Moon),
                "test" | "tdd" | "verify" | "verification" | "audit" => Some(Todo),
                "write" | "writing" | "doc" | "docs" | "transcript" => Some(Pencil),
                "deploy" | "sync" | "migrate" => Some(Cloud),
                "search" | "research" | "diagnose" => Some(Search),
                _ => None,
            })
            .unwrap_or_else(|| SPREAD[(stable_hash(name) % SPREAD.len() as u64) as usize]),
    }
}

/// How a pinned mode's state icon draws. The daemon sends a free string: a
/// bundled icon name draws that glyph, anything else (often an emoji) draws
/// as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StateMark {
    Glyph(ModeIcon),
    Text(String),
}

pub(crate) fn state_mark(icon: Option<&str>) -> Option<StateMark> {
    let icon = icon.map(str::trim).filter(|icon| !icon.is_empty())?;
    Some(match ModeIcon::named(icon) {
        Some(glyph) => StateMark::Glyph(glyph),
        None => StateMark::Text(icon.to_owned()),
    })
}

pub(crate) fn pinned_names(data: &serde_json::Value, legacy_key: &str) -> Vec<String> {
    if let Some(pinned) = data["pinned_skills"].as_array() {
        return pinned
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
    }
    data[legacy_key]
        .as_str()
        .map(str::to_owned)
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_icon_metadata_resolves_to_bundled_assets_never_to_text() {
        assert_eq!(icon("poteto-mode", None).name(), "crown");
        assert_ne!(icon("custom-mode", None).name(), "generic");
        for (raw, expected) in [
            (" crown ", "crown"),
            ("terminal", "terminal"),
            ("crown text", "generic"),
            ("✎", "generic"),
            ("../crown.svg", "generic"),
            ("", "generic"),
        ] {
            let metadata = ModeMetadata {
                icon: Some(raw.into()),
                ..ModeMetadata::default()
            };
            assert_eq!(
                icon("poteto-mode", Some(&metadata)).name(),
                expected,
                "{raw}"
            );
        }
    }

    #[test]
    fn a_state_icon_draws_a_bundled_glyph_or_its_own_text() {
        let glyph = |icon| match state_mark(Some(icon)) {
            Some(StateMark::Glyph(glyph)) => Some(glyph.name()),
            _ => None,
        };
        assert_eq!(glyph("check"), Some("check"));
        assert_eq!(glyph(" plan "), Some("plan"));
        assert_eq!(state_mark(Some("🔨")), Some(StateMark::Text("🔨".into())));
        assert_eq!(
            state_mark(Some("../crown.svg")),
            Some(StateMark::Text("../crown.svg".into()))
        );
        assert_eq!(state_mark(Some("  ")), None);
        assert_eq!(state_mark(None), None);
    }

    #[test]
    fn well_known_modes_get_their_own_glyph_and_colour() {
        let theme = crate::theme::Theme::global();
        let looks: Vec<_> = [
            "plan",
            "debug",
            "multitask",
            "ask",
            "selfdev",
            "swarm",
            "quiet",
            "poteto-mode",
        ]
        .into_iter()
        .map(|name| {
            let icon = icon(name, None);
            (icon.name(), icon.tint(theme))
        })
        .collect();
        let names: Vec<_> = looks.iter().map(|look| look.0).collect();
        assert_eq!(
            names,
            [
                "plan",
                "bug",
                "multitask",
                "help",
                "selfdev",
                "swarm",
                "moon",
                "crown"
            ]
        );
        for (index, look) in looks.iter().enumerate() {
            assert!(
                looks[index + 1..].iter().all(|other| other.0 != look.0),
                "{} shares its glyph",
                look.0
            );
        }
        // The four modes the picker leads with must also read apart by colour.
        for pair in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)] {
            assert_ne!(looks[pair.0].1, looks[pair.1].1, "{pair:?}");
        }
    }

    #[test]
    fn unknown_modes_spread_over_glyphs_and_never_change() {
        let names = [
            "alpha",
            "beta-flow",
            "gamma-ray",
            "delta",
            "epsilon-run",
            "zeta",
            "eta-pass",
            "theta",
        ];
        let first: Vec<_> = names.iter().map(|name| icon(name, None).name()).collect();
        let again: Vec<_> = names
            .iter()
            .map(|name| icon(&name.to_uppercase(), None).name())
            .collect();
        assert_eq!(first, again, "case does not move a mode to another icon");
        let mut distinct = first.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(distinct.len() >= 3, "all fell on {distinct:?}");
        assert!(first.iter().all(|name| *name != "generic"));
    }
}
