//! What a transcript is made of: its items, the cards they carry, and the
//! snapshot a reload keeps of a panel.
use super::*;

/// The transcript items, with a revision that advances on every mutable
/// access. Rendering derives rows, selectable text and pinned chrome from the
/// items; the revision lets it reuse them across frames that only move the
/// panel (camera travel, resizes) instead of rehashing the whole history.
/// Any `&mut` access counts as a change, so it can only over-invalidate.
/// Revisions come from one process-wide counter, so a transcript that is
/// replaced, taken or rebuilt never repeats a revision a cache has seen.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub(super) items: Vec<Item>,
    pub(super) revision: u64,
}

/// Last few user/assistant turns, newest last, for inline completion.
pub(super) fn completion_turns(items: &[Item]) -> Vec<crate::prompt_completion::Turn> {
    let mut turns: Vec<_> = items
        .iter()
        .rev()
        .filter_map(|item| match item {
            Item::User(text) => Some(("user", text.as_str())),
            _ => item.assistant_text().map(|text| ("assistant", text)),
        })
        .filter(|(_, text)| !text.trim().is_empty())
        .take(6)
        .map(|(role, text)| {
            // Keep the end of long turns: it is what the user is replying to.
            let start = text.len().saturating_sub(600);
            let start = (start..text.len())
                .find(|i| text.is_char_boundary(*i))
                .unwrap_or(0);
            crate::prompt_completion::Turn {
                role,
                text: text[start..].to_owned(),
            }
        })
        .collect();
    turns.reverse();
    turns
}

pub(super) fn next_transcript_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Default for Transcript {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl Transcript {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
}

impl std::ops::Deref for Transcript {
    type Target = Vec<Item>;
    fn deref(&self) -> &Vec<Item> {
        &self.items
    }
}

impl std::ops::DerefMut for Transcript {
    fn deref_mut(&mut self) -> &mut Vec<Item> {
        self.revision = next_transcript_revision();
        &mut self.items
    }
}

impl From<Vec<Item>> for Transcript {
    fn from(items: Vec<Item>) -> Self {
        Self {
            items,
            revision: next_transcript_revision(),
        }
    }
}

impl PartialEq<Vec<Item>> for Transcript {
    fn eq(&self, other: &Vec<Item>) -> bool {
        &self.items == other
    }
}

impl PartialEq for Transcript {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}

impl<'a> IntoIterator for &'a Transcript {
    type Item = &'a Item;
    type IntoIter = std::slice::Iter<'a, Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<'a> IntoIterator for &'a mut Transcript {
    type Item = &'a mut Item;
    type IntoIter = std::slice::IterMut<'a, Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.revision = next_transcript_revision();
        self.items.iter_mut()
    }
}

/// One sent paste. Disclosure state lives on the paste itself, so it moves
/// with its message when history is prepended or rows shift, and two
/// messages that both use `[#paste 1]` never share it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserPaste {
    pub(super) anchor: Option<u32>,
    pub(super) text: String,
    #[serde(skip)]
    pub(super) expanded: bool,
}

impl UserPaste {
    pub(super) fn new(text: String, anchor: Option<u32>) -> Self {
        Self {
            anchor,
            text,
            expanded: false,
        }
    }
}

/// Disclosure is view state, not content: an open paste equals its history copy.
impl PartialEq for UserPaste {
    fn eq(&self, other: &Self) -> bool {
        self.anchor == other.anchor && self.text == other.text
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserFile {
    name: String,
    mime: String,
    size: u64,
}

impl UserFile {
    pub(super) fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            "Attached file"
        } else {
            &self.name
        }
    }

