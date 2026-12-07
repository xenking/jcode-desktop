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
    /// A dim line under this row that is not a share of the bar.
    note: Option<String>,
}

impl<'a> Node<'a> {
    pub fn leaf(label: &'a str, tokens: Option<u64>, color: gpui::Rgba) -> Self {
        Self {
            label,
            tokens,
            color,
            branch: None,
            children: Vec::new(),
            note: None,
        }
    }

    fn with_note(mut self, note: Option<String>) -> Self {
        self.note = note;
        self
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
        if let Some(note) = &self.note {
            let selector = format!("context-usage-note-{}", self.label);
            out.push(
                div()
                    .debug_selector(move || selector.clone())
                    .pl(px(8. + 14. * depth as f32 + 18.))
                    .pr(px(8.))
                    .pb_1()
                    .text_size(px(11.))
                    .text_color(theme.TEXT_FAINT)
                    .child(note.clone())
                    .into_any_element(),
            );
        }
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
            let node = if bucket.kind == DynamicTools {
                node.with_note(on_demand_note(snapshot, bucket.tokens))
            } else {
                node
            };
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

/// What is waiting outside the request. A zero in the MCP row means nothing
/// loaded, which says nothing about what the session can still reach, so say
/// that separately and never fold it into the bar.
pub(super) fn on_demand_note(
    snapshot: &ContextBreakdown,
    in_request: Option<u64>,
) -> Option<String> {
    let Some(waiting) = snapshot.on_demand_tools else {
        // Only a zero is ambiguous. Without a count there is nothing to explain.
        return in_request
            .is_some_and(|tokens| tokens == 0)
            .then(|| "On-demand tools: not reported by this session.".into());
    };
    let plural = |count: u32, noun: &str| {
        format!("{count} {noun} tool{}", if count == 1 { "" } else { "s" })
    };
    let names = match (waiting.mcp_tools, waiting.other_tools) {
        (0, 0) => return None,
        (mcp, 0) => plural(mcp, "MCP"),
        (0, other) => plural(other, "other"),
        (mcp, other) => format!("{} and {}", plural(mcp, "MCP"), plural(other, "other")),
    };
    Some(format!(
        "On demand, not in the request: {names}. About {} if all were loaded.",
        format_context_tokens(waiting.estimated_tokens)
    ))
}

/// The owner's report: 98 deferred MCP tools, provider-reported occupancy
/// below the sum of the local estimates, and a Conversation row larger than
/// the reported total.
pub(super) fn mcp_on_demand_fixture() -> ContextBreakdown {
    use jcode_sdk::api::{
        ContextBreakdownCategory, ContextConversationBreakdown, ContextConversationPart,
        ContextConversationTool, ContextOnDemandTools,
    };

    let totals = [
        (ContextBreakdownKind::SystemPrompt, 1_600),
        (ContextBreakdownKind::BuiltinTools, 9_700),
        (ContextBreakdownKind::SkillsModes, 10_000),
        (ContextBreakdownKind::DynamicTools, 0),
        (ContextBreakdownKind::Agents, 109),
        (ContextBreakdownKind::Conversation, 363_300),
    ];
    let parts = [
        (ConversationPart::ToolResults, 212_000),
        (ConversationPart::Reasoning, 71_000),
        (ConversationPart::ToolCalls, 44_000),
        (ConversationPart::AssistantText, 22_300),
        (ConversationPart::UserMessages, 14_000),
    ];
    ContextBreakdown {
        session_id: None,
        model: None,
        total_tokens: Some(352_200),
        limit_tokens: Some(1_000_000),
        estimated: true,
        categories: totals
            .into_iter()
            .map(|(kind, tokens)| ContextBreakdownCategory {
                kind,
                tokens: Some(tokens),
            })
            .collect(),
        meter: Some(ContextMeter {
            state: ContextMeterState::Live,
            occupied_tokens: Some(352_200),
            model_window_tokens: Some(1_000_000),
            effective_budget_tokens: Some(1_000_000),
            compaction_threshold_tokens: Some(400_000),
            source: ContextOccupancySource::ProviderReported,
            ..Default::default()
        }),
        residual_tokens: Some(-32_509),
        on_demand_tools: Some(ContextOnDemandTools {
            mcp_tools: 98,
            other_tools: 11,
            estimated_tokens: 23_000,
        }),
        action_forecast: None,
        conversation: Some(ContextConversationBreakdown {
            total_tokens: Some(363_300),
            parts: parts
                .into_iter()
                .map(|(kind, tokens)| ContextConversationPart {
                    kind,
                    tokens,
                    tools: if kind == ConversationPart::ToolResults {
                        [("bash", 98_000), ("exec", 71_000), ("read", 30_000)]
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
        on_demand_tools: None,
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
