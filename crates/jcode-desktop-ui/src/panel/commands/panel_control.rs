//! Semantic data exposed by Desktop control, independent of painted pixels.
use super::*;
use serde_json::Value;

// Unlike serde_json::json!, this does not unwrap the result of a custom Serialize impl.
macro_rules! state_object {
    ($($key:literal: $value:expr),* $(,)?) => {
        (|| -> serde_json::Result<Value> {
            Ok(Value::Object([
                $(($key.into(), serde_json::to_value(&$value)?)),*
            ].into_iter().collect()))
        })()
    };
}

impl Panel {
    /// Whether the card an `<request>:<question>:<option>` selector names is an
    /// approval only a person may answer, never automation.
    pub(crate) fn ask_needs_human(&self, selector: &str) -> bool {
        let request = selector.rsplitn(3, ':').nth(2);
        self.ask_card.as_ref().is_some_and(|card| {
            Some(card.request_id.as_str()) == request && card.kind.is_human_approval()
        })
    }

    pub(crate) fn control_click_ask(
        &mut self,
        selector: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((prefix, option)) = selector.rsplit_once(':') else {
            return false;
        };
        let Some((request, question)) = prefix.rsplit_once(':') else {
            return false;
        };
        let (Ok(question), Ok(option)) = (question.parse::<usize>(), option.parse::<usize>())
        else {
            return false;
        };
        let Some(card) = self.ask_card.as_mut() else {
            return false;
        };
        if card.request_id != request
            || card.submitting()
            || card.cursor_question != question
            || card
                .questions
                .get(question)
                .is_none_or(|q| option >= q.options.len())
        {
            return false;
        }
        card.cursor_option = option;
        card.toggle(question, option);
        window.focus(&self.focus_handle, cx);
        cx.notify();
        true
    }

    pub(crate) fn control_element_bounds(
        &self,
        selector: &str,
        window: &Window,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        let derived = self.transcript_derived.as_ref()?;
        if derived.key.items_revision != self.items.revision() {
            return None;
        }
        let viewport = self.transcript_list.viewport_bounds();
        let window_bounds = gpui::Bounds {
            origin: point(px(0.), px(0.)),
            size: window.viewport_size(),
        };
        let mut found = None;
        for (index, row) in derived
            .rows
            .iter()
            .enumerate()
            .skip(self.transcript_list.logical_scroll_top().item_ix)
        {
            let Some(bounds) = self.transcript_list.bounds_for_item(index) else {
                break;
            };
            if bounds.top() >= viewport.bottom() {
                break;
            }
            let item = match &row.source {
                TranscriptRowSource::Settled(index) => self.items.get(*index)?,
                TranscriptRowSource::Group(group) => self.items.get(group.header())?,
                TranscriptRowSource::Owned(item) => item.as_ref(),
            };
            let selected = selector.strip_prefix("tool:").is_some_and(
                |call_id| matches!(item, Item::Tool { call_id: id, .. } if id == call_id),
            ) || selector == format!("row:{}:{index}", self.items.revision());
            if selected && bounds.intersects(&viewport) && bounds.intersects(&window_bounds) {
                if found.is_some() {
                    return None;
                }
                found = Some(bounds.intersect(&viewport).intersect(&window_bounds));
            }
        }
        found
    }

    #[cfg(test)]
    pub(crate) fn control_test_ask(&mut self) {
        self.ask_card = Some(crate::panel::ask::AskCard::new(
            "request-1".into(),
            vec![jcode_sdk::AskQuestion {
                question: "Q?".into(),
                header: None,
                options: vec![
                    jcode_sdk::AskOption {
                        label: "A".into(),
                        description: None,
                    },
                    jcode_sdk::AskOption {
                        label: "B".into(),
                        description: None,
                    },
                ],
                multi_select: false,
                allow_other: false,
                approval: None,
            }],
        ));
    }

    #[cfg(test)]
    pub(crate) fn control_test_tool(&mut self) {
        *self.items = vec![Item::Tool {
            call_id: "call-1".into(),
            name: "read".into(),
            input: "{}".into(),
            output: "result".into(),
            done: true,
            error: None,
            ask: None,
        }];
    }
    pub(crate) fn control_toggle_tool(&mut self, call_id: &str, cx: &mut Context<Self>) -> bool {
        self.control_tool_disclosure(call_id, true, cx)
    }

    pub(crate) fn control_expand_tool(&mut self, call_id: &str, cx: &mut Context<Self>) -> bool {
        self.control_tool_disclosure(call_id, false, cx)
    }