    pub(super) fn detail(&self) -> String {
        format!("{} · {} bytes", self.mime, self.size)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserPrompt {
    Plain(String),
    Attached {
        text: String,
        pastes: Vec<UserPaste>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<UserFile>,
    },
}

impl UserPrompt {
    pub(super) fn from_wire(text: String, attachments: Vec<jcode_sdk::api::Attachment>) -> Self {
        use jcode_sdk::api::Attachment;
        use jcode_session_types::StoredAttachment;
        Self::from_history(
            text,
            attachments
                .into_iter()
                .map(|attachment| match attachment {
                    Attachment::PastedText { text, anchor } => {
                        StoredAttachment::PastedText { text, anchor }
                    }
                    Attachment::File {
                        name, mime, size, ..
                    } => StoredAttachment::File {
                        name,
                        mime,
                        size,
                        path: None,
                    },
                    Attachment::Unknown => StoredAttachment::Unknown,
                })
                .collect(),
        )
    }

    pub(super) fn from_history(
        text: String,
        attachments: Vec<jcode_session_types::StoredAttachment>,
    ) -> Self {
        use jcode_session_types::StoredAttachment;
        let mut pastes = Vec::new();
        let mut files = Vec::new();
        for attachment in attachments {
            match attachment {
                StoredAttachment::PastedText { text, anchor } => {
                    pastes.push(UserPaste::new(text, anchor));
                }
                StoredAttachment::File {
                    name, mime, size, ..
                } => {
                    files.push(UserFile { name, mime, size });
                }
                StoredAttachment::Unknown => {}
            }
        }
        if pastes.is_empty() && files.is_empty() {
            Self::Plain(text)
        } else {
            Self::Attached {
                text,
                pastes,
                files,
            }
        }
    }

    pub(super) fn paste_mut(&mut self, slot: usize) -> Option<&mut UserPaste> {
        match self {
            Self::Plain(_) => None,
            Self::Attached { pastes, .. } => pastes.get_mut(slot),
        }
    }

    pub(super) fn pastes(&self) -> &[UserPaste] {
        match self {
            Self::Plain(_) => &[],
            Self::Attached { pastes, .. } => pastes,
        }
    }

    pub(super) fn files(&self) -> &[UserFile] {
        match self {
            Self::Plain(_) => &[],
            Self::Attached { files, .. } => files,
        }
    }

    pub(super) fn replace_text(&mut self, value: String) {
        match self {
            Self::Plain(text) | Self::Attached { text, .. } => *text = value,
        }
    }
}

impl From<String> for UserPrompt {
    fn from(text: String) -> Self {
        Self::Plain(text)
    }
}

impl From<&str> for UserPrompt {
    fn from(text: &str) -> Self {
        Self::Plain(text.into())
    }
}

impl std::ops::Deref for UserPrompt {
    type Target = String;
    fn deref(&self) -> &String {
        match self {
            Self::Plain(text) | Self::Attached { text, .. } => text,
        }
    }
}

impl AsRef<str> for UserPrompt {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for UserPrompt {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(out)
    }
}

impl PartialEq<str> for UserPrompt {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<String> for UserPrompt {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

/// One transcript entry, in display order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Item {
    User(UserPrompt),
    Image(TranscriptImage),
    Assistant(String),
    AssistantOutput {
        text: String,
        phase: AssistantOutputPhase,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream_id: Option<String>,
    },
    AgentMessage {
        from_session: String,
        from_name: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_prompt: bool,
        message: UserPrompt,
        /// Local arrival time for notifications, or the stored time for history.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timestamp_ms: Option<i64>,
    },
    SideQuestion(Box<InlineQuestion>),
    ResponseStats(response_stats::ResponseStats),
    Reasoning(String),
    Tool {
        call_id: String,
        name: String,
        /// Raw tool arguments as streamed, used for the one-line summary and
        /// the expanded detail.
        input: String,
        output: String,
        done: bool,
        error: Option<String>,
        /// The typed answer of a finished `ask`; the card renders from it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<Box<jcode_session_types::AskRecord>>,
    },
    /// Live state for work detached by a tool call. Unlike the originating
    /// `bg`/`bash` row, this continues to change while the agent waits.
    BackgroundTask {
        task_id: String,
        label: String,
        summary: String,
        #[serde(default)]
        detail: Option<String>,
        percent: Option<f32>,
        done: bool,
    },
    Todos(TodoCardPayload),
    AutoPokeNotice(String),
    /// Every error row: a local UI or command failure, a turn the runtime
    /// failed, or paused recovery. Older snapshots stored runtime failures as
    /// `RuntimeError`, which still loads into this variant.
    #[serde(alias = "RuntimeError")]
    Error(ErrorRow),
    Stopped(turn::StopNotice),
    SwarmWorkerNotice(String),
    /// Tools skipped because the owner interrupted a turn. The daemon records
    /// it as model-facing user text with a system display role; consecutive
    /// notices collapse into one quiet row.
    InterruptionNotice {
        /// How many interruption notices this row stands for.
        notices: u32,
        /// Total tool calls the notices reported as skipped.
        skipped_tools: u32,
    },
    ProviderGuardrailRetry {
        turn_id: String,
        text: String,
    },
    /// A completed or in-progress context compaction: one full-width rule with a
    /// centered label that expands to the summary and elided-message detail.
    Compaction(compaction::CompactionRow),
    /// A manual or decision model switch: one short rule, like a compaction.
    /// While the daemon holds the switch behind the running turn the row is
    /// `Running`, and the applied or cancelled answer replaces it in place.
    ModelSwitch(compaction::CompactionRow),
    /// An automatic memory injection, drawn as a memory card. Live and reloaded
    /// rows share the body the daemon stores, so they cannot drift. The
    /// display carries the injected entries; injections stored before entries
    /// were recorded have none and show the body text whole.
    Memory(compaction::MemoryRow),
    Wake(compaction::WakeRow),
    /// Daemon-reported KV (prompt) cache miss for a provider request.
    CacheMiss(cache_miss::CacheMissNotice),
    /// A decision an attached client (not the agent) asked in this session,
    /// with the person's answer. Its record names the client and where the
    /// answer came from; it is neither a user prompt nor a tool call.
    ClientDecision(Box<jcode_session_types::AskRecord>),
    /// An applet instance placed in this transcript that is not anchored to
    /// a tool call. Only ever a derived render row, never stored in `items`.
    #[serde(skip)]
    Applet(String),
}

#[derive(Clone)]
pub(super) struct ToolGroup {
    pub(super) children: std::ops::Range<usize>,
}

impl ToolGroup {
    pub(super) fn header(&self) -> usize {
        self.children.start
    }
}

#[derive(Clone)]
pub(super) enum TranscriptRowSource {
    Settled(usize),
    // Almost every row only points into `Panel::items`. Keep the largest Item
    // variant out of every descriptor rebuilt during a frame. Only live text
    // and coalesced reasoning need owned storage.
    Owned(Box<Item>),
    Group(Box<ToolGroup>),
}

impl TranscriptRowSource {
    pub(super) fn item<'a>(&'a self, items: &'a Transcript) -> &'a Item {
        match self {
            Self::Settled(index) => &items[*index],
            Self::Owned(item) => item,
            Self::Group(group) => &items[group.header()],
        }
    }
}

/// Everything a render derives from the transcript alone. Recomputing it
/// walks and hashes the whole history, which dominated frames that merely
/// move a panel, so it is reused while its key is unchanged.
pub(crate) struct TranscriptDerived {
    pub(super) key: TranscriptDerivedKey,
    pub(super) rows: Arc<Vec<TranscriptRenderRow>>,
    pub(super) prompt_rows: Arc<Vec<(usize, usize)>>,
    pub(super) latest_todo: Option<Arc<TodoCardPayload>>,
    /// Ordinary and publish-tracker header fingerprints, computed on rebuild.
    pub(super) tail_headers: [u64; 2],
    pub(super) active_error: Option<usize>,
}

pub(super) fn transcript_tail_headers(payload: Option<&TodoCardPayload>) -> [u64; 2] {
    use std::hash::{Hash, Hasher};
    [false, true].map(|publish_tracker| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        publish_tracker.hash(&mut hasher);
        if !publish_tracker && let Some(payload) = payload.filter(|p| !p.todos.is_empty()) {
            payload.hash(&mut hasher);
        }
        hasher.finish()
    })
}

#[derive(Clone, PartialEq)]
pub(super) struct TranscriptDerivedKey {
    pub(super) items_revision: u64,
    pub(super) applet_rows_version: u64,
    /// Visible live text, reasoning, by pointer-free content hash.
    pub(super) streaming: u64,
    pub(super) expansions: u64,
    pub(super) display: crate::config::DisplayConfig,
    pub(super) clean_chat: bool,
}

#[derive(Clone)]
pub(crate) struct TranscriptRenderRow {
    pub(super) index: usize,
    pub(super) source: TranscriptRowSource,
    #[allow(dead_code)]
    pub(super) role: Option<&'static str>,
    pub(super) show_label: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Hash, Serialize, Deserialize)]
pub struct TodoCardPayload {
    #[serde(default)]
    pub(super) todos: Vec<TodoCardItem>,
    #[serde(default)]
    pub(super) plan: TodoCardPlan,
    /// Goal-level quality assessments, one per todo group.
    #[serde(default)]
    pub(super) goals: Vec<jcode_base::todo::TodoGoal>,
}

impl From<jcode_sdk::todo::TodoSnapshot> for TodoCardPayload {
    fn from(snapshot: jcode_sdk::todo::TodoSnapshot) -> Self {
        Self {
            todos: snapshot
                .todos
                .into_iter()
                .map(|todo| TodoCardItem {
                    content: todo.content,
                    status: todo.status,
                    group: todo.group,
                    stage: todo.stage,
                    assigned_to: todo.assigned_to,
                    lane_owner: todo.lane_owner,
                    requires_user_auth: todo.requires_user_auth.map(|auth| TodoCardAuth {
                        reason: auth.reason,
                    }),
                    waiting_on: todo.waiting_on,
                    waiting_reason: todo.waiting_reason,
                    blocked_by: todo.blocked_by,
                    confidence: todo.confidence,
                    completion_confidence: todo.completion_confidence,
                })
                .collect(),
            plan: TodoCardPlan {
                title: snapshot.plan.title,
                user_intention: snapshot.plan.user_intention,
                understands_user_intent: snapshot.plan.understands_user_intent,
            },
            goals: snapshot.goals,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Hash, Serialize, Deserialize)]
pub(super) struct TodoCardPlan {
    #[serde(default)]
    pub(super) title: Option<String>,
    #[serde(default)]
    pub(super) user_intention: Option<String>,
    #[serde(default, alias = "alignment_score", alias = "user_intention_alignment")]
    pub(super) understands_user_intent: Option<jcode_base::todo::IntentUnderstanding>,
}

#[derive(Debug, Clone, Default, PartialEq, Hash, Serialize, Deserialize)]
pub(super) struct TodoCardItem {
    /// The todo tool prints the title as `name`; saved snapshots store `content`.
    #[serde(alias = "name")]
    pub(super) content: String,
    pub(super) status: String,
    #[serde(default, alias = "lane")]
    pub(super) group: Option<String>,
    #[serde(
        default,
        alias = "phase",
        alias = "wave",
        deserialize_with = "deserialize_todo_stage"
    )]
    pub(super) stage: Option<u32>,
    #[serde(default)]
    pub(super) assigned_to: Option<String>,
    #[serde(default)]
    pub(super) lane_owner: Option<String>,
    #[serde(default)]
    pub(super) requires_user_auth: Option<TodoCardAuth>,
    #[serde(default, deserialize_with = "deserialize_todo_waiting")]
    pub(super) waiting_on: Vec<String>,
    #[serde(default)]
    pub(super) waiting_reason: Option<String>,
    #[serde(default)]
    pub(super) blocked_by: Vec<String>,
    #[serde(default)]
    pub(super) confidence: Option<jcode_base::todo::ConfidenceState>,
    #[serde(default)]
    pub(super) completion_confidence: Option<jcode_base::todo::ConfidenceState>,
}

