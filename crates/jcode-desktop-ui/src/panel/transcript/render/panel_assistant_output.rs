use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct LiveAssistantOutput {
    id: String,
    closed: bool,
}

pub(super) struct DisconnectedOutput {
    text: Option<DisconnectedText>,
    reasoning: bool,
    live_streams: HashSet<String>,
}

enum DisconnectedText {
    Buffered,
    Stream(String),
}

impl Panel {
    pub(super) fn remember_disconnected_output(&mut self) {
        self.disconnected_output
            .get_or_insert_with(|| DisconnectedOutput {
                text: self
                    .live_assistant_output
                    .as_ref()
                    .filter(|output| !output.closed)
                    .map(|output| DisconnectedText::Stream(output.id.clone()))
                    .or_else(|| {
                        (!self.streaming_text.is_empty()).then_some(DisconnectedText::Buffered)
                    }),
                reasoning: !self.streaming_reasoning.is_empty(),
                live_streams: HashSet::new(),
            });
    }

    pub(super) fn append_assistant_delta(&mut self, text: &str, id: Option<&str>) {
        if text.is_empty() {
            return;
        }
        self.flush_reasoning();
        let id = id.filter(|id| !id.is_empty());
        if let Some(id) = id
            && let Some(index) = self.assistant_output_index(id)
            && let Item::AssistantOutput { text: anchored, .. } = &mut self.items[index]
        {
            anchored.push_str(text);
            self.transcript_measurements.invalidate();
            return;
        }
        if self
            .live_assistant_output
            .as_ref()
            .is_some_and(|output| id != Some(output.id.as_str()) || output.closed)
        {
            self.settle_assistant_output(AssistantOutputPhase::Update);
        }
        if let Some(id) = id
            && self.live_assistant_output.is_none()
        {
            if let Some(reconnect) = &mut self.disconnected_output
                && !matches!(&reconnect.text, Some(DisconnectedText::Stream(old)) if old == id)
            {
                reconnect.live_streams.insert(id.to_owned());
            }
            self.live_assistant_output = Some(LiveAssistantOutput {
                id: id.to_owned(),
                closed: false,
            });
        }
        self.streaming_text.push_str(text);
    }

    pub(super) fn reconnect_live_row(&self, after: usize) -> Option<usize> {
        let reconnect = self.disconnected_output.as_ref()?;
        self.items[after..]
            .iter()
            .position(|item| {
                matches!(item, Item::AssistantOutput { stream_id: Some(id), .. }
                    if reconnect.live_streams.contains(id))
            })
            .map(|offset| after + offset)
    }

    pub(super) fn merge_reconnect_assistant(
        &mut self,
        range: std::ops::Range<usize>,
        stored: &Item,
    ) -> Option<usize> {
        let response = stored.assistant_text()?;
        let row = self.reconnect_assistant_match(range, response)?;
        if let Item::AssistantOutput { text, phase, .. } = &mut self.items[row] {
            response.clone_into(text);
            if matches!(
                stored,
                Item::AssistantOutput {
                    phase: AssistantOutputPhase::Final,
                    ..
                }
            ) {
                *phase = AssistantOutputPhase::Final;
            }
        }
        self.transcript_measurements.invalidate();
        Some(row)
    }

    pub(super) fn merge_reconnect_footer(
        &mut self,
        range: std::ops::Range<usize>,
        reply: &Item,
        stored: &response_stats::ResponseStats,
    ) -> Option<usize> {
        let end = range.end;
        let reply = self.reconnect_assistant_match(range, reply.assistant_text()?)?;
        let row = (reply + 1..end)
            .take_while(|&index| self.items[index].assistant_text().is_none())
            .find(|&index| matches!(self.items[index], Item::ResponseStats(_)))?;
        if let Item::ResponseStats(existing) = &mut self.items[row] {
            existing.merge_history(stored.clone());
        }
        Some(row)
    }

    fn reconnect_assistant_match(
        &self,
        range: std::ops::Range<usize>,
        response: &str,
    ) -> Option<usize> {
        let reconnect = self.disconnected_output.as_ref()?;
        range.rev().find(|&index| {
            matches!(&self.items[index], Item::AssistantOutput { stream_id: Some(id), text, .. }
                if reconnect.live_streams.contains(id) && !text.is_empty() && response.starts_with(text.as_str()))
        })
    }

