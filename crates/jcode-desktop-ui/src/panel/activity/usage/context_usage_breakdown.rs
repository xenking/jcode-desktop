use super::*;
use crate::components::styles::Radius;
use jcode_sdk::api::{
    ContextBreakdown, ContextBreakdownKind, ContextMeter, ContextMeterState,
    ContextOccupancySource, ConversationPart,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Branch {
    Category(ContextBreakdownKind),
    ConversationPart(ConversationPart),
}

pub(super) struct Node<'a> {
    label: &'a str,
    tokens: Option<u64>,
    color: gpui::Rgba,
    branch: Option<Branch>,
    children: Vec<Node<'a>>,
}

impl<'a> Node<'a> {
    pub fn leaf(label: &'a str, tokens: Option<u64>, color: gpui::Rgba) -> Self {
        Self {
            label,
            tokens,
            color,
            branch: None,
            children: Vec::new(),
        }
    }

    fn with_children(mut self, branch: Branch, mut children: Vec<Self>) -> Self {
        if !children.is_empty() {
            let remainder = self
                .bar_weight()
                .saturating_sub(Self::children_weight(&children));
            if remainder > 0 {
                children.push(Self::leaf(
                    "Other",
                    Some(remainder),
                    shade(self.color, children.len(), children.len() + 1),
                ));
            }
        }
        self.branch = Some(branch);
        self.children = children;
        self
    }

    pub fn bar_weight(&self) -> u64 {
        self.tokens.unwrap_or(0)
    }

    fn children_weight(children: &[Self]) -> u64 {
        children
            .iter()
            .map(Self::bar_weight)
            .fold(0, u64::saturating_add)
    }

    fn expandable(&self) -> Option<Branch> {
        self.branch.filter(|_| !self.children.is_empty())
    }

    fn is_expanded(&self, expanded: &[Branch]) -> bool {
        self.expandable()
            .is_some_and(|branch| expanded.contains(&branch))
    }

    pub fn push_segments(&self, extent: f64, expanded: &[Branch], out: &mut Vec<Segment<'a>>) {
        if self.is_expanded(expanded) {
            let scale = self.bar_weight().max(Self::children_weight(&self.children));
            if scale == 0 {
                return;
            }
            for child in &self.children {
                let fraction = child.tokens.unwrap_or(0) as f64 / scale as f64;
                child.push_segments(extent * fraction, expanded, out);
            }
        } else {
            self.push_segment(extent, out);
        }
    }

    fn push_segment(&self, fraction: f64, out: &mut Vec<Segment<'a>>) {
        if fraction > 0.0 {
            out.push(Segment {
                label: self.label,
                color: self.color,
                fraction: fraction as f32,
            });
        }
    }

    /// Appends this node's legend row, then its children when expanded.
    pub fn push_rows(
        &self,
        depth: usize,
        opened: &[Branch],
        out: &mut Vec<gpui::AnyElement>,
        decorate: &mut impl FnMut(gpui::Div, Branch, &str, bool) -> gpui::AnyElement,
    ) {
        let theme = Theme::global();
        let label = self.label.to_owned();
        let count = self
            .tokens
            .map_or_else(|| "—".into(), format_context_tokens);
        let row_selector = format!("context-usage-row-{label}");
        let count_selector = format!("context-usage-count-{label}-{count}");
        let expanded = self.is_expanded(opened);
        let row = div()
            .debug_selector(move || row_selector.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(ROW_HEIGHT))
            .pl(px(8. + 14. * depth as f32))
            .pr(px(8.))
            .rounded(Radius::SM)
            .text_color(if depth > 0 {
                theme.composer_secondary()
            } else {
                theme.TEXT
            })
            .child(
                div()
                    .flex_none()
                    .size(px(10.))
                    .rounded(px(3.))
                    .bg(self.color),
            )
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .child(label.clone()),
            )
            .children(self.expandable().map(|_| {
                div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(theme.TEXT_DIM)
                    .child(if expanded { "▾" } else { "▸" })
            }))
            .child(div().flex_1().min_w(px(8.)))
            .child(
                div()
                    .debug_selector(move || count_selector.clone())
                    .flex_none()
                    .font_family(theme.FONT_MONO)
                    .text_color(theme.TEXT_DIM)
                    .child(count),
            );
        out.push(match self.expandable() {
            Some(branch) => decorate(row, branch, &label, expanded),
            None => row.into_any_element(),
        });
        if expanded {
            for child in &self.children {
                child.push_rows(depth + 1, opened, out, decorate);
            }
        }
    }
}

/// Height of one breakdown row.
const ROW_HEIGHT: f32 = 24.;

pub(super) struct Segment<'a> {
    pub label: &'a str,
    pub color: gpui::Rgba,
    pub fraction: f32,
}