#[derive(Debug, Clone, PartialEq, Hash, Serialize, Deserialize)]
pub(super) struct TodoCardAuth {
    pub(super) reason: String,
}

fn deserialize_todo_waiting<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Vec<String>>::deserialize(deserializer)?.unwrap_or_default())
}

pub(super) fn deserialize_todo_stage<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u32>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .and_then(|value| match value {
            serde_json::Value::Number(number) => {
                number.as_u64().and_then(|n| u32::try_from(n).ok())
            }
            serde_json::Value::String(text) => text
                .trim()
                .trim_start_matches(|c: char| !c.is_ascii_digit())
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok(),
            _ => None,
        })
        .filter(|stage| *stage > 0))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptImage {
    pub(super) media_type: String,
    pub(super) data: String,
    pub(super) label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) session_image: Option<jcode_sdk::api::SessionImageRef>,
    #[serde(skip)]
    pub(super) provisional_image_ordinal: Option<usize>,
    #[serde(skip)]
    pub(super) preview: Option<Arc<gpui::Image>>,
    pub(super) source: jcode_sdk::RenderedImageSource,
    pub(super) anchor: Option<jcode_sdk::RenderedImageAnchor>,
}

impl TranscriptImage {
    pub(super) fn is_video(&self) -> bool {
        self.media_type.starts_with("video/")
    }