    pub(super) fn assistant_output_item(&self, text: String) -> Item {
        match &self.live_assistant_output {
            Some(output) => Item::AssistantOutput {
                text,
                phase: AssistantOutputPhase::Pending,
                stream_id: Some(output.id.clone()),
            },
            None => Item::Assistant(text),
        }
    }

    pub(super) fn close_assistant_output(&mut self, id: Option<&str>) {
        if self
            .live_assistant_output
            .as_ref()
            .is_some_and(|output| Some(output.id.as_str()) == id)
        {
            self.flush_streaming();
            if let Some(output) = &mut self.live_assistant_output {
                output.closed = true;
            }
        }
    }

    pub(super) fn continue_after_closed_output(&mut self) {
        if self
            .live_assistant_output
            .as_ref()
            .is_some_and(|output| output.closed)
        {
            self.settle_assistant_output(AssistantOutputPhase::Update);
        }
    }

    pub(super) fn settle_idle_output(&mut self) {
        if self
            .live_assistant_output
            .as_ref()
            .is_some_and(|output| !output.closed)
        {
            self.settle_assistant_output(AssistantOutputPhase::Update);
        }
    }

    pub(super) fn settle_assistant_output(&mut self, phase: AssistantOutputPhase) {
        self.flush_streaming();
        let Some(output) = self.live_assistant_output.take() else {
            return;
        };
        let phase = if phase == AssistantOutputPhase::Final && !output.closed {
            AssistantOutputPhase::Update
        } else {
            phase
        };
        for item in self
            .items
            .iter_mut()
            .rev()
            .take_while(|item| !matches!(item, Item::User(_)))
        {
            if let Item::AssistantOutput {
                phase: current,
                stream_id: Some(id),
                ..
            } = item
                && *id == output.id
                && *current == AssistantOutputPhase::Pending
            {
                *current = phase;
            }
        }
        self.transcript_measurements.invalidate();
    }

    pub(super) fn replace_assistant_output(&mut self, id: Option<&str>, text: &str) {
        let Some(id) = id else { return };
        if let Some(index) = self.assistant_output_index(id)
            && let Item::AssistantOutput { text: existing, .. } = &mut self.items[index]
        {
            existing.clear();
            existing.push_str(text);
            self.transcript_measurements.invalidate();
            return;
        }
        let live = self
            .live_assistant_output
            .as_ref()
            .is_some_and(|output| output.id == id && !output.closed);
        if live {
            self.streaming_text.clear();
            self.streaming_text.push_str(text);
            self.text_reveal.snap(text.len());
            self.transcript_measurements.invalidate();
        } else if !text.is_empty() {
            self.append_assistant_delta(text, Some(id));
        }
    }