impl Segment<'_> {
    /// A flat rectangle. `first` rounds the track's leading edge, which the
    /// track itself cannot clip.
    pub fn render(self, first: bool) -> gpui::Div {
        let label = self.label.to_owned();
        div()
            .flex_none()
            .w(relative(self.fraction))
            .min_w(px(MIN_SEGMENT_WIDTH + SEGMENT_GAP))
            .h_full()
            .pr(px(SEGMENT_GAP))
            .child(
                div()
                    .debug_selector(move || format!("context-usage-segment-{label}"))
                    .size_full()
                    .when(first, |segment| segment.rounded_l(px(TRACK_RADIUS)))
                    .bg(self.color),
            )
    }
}

/// Narrowest a used segment is drawn, so a sliver stays visible.
const MIN_SEGMENT_WIDTH: f32 = 3.;
/// Gap between neighbouring used segments.
const SEGMENT_GAP: f32 = 2.;
/// Corner radius of the track (half its 6px height).
pub(super) const TRACK_RADIUS: f32 = 3.;

/// Auto-compaction limit chosen by dragging the handle on the bar.
pub(super) mod threshold {
    /// The handle never goes below this share of the context window.
    const MIN_SHARE: f64 = 0.10;
    /// The handle never goes above this share of the context window.
    const MAX_SHARE: f64 = 0.95;

    /// Granularity the limit snaps to.
    pub fn step(window: u64) -> u64 {
        match window {
            100_000.. => 10_000,
            10_000.. => 1_000,
            _ => 100,
        }
    }

    /// The limit for a handle at `share` (0 to 1) of `window`, snapped to the
    /// step and kept inside 10%-95% of the window.
    pub fn from_share(share: f64, window: u64) -> u64 {
        let step = step(window);
        let snapped = ((share.clamp(0., 1.) * window as f64 / step as f64).round() as u64) * step;
        let low = ((window as f64 * MIN_SHARE / step as f64).ceil() as u64).max(1) * step;
        let high = (window as f64 * MAX_SHARE / step as f64).floor() as u64 * step;
        snapped.clamp(low, high.max(low))
    }

    /// The limit for a pointer at `x` over a track spanning `left`..`left + width`.
    pub fn from_pointer(x: f32, left: f32, width: f32, window: u64) -> u64 {
        let share = if width > 0. {
            f64::from((x - left) / width)
        } else {
            0.
        };
        from_share(share, window)
    }

    /// `limit` as a share of `window`, for placing the handle.
    pub fn share(limit: u64, window: u64) -> f32 {
        (limit as f64 / window.max(1) as f64).clamp(0., 1.) as f32
    }
}

pub(super) fn categories(snapshot: Option<&ContextBreakdown>) -> Vec<Node<'_>> {
    let Some(snapshot) = snapshot else {
        return Vec::new();
    };
    snapshot
        .categories
        .iter()
        .filter_map(|bucket| {
            use ContextBreakdownKind::*;
            let (label, swatch) = match bucket.kind {
                SystemPrompt => ("System prompt", 0x9ca3af),
                BuiltinTools => ("Tool definitions", 0x9d70f7),
                SkillsModes => ("Skills & modes", 0xf3b33e),
                DynamicTools => ("MCP & dynamic tools", 0xe955aa),
                Agents => ("Subagent definitions", 0x4d9bf5),
                Conversation => ("Conversation", 0xf56d62),
                Snapcompact if !bucket.tokens.is_some_and(|tokens| tokens > 0) => return None,
                Snapcompact => ("Snapcompact checkpoint", 0x50bd89),
                Unattributed => ("Unattributed", 0x878078),
            };
            let color = gpui::rgb(swatch);
            let node = Node::leaf(label, bucket.tokens, color);
            if bucket.kind != Conversation {
                return Some(node);
            }
            let Some(conversation) = &snapshot.conversation else {
                return Some(node);
            };
            let children = conversation
                .parts
                .iter()
                .enumerate()
                .map(|(index, part)| {
                    let color = shade(color, index, conversation.parts.len());
                    let tools = part
                        .tools
                        .iter()
                        .enumerate()
                        .map(|(index, tool)| {
                            Node::leaf(
                                &tool.name,
                                Some(tool.tokens),
                                shade(color, index, part.tools.len()),
                            )
                        })
                        .collect();
                    Node::leaf(conversation_part_label(part.kind), Some(part.tokens), color)
                        .with_children(Branch::ConversationPart(part.kind), tools)
                })
                .collect();
            Some(node.with_children(Branch::Category(Conversation), children))
        })
        .collect()
}

