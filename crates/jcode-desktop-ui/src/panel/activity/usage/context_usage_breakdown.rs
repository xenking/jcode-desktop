use super::*;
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
            .gap_2()
            .min_h(px(21.))
            .pl(px(6. + 16. * depth as f32))
            .pr(px(6.))
            .child(div().flex_none().size(px(9.)).bg(self.color))
            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
            .children(self.expandable().map(|_| {
                div()
                    .flex_none()
                    .text_color(theme.TEXT_DIM)
                    .child(if expanded { "▾" } else { "▸" })
            }))
            .child(
                div()
                    .debug_selector(move || count_selector.clone())
                    .flex_none()
                    .font_family(theme.FONT_MONO)
                    .text_color(theme.composer_secondary())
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

#[test]
fn expanded_tool_results_give_the_remainder_its_own_legend_shade() {
    let fixture = fixture();
    let categories = categories(Some(&fixture));
    let conversation = categories
        .iter()
        .find(|node| node.label == "Conversation")
        .unwrap();
    let results = conversation
        .children
        .iter()
        .find(|node| node.label == "Tool results")
        .unwrap();
    let other = results.children.last().unwrap();
    assert_eq!((other.label, other.tokens), ("Other", Some(12_000)));
    assert_ne!(other.color, results.color);
    assert!(
        results.children[..3]
            .iter()
            .all(|child| child.color != other.color)
    );
    let mut segments = Vec::new();
    results.push_segments(
        1.0,
        &[Branch::ConversationPart(ConversationPart::ToolResults)],
        &mut segments,
    );
    let segment = segments.last().unwrap();
    assert_eq!((segment.label, segment.color), (other.label, other.color));
    assert!((segments.iter().map(|segment| segment.fraction).sum::<f32>() - 1.0).abs() < 1e-6);
}

pub(super) struct Segment<'a> {
    pub label: &'a str,
    pub color: gpui::Rgba,
    pub fraction: f32,
}

impl Segment<'_> {
    pub fn render(self) -> gpui::Div {
        let label = self.label.to_owned();
        div()
            .flex_none()
            .w(relative(self.fraction))
            .h_full()
            .pr(px(2.))
            .child(
                div()
                    .debug_selector(move || format!("context-usage-segment-{label}"))
                    .size_full()
                    .rounded_full()
                    .bg(self.color),
            )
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