    pub(super) fn preview(media_type: &str, data: &str) -> Option<Arc<gpui::Image>> {
        let format = gpui::ImageFormat::from_mime_type(media_type)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?;
        Some(crate::image_cache::encoded(format, bytes))
    }

    pub(super) fn lazy_key(&self) -> Option<&str> {
        self.data.strip_prefix("jcode-lazy:")
    }

    pub(super) fn new(media_type: String, data: String, label: Option<String>) -> Self {
        let preview = Self::preview(&media_type, &data);
        Self {
            media_type,
            data,
            label,
            preview,
            session_image: None,
            provisional_image_ordinal: None,
            source: jcode_sdk::RenderedImageSource::UserInput,
            anchor: None,
        }
    }

    pub(super) fn from_rendered(image: jcode_sdk::RenderedImage) -> Self {
        let mut transcript = Self::new(image.media_type, image.data, image.label);
        transcript.source = image.source;
        transcript.anchor = image.anchor;
        transcript.session_image = image.session_image;
        transcript
    }

    pub(super) fn has_image_id(&self, id: &str) -> bool {
        self.session_image
            .as_ref()
            .is_some_and(|image| image.image_id == id)
            || self.data.strip_prefix("jcode-lazy:") == Some(id)
            || self
                .label
                .as_deref()
                .is_some_and(|label| label.contains(&format!("[#{id}]")))
    }

