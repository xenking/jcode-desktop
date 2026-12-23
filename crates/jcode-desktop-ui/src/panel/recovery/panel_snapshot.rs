//! A hot-reload cache, not authoritative runtime history or a crash checkpoint.
use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSnapshot {
    items: Vec<Item>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    applet_positions: HashMap<String, usize>,
    streaming_text: String,
    #[serde(default)]
    live_assistant_output: Option<assistant_output::LiveAssistantOutput>,
    streaming_reasoning: String,
    history_loaded: bool,
    status: String,
    connection_phase: String,
    #[serde(default)]
    turn_outcome: Option<turn::TurnOutcome>,
    #[serde(default)]
    expanded_regions: HashSet<String>,
    #[serde(default)]
    user_times: HashMap<usize, i64>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    codemode_summaries: HashMap<String, Box<jcode_sdk::api::CodemodeSummary>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    memory_displays: HashMap<String, Box<jcode_sdk::api::MemoryDisplay>>,
    #[serde(default)]
    history_paging: Option<history_paging::HistoryPaging>,
}

impl PartialEq for TranscriptImage {
    fn eq(&self, other: &Self) -> bool {
        self.media_type == other.media_type
            && self.data == other.data
            && self.label == other.label
            && self.session_image == other.session_image
            && self.source == other.source
            && self.anchor == other.anchor
    }
}