    fn control_tool_disclosure(
        &mut self,
        call_id: &str,
        toggle: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut matches = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                Item::Tool {
                    call_id: id, name, ..
                } if id == call_id => Some((index, name)),
                _ => None,
            });
        let Some((index, name)) = matches.next() else {
            return false;
        };
        if matches.next().is_some() {
            return false;
        }
        let expanded = self.expanded_regions.contains(call_id)
            ^ (name == "agentgrep" && crate::config::display().show_agentgrep_output);
        let containing_group =
            self.transcript_derived(cx)
                .rows
                .iter()
                .find_map(|row| match &row.source {
                    TranscriptRowSource::Group(group) if group.children.contains(&index) => {
                        Some(group.as_ref().clone())
                    }
                    _ => None,
                });
        let closed_group = containing_group
            .map(|group| group.key(&self.items))
            .filter(|key| !self.expanded_regions.contains(key));
        if !expanded || (toggle && closed_group.is_none()) {
            self.toggle_region(call_id, cx);
        }
        if let Some(key) = closed_group {
            self.toggle_region(&key, cx);
        }
        true
    }

    pub(crate) fn control_state(&self, window: &Window, cx: &App) -> serde_json::Result<Value> {
        // Bounds refer to the last laid-out frame. Do not associate stale row
        // descriptors with a newer transcript after an event, before repaint.
        let visible = self
            .transcript_derived
            .as_ref()
            .filter(|derived| derived.key.items_revision == self.items.revision())
            .map(|derived| {
                let viewport = self.transcript_list.viewport_bounds();
                let window_bounds = gpui::Bounds {
                    origin: point(px(0.), px(0.)),
                    size: window.viewport_size(),
                };
                let mut visible = Vec::new();
                for (index, row) in derived
                    .rows
                    .iter()
                    .enumerate()
                    .skip(self.transcript_list.logical_scroll_top().item_ix)
                {
                    let Some(bounds) = self.transcript_list.bounds_for_item(index) else {
                        break;
                    };
                    if bounds.top() >= viewport.bottom() {
                        break;
                    }
                    if !bounds.intersects(&viewport) || !bounds.intersects(&window_bounds) {
                        continue;
                    }
                    let item = match &row.source {
                        TranscriptRowSource::Settled(index) => match self.items.get(*index) {
                            Some(item) => item,
                            None => continue,
                        },
                        TranscriptRowSource::Group(group) => match self.items.get(group.header()) {
                            Some(item) => item,
                            None => continue,
                        },
                        TranscriptRowSource::Owned(item) => item.as_ref(),
                    };
                    let selector = match item {
                        Item::Tool { call_id, .. } => format!("tool:{call_id}"),
                        _ => format!("row:{}:{index}", self.items.revision()),
                    };
                    let item = match item {
                        Item::Applet(id) => state_object! {"Applet": id}?,
                        item => serde_json::to_value(item)?,
                    };
                    visible.push(state_object! {"row": index, "selector": selector, "item": item}?);
                }
                Ok::<_, serde_json::Error>(visible)
            })
            .transpose()?;
        let ask = self.ask_card.as_ref().map(|card| {
            state_object! {
                "request_id": card.request_id,
                "tool_call_id": card.tool_call_id,
                "kind": card.kind,
                "requester_label": card.requester_label,
                "questions": card.questions,
                "chosen": card.chosen,
                "cursor_question": card.cursor_question,
                "cursor_option": card.cursor_option,
                "ux": card.ux_state(self.focus_handle.is_focused(window), window, cx),
                "other": card.other,
                "resized": self.ask_resize.requested_height().is_some(),
                "submitting": card.submitting(),
                "error": card.submit_error,
                "option_selectors": card.questions.get(card.cursor_question).map(|question| (0..question.options.len()).map(|option| format!("ask:{}:{}:{}", card.request_id, card.cursor_question, option)).collect::<Vec<_>>()).unwrap_or_default(),
            }
        }).transpose()?;
        let routing = state_object! {
            "chip": self.routing_chip.as_ref().map(|chip| serde_json::json!({
                "account": chip.account,
                "reason": chip.reason,
                "warnings": chip.warnings,
                "moved_from": chip.moved_from,
            })),
            "popover": self.routing_popover.as_ref().map(|popover| {
                popover
                    .rows(self.routing_chip.as_ref())
                    .into_iter()
                    .map(|row| row.text)
                    .collect::<Vec<_>>()
            }),
            "gate": self.routing_gate.as_ref().map(|gate| {
                let view = gate.view();
                serde_json::json!({
                    "gate_id": view.gate_id,
                    "reason": view.reason,
                    "rows": view.rows,
                    "cursor": view.cursor,
                    "submitting": view.submitting,
                    "wait_requested": view.wait_requested,
                    "confirmed_wait": view.confirmed_wait,
                    "limit": view.limit,
                    "error": view.error,
                })
            }),
        }?;
        let workers = self
            .swarm_workers
            .iter()
            .map(|worker| {
                state_object! {
                    "session_id": worker.session_id,
                    "name": worker.name,
                    "label": worker.row_title(),
                    "state": worker.state_label(),
                    "depth": worker.depth(),
                    "grant": worker.grant_text(),
                    "age_ms": worker.age_ms,
                    "meta": worker.meta,
                }
            })
            .collect::<serde_json::Result<Vec<_>>>()?;
        let scroll_proof = crate::fixture_control_targets::transcript_scroll_fixture()
            || crate::fixture_control_targets::context_overlay_fixture();
        let scroll_fixture = scroll_proof.then(|| {
            let position = self.transcript_list.logical_scroll_top();
            let viewport = self.transcript_list.viewport_bounds();
            let tool = self.swarm_scrolls.borrow().get("scroll-fixture").map(|h| (f32::from(h.offset().y), f32::from(h.max_offset().y)));
            serde_json::json!({
                "transcript": (position.item_ix, f32::from(position.offset_in_item)),
                "offset_y": f32::from(self.transcript_list.scroll_px_offset_for_scrollbar().y),
                "tool": tool,
                "prompt_height": self.transcript_list.bounds_for_item(1).map(|b| f32::from(b.size.height)),
                "pinned_prompt": self.offscreen_prompt,
                "pinned_prompt_expanded": self.expanded_pinned_prompt,
                "viewport_y": f32::from(viewport.origin.y),
                "viewport_height": f32::from(viewport.size.height),
            })
        });
        let picker_name = |kind| match kind {
            PickerKind::Model => "model",
            PickerKind::RoutePin => "route-pin",
            PickerKind::Effort => "effort",
            PickerKind::Mode => "mode",
            PickerKind::Context => "context",
        };
        let picker_trigger_focus = [PickerKind::Model, PickerKind::Effort, PickerKind::Context]
            .into_iter()
            .find(|kind| self.picker_triggers[*kind as usize].is_focused(window))
            .map(picker_name);
        state_object! {
            "scroll_fixture": scroll_fixture,
            "gallery_navigation": crate::fixture_control_targets::gallery_navigation().then(|| {
                let indices = self.session_image_indices();
                let position = self.transcript_list.logical_scroll_top();
                serde_json::json!({
                    "count": indices.len(),
                    "open": self.image_pane_open,
                    "selected": self.selected_session_image_index().and_then(|index| indices.binary_search(&index).ok()),
                    "focused": self.image_pane_focus.is_focused(window),
                    "preview": self.image_preview.is_some(),
                    "preview_label": self.image_preview.as_ref().and_then(|image| image.label.as_deref()),
                    "x": f32::from(self.image_pane_scroll.offset().x),
                    "max_x": f32::from(self.image_pane_scroll.max_offset().x),
                    "caret": self.input.read(cx).snapshot().selection_start,
                    "transcript": (position.item_ix, f32::from(position.offset_in_item)),
                })
            }),
            "session_id": self.session_id,
            "title": self.title.to_string(),
            "status": self.status,
            "background_jobs": self.background_jobs.control_state()?,
            "tab_activity": self.tab_ring().map(|ring| ring.mode.label()),
            "connection_phase": self.connection_phase,
            "model": self.model,
            "working_dir": self.working_dir,
            "provider": self.provider,
            "reasoning_effort": self.reasoning_effort,
            "pending_model": self.pending_model,
            "speed_mode": crate::fixture_control_targets::model_speed_picker().then(|| self.visible_speed()),
            "active_modes": self.mode_names(),
            "skill_advice": self.skill_suggestion.control_state(),
            "mode_rows": self.picker_search.as_ref().map_or_else(|| self.input.read(cx), |(_, search)| search.read(cx)).mode_rows_for_control(),
            "picker": self.picker_search.as_ref().map(|(kind, _)| picker_name(*kind)),
            "composer": self.input.read(cx).snapshot().content,
            "composer_fixture": scroll_proof.then(|| self.input.read(cx).composer_proof_state()),
            "soniox_fixture": crate::fixture_control_targets::voice_soniox()
                .then(|| self.input.read(cx).dictation_proof_state()),
            "fixture_side_question": crate::fixture_control_targets::draft_session().then(|| {
                self.side_question_card_opt().map(|card| serde_json::json!({
                    "question": card.question, "answer": card.answer, "working": card.is_working(),
                }))
            }).flatten(),
            "fixture_side_questions": crate::fixture_control_targets::side_questions()
                .then(|| self.side_question_control_state()),
            "composer_focus": self.input.read(cx).is_focused(window),
            "picker_trigger_focus": picker_trigger_focus,
            "swarm_trigger_focus": self.swarm_trigger_focus.is_focused(window),
            "loaded_transcript_items": &*self.items,
            "highlighted_transcript_items": self.control_highlight().map(|reveal| [*reveal.range.start(), *reveal.range.end()]),
            "visible_transcript_items": visible,
            "streaming_text": self.streaming_text,
            "streaming_reasoning": self.streaming_reasoning,
            "ask": ask,
            "routing": routing,
            "workers": workers,
            "workers_open": self.swarm_list_open,
            "expanded_regions": self.expanded_regions,
            "expanded_paste": crate::fixture_control_targets::enabled().then(|| self.expanded_paste()).flatten(),
        }
    }
}