    pub(super) fn remember_image_id(&mut self, id: &str) {
        let marker = format!("[#{id}]");
        let label = self.label.get_or_insert_with(String::new);
        if !label.contains(&marker) {
            if !label.is_empty() {
                label.push(' ');
            }
            label.push_str(&marker);
        }
    }

    pub(super) fn image_ordinal(&self) -> Option<usize> {
        self.session_image
            .as_ref()
            .map(|image| image.ordinal)
            .or(self.provisional_image_ordinal)
    }

    pub(super) fn display_label(&self, fallback: &str) -> String {
        self.image_ordinal()
            .map(|number| format!("Image #{number}"))
            .or_else(|| {
                self.label.clone().and_then(|mut label| {
                    for range in crate::image_chip::image_marker_ranges(&label)
                        .into_iter()
                        .rev()
                    {
                        if crate::image_chip::session_image_key(&label[range.clone()]).is_some() {
                            label.replace_range(range, "");
                        }
                    }
                    let label = label.trim();
                    (!label.is_empty()).then(|| label.to_owned())
                })
            })
            .unwrap_or_else(|| fallback.to_owned())
    }

    pub(super) fn model_input_caption(&self) -> Option<&'static str> {
        matches!(
            self.source,
            jcode_sdk::RenderedImageSource::ToolResult { .. }
        )
        .then_some("Image provided to model")
    }

    pub(super) fn same_tool_attachment(&self, other: &Self) -> bool {
        let jcode_sdk::RenderedImageSource::ToolResult { tool_name } = &self.source else {
            return false;
        };
        if self.source != other.source || self.anchor != other.anchor {
            return false;
        }
        if let (Some(left), Some(right)) = (&self.session_image, &other.session_image) {
            return left.image_id == right.image_id;
        }
        self.anchor.is_some()
            && self.media_type == other.media_type
            && self.data == other.data
            && (tool_name != "ask" || self.label == other.label)
    }
}