impl Panel {
    pub(super) fn reconcile_restored_authors(&mut self, messages: &[jcode_sdk::HistoryMessage]) {
        let local: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                Item::User(text) => Some((index, text.as_str())),
                Item::AgentMessage {
                    from_session,
                    message,
                    ..
                } if from_session.is_empty() => Some((index, message.as_str())),
                _ => None,
            })
            .collect();
        let history: Vec<_> = messages
            .iter()
            .filter(|message| message.role == "user")
            .collect();
        if local.len() != history.len()
            || !local
                .iter()
                .zip(&history)
                .all(|((_, text), message)| *text == message.content)
            || local
                .iter()
                .map(|(_, text)| text)
                .collect::<HashSet<_>>()
                .len()
                != local.len()
        {
            return;
        }
        let updates: Vec<_> = local
            .into_iter()
            .zip(history)
            .filter_map(|((index, _), message)| {
                if self.pending_users.contains(&index)
                    || !matches!(self.items[index], Item::User(_))
                    || message
                        .author
                        .as_ref()
                        .and_then(jcode_session_types::MessageAuthor::label)
                        .is_none()
                {
                    return None;
                }
                Some((
                    index,
                    agent_message::history_user_item_with_attachments(
                        message.content.clone(),
                        message.attachments.clone(),
                        false,
                        message.timestamp_ms,
                        message.author.as_ref(),
                    ),
                ))
            })
            .collect();
        for (index, item) in updates {
            self.items[index] = item;
        }
    }

    pub fn snapshot_for_reload(&self, cx: &App) -> PanelSnapshot {
        let mut snapshot = self.snapshot(cx);
        snapshot.transcript = Some(self.transcript_snapshot());
        snapshot
    }

    pub(super) fn transcript_snapshot(&self) -> TranscriptSnapshot {
        TranscriptSnapshot {
            items: self.items.to_vec(),
            applet_positions: self.applet_positions.clone(),
            streaming_text: self.streaming_text.clone(),
            live_assistant_output: self.live_assistant_output.clone(),
            streaming_reasoning: self.streaming_reasoning.clone(),
            history_loaded: self.history_loaded,
            status: self.status.clone(),
            connection_phase: self.connection_phase.clone(),
            turn_outcome: self.turn_outcome,
            expanded_regions: self.expanded_regions.clone(),
            user_times: self.user_times.clone(),
            codemode_summaries: self.codemode_summaries.clone(),
            memory_displays: self.memory_displays.clone(),
            history_paging: self.history_paging.clone(),
        }
    }

    pub(super) fn restore_transcript(&mut self, snapshot: TranscriptSnapshot) {
        eprintln!(
            "jcode desktop: restored transcript items={} text_bytes={} reasoning_bytes={}",
            snapshot.items.len(),
            snapshot.streaming_text.len(),
            snapshot.streaming_reasoning.len()
        );
        self.restored_transcript = !snapshot.history_loaded
            && (!snapshot.items.is_empty()
                || !snapshot.streaming_text.is_empty()
                || !snapshot.streaming_reasoning.is_empty());
        self.applet_positions = snapshot.applet_positions;
        self.expanded_regions = snapshot.expanded_regions;
        self.user_times = snapshot.user_times;
        self.codemode_summaries = snapshot.codemode_summaries;
        self.memory_displays = snapshot.memory_displays;
        self.history_paging = snapshot.history_paging;
        if let Some(paging) = &mut self.history_paging {
            paging.in_flight = false;
        }
        self.clear_pinned_prompt();
        *self.items = snapshot.items;
        for item in &mut self.items {
            if let Item::Image(image) = item {
                // GPU/image-cache handles never cross the plugin boundary.
                image.preview = TranscriptImage::preview(&image.media_type, &image.data);
            }
        }
        self.streaming_text = snapshot.streaming_text;
        self.live_assistant_output = snapshot.live_assistant_output;
        self.streaming_reasoning = snapshot.streaming_reasoning;
        self.disconnected_output = None;
        self.remember_disconnected_output();
        self.text_reveal.snap(self.streaming_text.len());
        self.reasoning_reveal.snap(self.streaming_reasoning.len());
        self.history_loaded = snapshot.history_loaded;
        self.awaiting_reattach_history = true;
        self.status = snapshot.status;
        self.connection_phase = snapshot.connection_phase;
        self.turn_outcome = snapshot.turn_outcome;
        self.transcript_measurements.invalidate();
    }

    // A reload can precede the first history reply. Preserve the local suffix
    // rather than feeding the cache to the normal prepend-history path.
    pub(super) fn hydrate_restored_prefix(
        &mut self,
        messages: &[jcode_sdk::HistoryMessage],
    ) -> bool {
        if messages.is_empty() {
            return false;
        }
        let local_users: Vec<_> = self
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(text) => Some(text.as_str()),
                Item::AgentMessage {
                    from_session,
                    message,
                    ..
                } if from_session.is_empty() => Some(message.as_str()),
                _ => None,
            })
            .collect();
        let history_users: Vec<_> = messages
            .iter()
            .filter(|m| m.role == "user")
            .map(|m| m.content.as_str())
            .collect();
        if !history_users.ends_with(&local_users) {
            return false;
        }
        let prefix_users = history_users.len() - local_users.len();
        let end = messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.role == "user")
            .nth(prefix_users)
            .map(|(index, _)| index)
            .unwrap_or_else(|| {
                messages
                    .iter()
                    .rposition(|m| m.role == "user")
                    .map_or(0, |index| index + 1)
            });
        let (mut prefix, prefix_times) = history_items::build(messages[..end].to_vec(), vec![]);
        let offset = prefix.len();
        self.offscreen_prompt = self.offscreen_prompt.map(|index| index + offset);
        self.expanded_pinned_prompt = self.expanded_pinned_prompt.map(|index| index + offset);
        self.rail_bookmarks.insert_items(0, offset);
        prefix.append(&mut self.items);
        *self.items = prefix;
        for index in &mut self.pending_users {
            *index += offset;
        }
        self.shift_user_times(offset, 0);
        self.user_times.extend(prefix_times);
        self.accepted_users = std::mem::take(&mut self.accepted_users)
            .into_iter()
            .map(|(index, at)| (index + offset, at))
            .collect();
        self.history_loaded = true;
        self.restored_transcript = false;
        true
    }

    pub(super) fn defer_reconnect_history(&mut self, messages: &[jcode_sdk::HistoryMessage]) {
        self.reconnect_response = None;
        let local_users: Vec<_> = self
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(text) => Some(text.as_str()),
                Item::AgentMessage {
                    from_session,
                    message,
                    ..
                } if from_session.is_empty() => Some(message.as_str()),
                _ => None,
            })
            .collect();
        let history_users: Vec<_> = messages
            .iter()
            .filter(|m| m.role == "user")
            .map(|m| m.content.as_str())
            .collect();
        // Content alone cannot identify repeated prompts. Compare the whole
        // sequence and never let a shorter persisted view roll a live turn back.
        if local_users.is_empty() || !history_users.starts_with(&local_users) {
            return;
        }
        let after_local = messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.role == "user")
            .nth(local_users.len() - 1)
            .map_or(0, |(index, _)| index + 1);
        let settled = after_local + self.restore_closed_turns(&messages[after_local..]);
        self.reconnect_response = last_reply(&messages[settled..]).cloned();
        self.disconnected_output = None;
    }

    /// Wakes already shown anchor all preceding missed turns, whether those
    /// turns started with a prompt or a wake. The remaining tail stays live.
    fn restore_closed_turns(&mut self, messages: &[jcode_sdk::HistoryMessage]) -> usize {
        let boundaries: Vec<_> = messages
            .iter()
            .enumerate()
            .filter_map(|(index, message)| {
                let item = if message.role == "user" {
                    agent_message::history_user_item_with_attachments(
                        message.content.clone(),
                        message.attachments.clone(),
                        false,
                        message.timestamp_ms,
                        message.author.as_ref(),
                    )
                } else {
                    Item::Wake(compaction::WakeRow::new(
                        &message.role,
                        &message.content,
                        message.timestamp_ms,
                    )?)
                };
                Some((index, item))
            })
            .collect();
        let mut anchors: VecDeque<_> = boundaries
            .iter()
            .filter_map(|(index, item)| {
                let Item::Wake(row) = item else { return None };
                Item::wake_position(&self.items, row).map(|position| (*index, position))
            })
            .collect();
        let mut turn = 0;
        let mut added = 0;
        let mut whole_turn_missing = false;
        let mut after_boundary = 0;
        for (index, boundary) in boundaries {
            let existing = anchors.front().is_some_and(|(seen, _)| *seen == index);
            let limit = anchors
                .front()
                .map_or(self.items.len(), |(_, position)| position + added);
            let old_len = self.items.len();
            let span = &messages[turn..index];
            let reply = last_reply(span);
            let before = if existing {
                limit
            } else {
                self.reconnect_live_row(after_boundary)
                    .filter(|&row| row < limit)
                    .filter(|&row| !self.live_reply_completes_turn(after_boundary, row, reply))
                    .unwrap_or(limit)
            };
            let insertion = if whole_turn_missing {
                let (items, times) = history_items::build(span.to_vec(), vec![]);
                let mut cursor = before;
                let mut items = items.into_iter().enumerate().rev().peekable();
                while let Some((index, item)) = items.next() {
                    let range = after_boundary..cursor;
                    if let Item::ResponseStats(stored) = &item
                        && let Some((_, reply)) = items.peek()
                        && let Some(row) = self.merge_reconnect_footer(range.clone(), reply, stored)
                    {
                        cursor = row;
                    } else if let Some(row) = self.merge_reconnect_assistant(range, &item) {
                        cursor = row;
                    } else {
                        self.insert_transcript_item(cursor, item);
                        if let Some(&at) = times.get(&index) {
                            self.user_times.insert(cursor, at);
                        }
                    }
                }
                before + self.items.len() - old_len
            } else {
                self.recover_settled_history_assistant(reply, before)
            };
            if existing {
                anchors.pop_front();
                whole_turn_missing = false;
            } else {
                let timestamp = messages[index]
                    .timestamp_ms
                    .filter(|_| matches!(boundary, Item::User(_)));
                self.insert_transcript_item(insertion, boundary);
                if let Some(at) = timestamp {
                    self.user_times.insert(insertion, at);
                }
                whole_turn_missing = true;
            }
            after_boundary = insertion + 1;
            added += self.items.len() - old_len;
            turn = index + 1;
        }
        turn
    }

    fn live_reply_completes_turn(
        &self,
        start: usize,
        live_row: usize,
        reply: Option<&jcode_sdk::HistoryMessage>,
    ) -> bool {
        let Some((reply, live)) = reply.zip(self.items[live_row].assistant_text()) else {
            return false;
        };
        reply.content.starts_with(live)
            && !self.items[start..live_row]
                .iter()
                .rev()
                .take_while(|item| !matches!(item, Item::User(_) | Item::Wake(_)))
                .any(|item| item.assistant_text() == Some(reply.content.as_str()))
    }

    pub(super) fn reconcile_reconnect_response(&mut self) {
        if let Some(response) = self.reconnect_response.take() {
            // Do not flush a different live suffix and append an older stored
            // segment after it. Only equal/extended text can reconcile a stream.
            if self.streaming_text.is_empty() || response.content.starts_with(&self.streaming_text)
            {
                self.recover_history_assistant(&response);
                if let Some(stats) = response.response_stats {
                    self.finish_response();
                    let mut restored: response_stats::ResponseStats = stats.into();
                    restored.at_ms = response.timestamp_ms;
                    if let Some(Item::ResponseStats(existing)) = self.items.last_mut() {
                        existing.merge_history(restored);
                    } else if !restored.is_empty() {
                        self.items.push(Item::ResponseStats(restored));
                    }
                }
            }
        }
    }
}

/// The last non-empty assistant reply in a span with no prompts.
fn last_reply(messages: &[jcode_sdk::HistoryMessage]) -> Option<&jcode_sdk::HistoryMessage> {
    messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
}

#[cfg(test)]
#[path = "panel_snapshot_tests.rs"]
mod tests;
