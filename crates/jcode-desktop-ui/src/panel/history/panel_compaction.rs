//! The compaction divider in the transcript.
//!
//! A compaction is a single full-width rule with a centered label, e.g.
//! `───── compacted · snapcompact · 180k→26k · 12s ─────`, and it expands in
//! place to show the summary and the elided-message detail.
//!
//! The row is stored, not transient: the body comes from the daemon (which also
//! writes it into session history), so a live divider and the one that comes back
//! after a reload are the same text. This module only owns presentation and the
//! collapse state.

/// Collapse state of a divider row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CompactionState {
    /// A compaction is running: `compacting…`, no detail, nothing to expand.
    Running,
    Collapsed,
    Expanded,
    AutoExpanded,
}

impl Default for CompactionState {
    fn default() -> Self {
        Self::Collapsed
    }
}

impl CompactionState {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub fn is_expanded(self, screenshot_mode: bool) -> bool {
        self == Self::Expanded || (self == Self::AutoExpanded && !screenshot_mode)
    }

    /// Flip between collapsed and expanded. A running divider cannot expand.
    pub fn toggled(self, screenshot_mode: bool) -> Self {
        match self {
            Self::Running => Self::Running,
            state if state.is_expanded(screenshot_mode) => Self::Collapsed,
            _ => Self::Expanded,
        }
    }
}

/// One compaction divider in the transcript.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompactionRow {
    /// `label`, blank line, `detail`. A running divider has only the label.
    pub content: String,
    pub state: CompactionState,
}

impl CompactionRow {
    /// A completed compaction, stored or delivered by a live event.
    pub fn complete(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            state: CompactionState::Collapsed,
        }
    }

    pub(super) fn auto_recalled(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            state: CompactionState::AutoExpanded,
        }
    }

    /// The in-progress divider.
    pub fn running(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            state: CompactionState::Running,
        }
    }

    /// The label line: what a collapsed divider shows.
    pub fn label(&self) -> &str {
        self.content
            .split_once("\n\n")
            .map(|(label, _)| label)
            .unwrap_or(self.content.as_str())
            .trim()
    }

    /// The expandable body, when the row has one.
    pub fn detail(&self) -> Option<&str> {
        self.content
            .split_once("\n\n")
            .map(|(_, detail)| detail.trim_end())
            .filter(|detail| !detail.is_empty())
    }

    pub fn has_detail(&self) -> bool {
        self.detail().is_some()
    }

    pub fn toggle(&mut self, screenshot_mode: bool) -> bool {
        let next = self.state.toggled(screenshot_mode);
        if next == self.state {
            return false;
        }
        self.state = next;
        true
    }
}

/// Automatic model input, at its actual position in the transcript.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WakeRow {
    pub kinds: jcode_session_types::WakeKinds,
    pub divider: CompactionRow,
    #[serde(default)]
    pub time: Option<String>,
    /// When the runtime stored this input. Identifies one wake seen both live
    /// and in history.
    #[serde(default)]
    pub at_ms: Option<i64>,
}

impl WakeRow {
    pub(super) fn new(role: &str, text: &str, timestamp: Option<i64>) -> Option<Self> {
        use jcode_session_types::{WakeKind, WakeKinds};
        let kinds = WakeKinds::from_display_role(role)?;
        let icon = match kinds.iter().next()? {
            WakeKind::AwaitPending | WakeKind::AwaitResolved => "◷",
            WakeKind::TodoReminder | WakeKind::TodoContinuation => "☑",
            WakeKind::BackgroundElapsed => "⌛",
            WakeKind::BackgroundStalled | WakeKind::WorkerStalled => "⚠",
            WakeKind::DecisionAnswered => "◇",
            WakeKind::Scheduled => "◴",
            WakeKind::BackgroundFinished | WakeKind::WorkerReported => "▣",
        };
        let first_line = text.lines().next().unwrap_or("").trim();
        let summary = if kinds.iter().all(WakeKind::is_batched) && !first_line.is_empty() {
            first_line.to_string()
        } else {
            let title = kinds.label();
            if first_line.is_empty() {
                title
            } else {
                format!(
                    "{title} · {}",
                    first_line.replace("**", "").replace('`', "")
                )
            }
        };
        Some(Self {
            kinds,
            divider: CompactionRow::complete(format!("{icon} {summary}\n\n{text}")),
            time: timestamp.and_then(super::response_stats::clock_label),
            at_ms: timestamp,
        })
    }

    /// Whether `items` already holds this stored wake. Without a stored time a
    /// repeated identical wake is a new one, so nothing is treated as a copy.
    pub(crate) fn is_in(&self, items: &[super::Item]) -> bool {
        self.at_ms.is_some()
            && items.iter().any(|item| {
                matches!(item, super::Item::Wake(row) if row.at_ms == self.at_ms
                    && row.kinds == self.kinds
                    && row.divider.content == self.divider.content)
            })
    }
}

pub(super) fn wake_fixture() -> Vec<super::Item> {
    use super::Item;
    use jcode_session_types::{WakeKind, WakeKinds};
    let mut items = vec![Item::User(
        "Keep watching the workers while the checks run.".into(),
    )];
    for (kind, summary, detail) in [
        (
            WakeKind::AwaitPending,
            "await still pending · vole, horse, koala running",
            "Three workers are still active. Await status unchanged.",
        ),
        (
            WakeKind::TodoReminder,
            "todo reminder · 6 open",
            "Actionable todos: compare native snapshots and record checks.",
        ),
        (
            WakeKind::BackgroundElapsed,
            "elapsed review · Build 300s",
            "Build has been running for 300 seconds. Last line: compiling.",
        ),
        (
            WakeKind::BackgroundStalled,
            "background task stalled · Tests",
            "No new output from Tests in 90 seconds.",
        ),
        (
            WakeKind::AwaitResolved,
            "vole, horse, koala finished",
            "All workers matched the requested terminal state.",
        ),
        (
            WakeKind::BackgroundFinished,
            "Formatting · exit 0",
            "The command completed successfully.",
        ),
    ] {
        let role = WakeKinds::from(kind).display_role();
        let row = WakeRow::new(
            &role,
            &format!("{summary}\n\n{detail}"),
            Some(1_794_720_074_000),
        )
        .expect("fixture uses a wake kind");
        items.push(Item::Wake(row));
    }
    items.push(Item::Assistant(
        "All checks passed. The worker results are ready.".into(),
    ));
    items.push(Item::ResponseStats(super::response_stats::fixture()));
    items
}

#[cfg(test)]
#[path = "panel_compaction_tests.rs"]
mod tests;