// An inline `/btw` thread is a transcript row, so its data lives with the rows.

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InlineQuestion {
    pub(in crate::panel) child_session_id: String,
    #[serde(flatten)]
    pub(in crate::panel) first: InlineTurn,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in crate::panel) follow_ups: Vec<InlineTurn>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(in crate::panel) struct InlineTurn {
    pub(in crate::panel) question: String,
    pub(in crate::panel) answer: String,
    pub(in crate::panel) outcome: Option<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(in crate::panel) enum Outcome {
    Done,
    Failed(String),
    Closed,
}

impl InlineTurn {
    pub(in crate::panel) fn pending(question: &str) -> Self {
        Self {
            question: question.into(),
            answer: String::new(),
            outcome: None,
        }
    }

    pub(in crate::panel) fn from_saved(turn: &crate::harness::SideQuestionTurn) -> Self {
        Self {
            question: turn.question.clone(),
            answer: turn.answer.clone(),
            outcome: Some(Outcome::Done),
        }
    }
}

impl InlineQuestion {
    pub(in crate::panel) fn with_pending_follow_up(
        child_session_id: String,
        first: &crate::harness::SideQuestionTurn,
        previous: &[crate::harness::SideQuestionTurn],
        question: &str,
    ) -> Self {
        Self {
            child_session_id,
            first: InlineTurn::from_saved(first),
            follow_ups: previous
                .iter()
                .map(InlineTurn::from_saved)
                .chain(std::iter::once(InlineTurn::pending(question)))
                .collect(),
        }
    }

    pub(in crate::panel) fn turns(&self) -> impl Iterator<Item = &InlineTurn> {
        std::iter::once(&self.first).chain(&self.follow_ups)
    }

    pub(in crate::panel) fn selection_segments(
        &self,
        row: usize,
    ) -> Vec<(SharedString, SharedString)> {
        self.turns()
            .enumerate()
            .flat_map(|(index, turn)| {
                let prefix = format!("btw-{row}-{index}");
                let question = (
                    format!("{prefix}-question").into(),
                    turn.question.clone().into(),
                );
                std::iter::once(question).chain(markdown::selection_segments_with_prefix(
                    &turn.answer,
                    &prefix,
                    false,
                    false,
                ))
            })
            .collect()
    }
}

fn find_thread<'a>(
    items: &'a mut Transcript,
    child_session_id: &str,
) -> Option<&'a mut InlineQuestion> {
    let index = items.iter().position(|item| {
        matches!(item, Item::SideQuestion(question) if question.child_session_id == child_session_id)
    })?;
    let Item::SideQuestion(question) = &mut items[index] else {
        return None;
    };
    Some(question)
}

fn pending_turn<'a>(items: &'a mut Transcript, session_id: &str) -> Option<&'a mut InlineTurn> {
    let thread = find_thread(items, session_id)?;
    let turn = thread.follow_ups.last_mut().unwrap_or(&mut thread.first);
    turn.outcome.is_none().then_some(turn)
}

pub(in crate::panel) fn inline_append_follow_up(
    items: &mut Transcript,
    child_id: &str,
    question: &str,
) -> bool {
    let Some(thread) = find_thread(items, child_id) else {
        return false;
    };
    thread.follow_ups.push(InlineTurn::pending(question));
    true
}

pub(in crate::panel) fn inline_apply_event(
    items: &mut Transcript,
    child_session_id: &str,
    event: &ApiEvent,
) {
    let outcome = match event {
        ApiEvent::TextDelta { .. } => None,
        ApiEvent::TurnDone { .. } => Some(Outcome::Done),
        ApiEvent::TurnStopped { message, .. } | ApiEvent::Error { message, .. } => {
            Some(Outcome::Failed(message.clone()))
        }
        _ => return,
    };
    let Some(question) = pending_turn(items, child_session_id) else {
        return;
    };
    if let ApiEvent::TextDelta { text, .. } = event {
        question.answer.push_str(text);
    } else {
        question.outcome = outcome;
    }
}

pub(in crate::panel) fn inline_close(items: &mut Transcript, child_session_id: &str) {
    if let Some(question) = pending_turn(items, child_session_id) {
        question.outcome = Some(Outcome::Closed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssistantOutputPhase {
    Pending,
    Update,
    Final,
}

impl Item {
    /// A local UI or command failure.
    pub(crate) fn error(message: String) -> Self {
        Self::Error(ErrorRow::local(message))
    }

    /// An error row or stop notice the owner dismissed: it no longer renders.
    pub(super) fn dismissed(&self) -> bool {
        match self {
            Self::Error(row) => row.dismissed,
            Self::Stopped(notice) => notice.dismissed,
            _ => false,
        }
    }

    pub(super) fn wake_position(items: &[Self], wake: &compaction::WakeRow) -> Option<usize> {
        items
            .iter()
            .position(|item| matches!(item, Self::Wake(row) if row.same_event(wake)))
    }

    pub(super) fn assistant_text(&self) -> Option<&str> {
        match self {
            Self::Assistant(text) | Self::AssistantOutput { text, .. } => Some(text),
            _ => None,
        }
    }

    pub(super) fn history_assistant(text: String, final_marker: bool) -> Self {
        if final_marker {
            Self::AssistantOutput {
                text,
                phase: AssistantOutputPhase::Final,
                stream_id: None,
            }
        } else {
            Self::Assistant(text)
        }
    }
}