pub(super) fn fixture() -> ContextBreakdown {
    use jcode_sdk::api::{
        ContextBreakdownCategory, ContextConversationBreakdown, ContextConversationPart,
        ContextConversationTool,
    };

    let totals = [
        (ContextBreakdownKind::SystemPrompt, 14_000),
        (ContextBreakdownKind::BuiltinTools, 31_000),
        (ContextBreakdownKind::SkillsModes, 19_000),
        (ContextBreakdownKind::DynamicTools, 21_000),
        (ContextBreakdownKind::Agents, 11_000),
        (ContextBreakdownKind::Conversation, 206_000),
        (ContextBreakdownKind::Snapcompact, 15_000),
    ];
    let parts = [
        (ConversationPart::ToolResults, 101_000),
        (ConversationPart::Reasoning, 37_000),
        (ConversationPart::ToolCalls, 28_000),
        (ConversationPart::AssistantText, 24_000),
        (ConversationPart::UserMessages, 16_000),
    ];

    ContextBreakdown {
        session_id: None,
        model: None,
        total_tokens: Some(347_900),
        limit_tokens: Some(400_000),
        estimated: true,
        categories: totals
            .into_iter()
            .map(|(kind, tokens)| ContextBreakdownCategory {
                kind,
                tokens: Some(tokens),
            })
            .collect(),
        meter: Some(ContextMeter {
            state: ContextMeterState::Saved,
            occupied_tokens: Some(347_900),
            compaction_threshold_tokens: Some(400_000),
            source: ContextOccupancySource::LocalEstimate,
            ..Default::default()
        }),
        residual_tokens: Some(30_900),
        action_forecast: None,
        conversation: Some(ContextConversationBreakdown {
            total_tokens: Some(206_000),
            parts: parts
                .into_iter()
                .map(|(kind, tokens)| ContextConversationPart {
                    kind,
                    tokens,
                    tools: if kind == ConversationPart::ToolResults {
                        [("bash", 46_000), ("bg", 25_000), ("swarm", 18_000)]
                            .into_iter()
                            .map(|(name, tokens)| ContextConversationTool {
                                name: name.into(),
                                tokens,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    },
                })
                .collect(),
        }),
    }
}

fn shade(color: gpui::Rgba, index: usize, total: usize) -> gpui::Rgba {
    let offset = (index + 1) as f32 / (total + 1) as f32;
    let (toward, amount) = if offset < 0.5 {
        (0., (0.5 - offset) * 0.94)
    } else {
        (1., (offset - 0.5) * 1.12)
    };
    let mix = |component| component + (toward - component) * amount;
    gpui::Rgba {
        r: mix(color.r),
        g: mix(color.g),
        b: mix(color.b),
        a: color.a,
    }
}

/// Formats `tokens` as a share of `total`, keeping tiny shares visible.
pub(super) fn percent_of(tokens: u64, total: u64) -> String {
    let percent = 100. * tokens as f64 / total as f64;
    if tokens == 0 {
        "0%".into()
    } else if percent < 0.1 {
        "<0.1%".into()
    } else {
        format!("{percent:.1}%")
    }
}

fn conversation_part_label(kind: ConversationPart) -> &'static str {
    match kind {
        ConversationPart::ToolResults => "Tool results",
        ConversationPart::Reasoning => "Reasoning",
        ConversationPart::ToolCalls => "Tool calls",
        ConversationPart::AssistantText => "Assistant text",
        ConversationPart::UserMessages => "User messages",
        ConversationPart::Reminders => "Injected reminders",
        ConversationPart::Images => "Images",
        ConversationPart::ProviderNative => "Provider-side items",
    }
}

#[cfg(test)]
mod tests {
    use super::threshold::*;

    #[test]
    fn pointer_maps_to_a_snapped_limit() {
        // Half way over a 1M window is 500k.
        assert_eq!(from_pointer(250., 50., 400., 1_000_000), 500_000);
        // 33.3% snaps to the nearest 10k.
        assert_eq!(from_pointer(133.4, 0., 400., 1_000_000), 330_000);
        assert_eq!(from_pointer(133.9, 0., 400., 1_000_000), 330_000);
    }

    #[test]
    fn limit_is_clamped_to_ten_through_ninety_five_percent() {
        assert_eq!(from_pointer(-40., 0., 400., 1_000_000), 100_000);
        assert_eq!(from_pointer(10., 0., 400., 1_000_000), 100_000);
        assert_eq!(from_pointer(900., 0., 400., 1_000_000), 950_000);
        assert_eq!(from_pointer(399., 0., 400., 983_000), 930_000);
        assert_eq!(from_pointer(0., 0., 400., 983_000), 100_000);
    }

    #[test]
    fn small_windows_use_finer_steps() {
        assert_eq!(step(200_000), 10_000);
        assert_eq!(step(65_000), 1_000);
        assert_eq!(from_share(0.5, 65_000), 33_000);
        assert_eq!(step(4_000), 100);
    }

    #[test]
    fn degenerate_track_does_not_panic() {
        assert_eq!(from_pointer(5., 0., 0., 200_000), 20_000);
        assert_eq!(from_share(f64::NAN.max(0.), 0), 100);
    }

    #[test]
    fn handle_share_is_bounded() {
        assert_eq!(share(500_000, 1_000_000), 0.5);
        assert_eq!(share(2, 1), 1.);
        assert_eq!(share(1, 0), 1.);
    }
}