    fn assistant_output_index(&self, id: &str) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, item)| !matches!(item, Item::User(_)))
            .find_map(|(index, item)| {
                matches!(item, Item::AssistantOutput {
                stream_id: Some(candidate), ..
            } if candidate == id)
                .then_some(index)
            })
    }

    pub(super) fn flush_streaming(&mut self) {
        if let Some(output) = &mut self.disconnected_output
            && matches!(output.text, Some(DisconnectedText::Buffered))
        {
            output.text = None;
        }
        let text = std::mem::take(&mut self.streaming_text);
        self.text_reveal.snap(0);
        if text.is_empty() || (self.live_assistant_output.is_none() && text.trim().is_empty()) {
            return;
        }
        if let Some(output) = &self.live_assistant_output
            && let Some(index) = self.assistant_output_index(&output.id)
            && let Item::AssistantOutput { text: anchored, .. } = &mut self.items[index]
        {
            anchored.push_str(&text);
        } else {
            let item = self.assistant_output_item(text);
            self.items.push(item);
        }
        self.transcript_measurements.invalidate();
    }

    pub(super) fn flush_reasoning(&mut self) {
        if let Some(output) = &mut self.disconnected_output {
            output.reasoning = false;
        }
        let reasoning = std::mem::take(&mut self.streaming_reasoning);
        if !reasoning.trim().is_empty() {
            self.transcript_measurements.invalidate();
            self.items.push(Item::Reasoning(reasoning));
        }
    }

    pub(super) fn recover(&mut self, response: &str) {
        self.transcript_measurements.invalidate();
        if self.streaming_text == response {
            return;
        }
        if !self.streaming_text.is_empty() && response.starts_with(&self.streaming_text) {
            self.streaming_text = response.to_string();
            return;
        }
        if self.reconcile_settled_assistant(response, self.items.len(), None) {
            return;
        }

        self.flush_reasoning();
        self.flush_streaming();
        self.items.push(Item::Assistant(response.to_string()));
    }

    fn reconcile_settled_assistant(
        &mut self,
        response: &str,
        before: usize,
        old_stream: Option<&str>,
    ) -> bool {
        let latest = self.items[..before]
            .iter()
            .enumerate()
            .rev()
            // A prompt or an automatic wake starts a new reply.
            .take_while(|(_, item)| !matches!(item, Item::User(_) | Item::Wake(_)))
            .find(|(_, item)| {
                item.assistant_text()
                    .is_some_and(|text| !text.trim().is_empty())
            });
        if let Some((index, item)) = latest {
            if item.assistant_text() == Some(response) {
                return true;
            }
            let text = match &mut self.items[index] {
                Item::Assistant(text) => Some(text),
                Item::AssistantOutput {
                    text, stream_id, ..
                } if stream_id.is_none() || stream_id.as_deref() == old_stream => Some(text),
                _ => None,
            };
            if let Some(text) = text
                && response.starts_with(text.as_str())
            {
                *text = response.to_string();
                return true;
            }
        }

        false
    }

    pub(super) fn recover_history_assistant(&mut self, response: &jcode_sdk::HistoryMessage) {
        self.recover_response(&response.content);
        if response.response_stats.is_none() {
            return;
        }
        self.flush_streaming();
        self.mark_history_assistant_final(&response.content, self.items.len());
    }

    pub(super) fn recover_settled_history_assistant(
        &mut self,
        response: Option<&jcode_sdk::HistoryMessage>,
        before: usize,
    ) -> usize {
        // A newly discovered boundary closes output we already had when the
        // stream disconnected, not a new output started during the retry.
        let (before, old_stream) = if before == self.items.len() {
            let old_stream = self.settle_disconnected_output();
            (self.items.len(), old_stream)
        } else {
            let old_stream = match &self.disconnected_output {
                Some(DisconnectedOutput {
                    text: Some(DisconnectedText::Stream(id)),
                    ..
                }) => Some(id.clone()),
                _ => None,
            };
            (before, old_stream)
        };
        let Some(response) = response else {
            return before;
        };
        self.transcript_measurements.invalidate();
        let final_reply = response.response_stats.is_some();
        if !self.reconcile_settled_assistant(&response.content, before, old_stream.as_deref()) {
            self.insert_transcript_item(
                before,
                Item::history_assistant(response.content.clone(), final_reply),
            );
            return before + 1;
        } else if final_reply {
            self.mark_history_assistant_final(&response.content, before);
        }
        before
    }

    fn settle_disconnected_output(&mut self) -> Option<String> {
        let output = self.disconnected_output.take()?;
        if output.reasoning {
            self.flush_reasoning();
        }
        let current_id = self
            .live_assistant_output
            .as_ref()
            .map(|output| output.id.as_str());
        match output.text {
            Some(DisconnectedText::Buffered) if current_id.is_none() => self.flush_streaming(),
            Some(DisconnectedText::Stream(id)) => {
                if current_id == Some(id.as_str()) {
                    self.settle_assistant_output(AssistantOutputPhase::Update);
                }
                return Some(id);
            }
            _ => {}
        }
        None
    }

    fn mark_history_assistant_final(&mut self, response: &str, before: usize) {
        if let Some(item) = self.items[..before]
            .iter_mut()
            .rev()
            .take_while(|item| !matches!(item, Item::User(_) | Item::Wake(_)))
            .find(|item| item.assistant_text() == Some(response))
        {
            match item {
                Item::AssistantOutput { phase, .. } => *phase = AssistantOutputPhase::Final,
                Item::Assistant(text) => {
                    *item = Item::history_assistant(std::mem::take(text), true)
                }
                _ => {}
            }
        }
    }
}
