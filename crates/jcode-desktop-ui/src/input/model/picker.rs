//! Cached suggestion metadata and viewport-only model/command row rendering.
use super::*;
use crate::speed_icon;

pub(super) struct SuggestionsCache {
    content: SharedString,
    cursor: usize,
    revision: u64,
    minute: u64,
    completion: bool,
    rows: Arc<Vec<CommandSuggestion>>,
}

/// Height of a name-and-description row. Fixed, so a row is one line and a
/// list of them has the same height before and after it is measured.
const LEAN_ROW: f32 = 28.0;
/// How far past its edge a picker list lays rows out on the first frame. More
/// than any popup is tall, so every visible row is measured, not estimated.
const PICKER_OVERDRAW: f32 = 600.0;

/// What a name-and-description row shows after its name: the kind tag and the
/// description on one line. `None` for rows that are not plain text commands, skills or modes
/// (model, effort and speed rows lay themselves out).
pub(super) fn grid_description(row: &CommandSuggestion) -> Option<String> {
    if row.toggle.is_some()
        || row.action.is_some()
        || row.value.starts_with("/model ")
        || row.value.starts_with("/effort ")
        || crate::speed_icon::command_tier(&row.value).is_some()
    {
        return None;
    }
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let detail = row
        .detail
        .as_deref()
        .map(one_line)
        .filter(|d| !d.is_empty());
    let help = one_line(&row.help);
    let text = match (detail, help.is_empty()) {
        (Some(detail), false) => format!("{detail} · {help}"),
        (Some(detail), true) => detail,
        (None, _) => help,
    };
    (!text.is_empty()).then_some(text)
}

/// A row's background and name ink. Name-and-description rows lighten under
/// the selection and keep their ink; the others (models, efforts) still invert.
pub(super) fn row_paint(
    lean: bool,
    selected: bool,
    mode: bool,
    theme: &crate::theme::Palette,
) -> (gpui::Rgba, gpui::Rgba) {
    use crate::theme::Ink;
    match (lean, selected) {
        (true, true) => (crate::components::styles::selected_bg(), theme.TEXT),
        (true, false) => (
            theme.wash(Ink::Text, 0.0),
            if mode { theme.TEXT } else { theme.TEXT_DIM },
        ),
        (false, true) => (theme.TEXT, theme.BG),
        (false, false) => (theme.HEADER_BG, theme.TEXT_DIM),
    }
}

/// Choosing it replaces the rows under the pointer.
fn changes_the_list(action: &Action) -> bool {
    matches!(
        action,
        Action::Mcp
            | Action::McpBack
            | Action::McpServer(_)
            | Action::McpRun(_)
            | Action::McpSkill(_)
    )
}

/// The list a picker popup scrolls. It lays out far past its own height on the
/// first frame, so the popup is as tall then as it will ever be.
pub(super) fn picker_list() -> gpui::ListState {
    gpui::ListState::new(0, gpui::ListAlignment::Top, px(PICKER_OVERDRAW))
}

impl PromptInput {
    /// A picker accepts either its search argument or the full slash command.
    /// Both the rows and Enter must interpret that text identically.
    pub(super) fn command_content(&self) -> String {
        let Some(prefix) = self.picker_prefix else {
            return self.content.to_string();
        };
        let content = self.content.trim_start();
        let strip = |command: &str| {
            content
                .strip_prefix(command)
                .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        };
        let query = strip(prefix)
            .or_else(|| {
                (prefix == "/model"
                    && matches!(self.model_stage, model_stage::ModelStage::Efforts { .. }))
                .then(|| strip("/effort"))
                .flatten()
            })
            .unwrap_or(content);
        format!("{prefix} {}", query.trim_start())
    }

    pub(super) fn build_command_suggestions(&self) -> Vec<CommandSuggestion> {
        if !self.command_completion {
            return Vec::new();
        }
        if let Some(rows) = self.context_rows() {
            return rows;
        }
        let command_content = self.embedded_command_token().map_or_else(
            || self.command_content(),
            |(range, cursor)| self.content[range.start..cursor].to_owned(),
        );
        if !command_content.starts_with('/') || command_content.contains(['\n', '\r']) {
            return Vec::new();
        }
        let trimmed = command_content.trim_end();
        let first = trimmed.split_whitespace().next().unwrap_or_default();
        if first == "/speed" {
            let query = trimmed
                .strip_prefix("/speed")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            return self
                .speed_picker
                .iter()
                .flat_map(|picker| {
                    picker.options.iter().filter_map(|(tier, detail)| {
                        let value = crate::speed_icon::command_value(*tier);
                        value
                            .trim_start_matches("/speed ")
                            .contains(&query)
                            .then(|| CommandSuggestion {
                                value,
                                help: String::new(),
                                active_choice: *tier == picker.active,
                                detail: Some(detail.clone()),
                                header: None,
                                toggle: None,
                                context_action: None,
                                action: None,
                            })
                    })
                })
                .collect();
        }
        let now = model_menu::now_unix_secs();
        if first == "/mode" {
            let modes = mode_suggestions(
                trimmed,
                &self.command_skills,
                &self.current_modes,
                &self.mode_catalog,
                true,
            );
            if !modes.is_empty() || self.picker_prefix.is_some() {
                return modes;
            }
        }
        let mut suggestions = if first == "/model" {
            let query = trimmed.strip_prefix("/model").unwrap_or_default();
            self.model_stage_rows(query)
        } else {
            command_suggestions_with_efforts(
                &command_content,
                &self.command_models,
                EffortMenu {
                    ladder: Some(&self.effort_ladder),
                    current: self.current_effort.as_deref(),
                },
            )
        };
        if self.picker_prefix.is_none()
            && first.len() > 1
            && first != "/model"
            && (first != "/effort" || suggestions.is_empty())
            && !suggestions.iter().any(|row| row.value == trimmed)
            && let Some(help) = crate::commands::registered_command(first)
                .map(|command| command.help.to_owned())
                .or_else(|| {
                    self.command_skills.iter().find_map(|(name, help)| {
                        (first.strip_prefix('/') == Some(name)).then(|| help.clone())
                    })
                })
        {
            suggestions.insert(
                0,
                CommandSuggestion {
                    value: trimmed.to_owned(),
                    help,
                    active_choice: false,
                    detail: None,
                    header: None,
                    toggle: None,
                    context_action: None,
                    action: None,
                },
            );
        }
        if self.picker_prefix.is_none()
            && trimmed.starts_with('/')
            && !trimmed.contains(char::is_whitespace)
        {
            let query = trimmed.to_ascii_lowercase();
            for (name, description) in &self.command_skills {
                let value = format!("/{name}");
                if value.to_ascii_lowercase().starts_with(&query)
                    && !suggestions.iter().any(|row| row.value == value)
                {
                    suggestions.push(CommandSuggestion {
                        value,
                        help: description.clone(),
                        active_choice: false,
                        detail: Some(
                            match (
                                crate::mode_catalog::is_mode(name, self.mode_catalog.get(name)),
                                self.current_modes.iter().any(|active| active == name),
                            ) {
                                (true, true) => "Active mode",
                                (true, false) => "Mode",
                                (false, true) => "Active skill",
                                (false, false) => "Skill",
                            }
                            .into(),
                        ),
                        header: None,
                        toggle: None,
                        context_action: None,
                        action: None,
                    });
                }
            }
            if trimmed != "/model" && trimmed != "/effort" {
                suggestions.sort_by_key(|row| {
                    let value = row.value.to_ascii_lowercase();
                    (value != query, !value.starts_with(&query))
                });
            }
        }
        suggestions
            .into_iter()
            .filter(|row| !crate::commands::is_fork_hidden(&row.value))
            .map(|mut suggestion| {
                if self.picker_prefix != Some("/model")
                    && let Some(model) = suggestion.value.strip_prefix("/model ")
                {
                    suggestion.detail = Some(
                        self.model_details
                            .get(model)
                            .map(|details| details.label(now))
                            .unwrap_or_else(|| model_menu::usage_label(None, now)),
                    );
                }
                suggestion
            })
            .collect()
    }

    pub(super) fn embedded_command_token(&self) -> Option<(Range<usize>, usize)> {
        if self.picker_prefix.is_some() || self.content.starts_with('/') {
            return None;
        }
        let (start, cursor) =
            jcode_slash_command::active_token_before_cursor(&self.content, self.sel.cursor())?;
        if self.content[..start].trim().is_empty() {
            return None;
        }
        let end = self.content[cursor..]
            .find(char::is_whitespace)
            .map_or(self.content.len(), |offset| cursor + offset);
        Some((start..end, cursor))
    }

    pub(super) fn toggle_model_group(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.expanded_model_groups.remove(&key) {
            self.expanded_model_groups.insert(key.clone());
        }
        self.suggestions_revision += 1;
        // Keep focus on the disclosure when rows appear or disappear above it.
        if let Some(index) = self
            .command_suggestions()
            .iter()
            .position(|row| row.toggle.as_ref() == Some(&key))
        {
            self.command_selection = index;
            self.reveal_command(index);
        }
        cx.notify();
    }

    /// Run what Enter or a click on a picker row means.
    pub(super) fn run_stage_step(
        &mut self,
        step: model_stage::StageStep,
        queued: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match step {
            model_stage::StageStep::Goto(stage) => self.go_to_model_stage(stage, cx),
            model_stage::StageStep::ToggleHidden(spec) => self.toggle_model_hidden(&spec, cx),
            model_stage::StageStep::ShowAll => {
                let mut hidden = crate::config::hidden_models();
                if self
                    .command_models
                    .iter()
                    .any(|model| hidden.contains(model))
                {
                    hidden.retain(|model| !self.command_models.contains(model));
                } else {
                    hidden.extend(self.command_models.iter().cloned());
                }
                if let Err(error) = crate::config::set_hidden_models(&hidden) {
                    self.set_transient_notice(format!("Could not save hidden models: {error}"), cx);
                } else {
                    self.suggestions_revision += 1;
                    cx.notify();
                }
            }
            model_stage::StageStep::Submit(command) => {
                self.submit_command(command, queued, window, cx)
            }
        }
    }

    pub(super) fn reset_model_groups_after_exit(&mut self) {
        if self.picker_prefix == Some("/model") {
            return;
        }
        let content = self.content.trim_start();
        if content.contains('\n') || !(content == "/model" || content.starts_with("/model ")) {
            self.expanded_model_groups.clear();
            self.model_stage = Default::default();
            self.picker_effort = None;
            self.suggestions_revision += 1;
        }
    }

    /// Rows for whichever step of the two-step model picker is showing.
    pub(super) fn model_stage_rows(&self, query: &str) -> Vec<CommandSuggestion> {
        match &self.model_stage {
            model_stage::ModelStage::Models => self.model_rows(query),
            model_stage::ModelStage::Efforts { model } => self.effort_rows(model, query),
            model_stage::ModelStage::Manage => self.manage_rows(query),
        }
    }

    /// The route the active session is on, which stays listed even if hidden.
    pub(super) fn current_route(&self) -> Option<&str> {
        model_menu::current_spec(
            self.current_model_spec()
                .as_deref()
                .or(self.current_model.as_deref()),
            &self.command_models,
            &self.model_details,
        )
    }

    /// The account (`provider:label`) and icon of the route `model` names:
    /// the exact picker row, or the one route that serves the bare model.
    pub(crate) fn chosen_route_account(&self, model: &str) -> Option<(String, Option<String>)> {
        let spec =
            model_menu::current_spec(Some(model), &self.command_models, &self.model_details)?;
        let route = self.model_details.get(spec)?;
        Some((route.account.clone()?, route.icon.clone()))
    }

    /// Step one: visible routes, grouped and ranked. A model with reasoning
    /// levels opens step two instead of switching.
    fn model_rows(&self, query: &str) -> Vec<CommandSuggestion> {
        let current = self.current_route();
        let serving = self
            .current_model_spec()
            .or_else(|| self.current_model.clone());
        let hidden: Vec<String> = crate::config::hidden_models()
            .into_iter()
            .filter(|hidden| Some(hidden.as_str()) != current)
            .collect();
        let mut models = model_stage::visible_models(&self.command_models, &hidden);
        if self.model_two_pane() && self.model_sources.favorites() {
            let favorites = crate::config::favorite_models();
            models.retain(|model| favorites.contains(model));
        }
        // A source picked in the Sources pane narrows the list to its group,
        // fully expanded. Its header is pinned above the list instead.
        let source = self
            .model_two_pane()
            .then(|| self.model_sources.group())
            .flatten();
        let (models, expanded) = match source {
            Some(key) => {
                let models: Vec<String> = models
                    .into_iter()
                    .filter(|model| model_menu::group_key(model, &self.model_details) == key)
                    .collect();
                let mut expanded = self.expanded_model_groups.clone();
                expanded.insert(key.to_owned());
                (models, std::borrow::Cow::Owned(expanded))
            }
            None if self.model_two_pane() && self.model_sources.favorites() => {
                let expanded = models
                    .iter()
                    .map(|model| model_menu::group_key(model, &self.model_details))
                    .collect();
                (models, std::borrow::Cow::Owned(expanded))
            }
            None => (
                models,
                std::borrow::Cow::Borrowed(&self.expanded_model_groups),
            ),
        };
        let searching = !query.trim().is_empty();
        let mut rows: Vec<CommandSuggestion> = model_menu::grouped_rows(
            &models,
            &self.model_details,
            serving.as_deref(),
            self.current_account.as_deref(),
            &expanded,
            query,
        )
        .into_iter()
        .filter(|row| source.is_none() || row.toggle.is_none())
        .map(|row| {
            let active_choice = row
                .value
                .strip_prefix("/model ")
                .is_some_and(|spec| Some(spec) == current);
            // Enter switches model and effort together: the row carries the
            // level picked with the effort keys (or the one in force).
            let action = row.value.strip_prefix("/model ").map(|spec| {
                model_stage::StageStep::Submit(match self.row_effort(spec) {
                    Some(effort) => {
                        format!("/model {spec}{}{effort}", model_stage::EFFORT_FLAG)
                    }
                    None => format!("/model {spec}"),
                })
            });
            CommandSuggestion {
                value: row.value,
                help: String::new(),
                active_choice,
                detail: None,
                header: row.header.filter(|_| source.is_none()),
                toggle: row.toggle,
                action,
                context_action: None,
            }
        })
        .collect();
        if !searching && !self.select_model_only && !self.model_two_pane() {
            rows.push(CommandSuggestion {
                value: "Filter models".into(),
                active_choice: false,
                help: match hidden.len() {
                    0 => String::new(),
                    count => format!("{count} hidden"),
                },
                detail: None,
                header: None,
                toggle: None,
                context_action: None,
                action: Some(model_stage::StageStep::Goto(
                    model_stage::ModelStage::Manage,
                )),
            });
        }
        rows
    }

    #[cfg(test)]
    pub(crate) fn model_group_headers_for_test(&self) -> Vec<String> {
        self.model_rows("")
            .into_iter()
            .filter_map(|row| row.header)
            .collect()
    }

    /// Levels offered on a model row. `swarm` is a Jcode sentinel, not
    /// something the model accepts, so it is not a reasoning choice here.
    pub(super) fn picker_efforts(&self, spec: &str) -> Vec<&'static str> {
        if self.select_model_only {
            return Vec::new();
        }
        model_stage::model_efforts(spec, &self.model_details)
            .into_iter()
            .filter(|effort| !effort.starts_with("swarm"))
            .collect()
    }

    /// The level a switch to `spec` would use: the one picked in the menu,
    /// else the one in force, clamped to what `spec` accepts. `None` when
    /// neither is known, so the switch keeps the model's own default.
    pub(super) fn row_effort(&self, spec: &str) -> Option<&'static str> {
        let wanted = self
            .picker_effort
            .as_deref()
            .or(self.current_effort.as_deref())?;
        model_stage::preferred_effort(&self.picker_efforts(spec), Some(wanted))
    }

    /// The model row under the highlight, if the menu is on its model step.
    fn selected_model_row(&self) -> Option<String> {
        if self.model_stage != model_stage::ModelStage::Models {
            return None;
        }
        self.command_suggestions()
            .get(self.command_selection)
            .and_then(|row| row.value.strip_prefix("/model "))
            .map(str::to_owned)
    }

    /// Step the highlighted model's level. True when the menu used the key.
    pub(super) fn step_picker_effort(&mut self, direction: i8, cx: &mut Context<Self>) -> bool {
        let Some(spec) = self.selected_model_row() else {
            return false;
        };
        let ladder = self.picker_efforts(&spec);
        if ladder.is_empty() {
            return false;
        }
        let current = self.row_effort(&spec);
        if let Some(next) = crate::effort::step(&ladder, current, direction) {
            self.set_picker_effort(next, cx);
        }
        true
    }

    pub(crate) fn set_picker_effort(&mut self, effort: &str, cx: &mut Context<Self>) {
        if self.picker_effort.as_deref() != Some(effort) {
            self.picker_effort = Some(effort.to_owned());
            self.suggestions_revision += 1;
            cx.notify();
        }
    }

    fn row_speed(&self, spec: &str) -> SpeedMode {
        if self.current_route() == Some(spec) {
            self.speed_picker
                .as_ref()
                .map_or(SpeedMode::Standard, |picker| picker.active)
        } else {
            SpeedMode::Standard
        }
    }

    fn row_speed_detail(&self, spec: &str, mode: SpeedMode) -> Option<String> {
        if self.current_route() == Some(spec) {
            return self
                .speed_picker
                .as_ref()?
                .options
                .iter()
                .find(|(tier, _)| *tier == mode)
                .map(|(_, detail)| detail.clone());
        }
        let options = &self.model_details.get(spec)?.speed_options;
        speed_icon::offered(options, mode).then(|| {
            let reason = options
                .iter()
                .find(|option| option.mode == mode)
                .and_then(|option| option.reason.as_deref())
                .unwrap_or_default();
            format!("{} {reason}", speed_icon::quota(mode))
        })
    }

    fn choose_row_speed(&self, spec: &str, mode: SpeedMode, cx: &mut Context<Self>) {
        if self.submission_enabled
            && !self.queue_editor
            && let Some(choose) = &self.on_model_speed
        {
            choose(
                ModelSpeedChoice {
                    spec,
                    effort: self.row_effort(spec),
                    current: self.current_route() == Some(spec),
                    mode,
                },
                cx,
            );
        }
    }

    pub(super) fn step_picker_speed(&self, direction: i8, cx: &mut Context<Self>) {
        let Some(spec) = self.selected_model_row() else {
            return;
        };
        let modes: Vec<_> = std::iter::once(SpeedMode::Standard)
            .chain(
                speed_icon::ACCELERATED
                    .into_iter()
                    .filter(|mode| self.row_speed_detail(&spec, *mode).is_some()),
            )
            .collect();
        let current = modes
            .iter()
            .position(|mode| *mode == self.row_speed(&spec))
            .unwrap_or(0);
        if let Some(next) = current
            .checked_add_signed(isize::from(direction))
            .and_then(|index| modes.get(index))
        {
            self.choose_row_speed(&spec, *next, cx);
        }
    }

    /// Step two: only the levels this model supports.
    fn effort_rows(&self, model: &str, query: &str) -> Vec<CommandSuggestion> {
        let query = query.trim().to_ascii_lowercase();
        let on_current_model = self.current_route() == Some(model);
        self.picker_efforts(model)
            .into_iter()
            .filter(|effort| query.is_empty() || effort.contains(&query))
            .enumerate()
            .map(|(index, effort)| CommandSuggestion {
                value: format!("/effort {effort}"),
                help: String::new(),
                active_choice: on_current_model && self.current_effort.as_deref() == Some(effort),
                detail: None,
                header: (index == 0)
                    .then(|| model_stage::effort_header(model, &self.model_details)),
                toggle: None,
                context_action: None,
                action: self.model_stage.pick_effort(effort),
            })
            .collect()
    }

    /// Every route, hidden or not, each flipping its visibility on Enter.
    fn manage_rows(&self, query: &str) -> Vec<CommandSuggestion> {
        let hidden = crate::config::hidden_models();
        let open: HashSet<String> = self
            .command_models
            .iter()
            .map(|model| model_menu::group_key(model, &self.model_details))
            .collect();
        let serving = self
            .current_model_spec()
            .or_else(|| self.current_model.clone());
        let mut rows: Vec<CommandSuggestion> = model_menu::grouped_rows(
            &self.command_models,
            &self.model_details,
            serving.as_deref(),
            self.current_account.as_deref(),
            &open,
            query,
        )
        .into_iter()
        .filter_map(|row| {
            let spec = row.value.strip_prefix("/model ")?.to_string();
            Some(CommandSuggestion {
                active_choice: false,
                help: if hidden.contains(&spec) {
                    "Hidden".into()
                } else {
                    "Shown".into()
                },
                action: Some(model_stage::StageStep::ToggleHidden(spec)),
                value: row.value,
                detail: None,
                header: row.header,
                toggle: None,
                context_action: None,
            })
        })
        .collect();
        if query.trim().is_empty() {
            rows.insert(
                0,
                CommandSuggestion {
                    value: "Show all models".into(),
                    help: String::new(),
                    active_choice: false,
                    detail: None,
                    header: None,
                    toggle: None,
                    context_action: None,
                    action: Some(model_stage::StageStep::ShowAll),
                },
            );
        }
        rows
    }

    /// Move between picker steps, keeping the highlight sensible: step two
    /// opens on the level the model will use, and going back lands on the
    /// model that was open.
    pub(super) fn go_to_model_stage(
        &mut self,
        stage: model_stage::ModelStage,
        cx: &mut Context<Self>,
    ) {
        let from = std::mem::replace(&mut self.model_stage, stage);
        self.suggestions_revision += 1;
        self.set_content(
            if self.picker_prefix.is_some() {
                String::new()
            } else {
                "/model ".into()
            },
            cx,
        );
        let target = match &self.model_stage {
            model_stage::ModelStage::Efforts { model } => {
                let ladder = self.picker_efforts(model);
                let on_current = self.current_route() == Some(model.as_str());
                let current = on_current
                    .then_some(self.current_effort.as_deref())
                    .flatten();
                model_stage::preferred_effort(&ladder, current)
                    .map(|effort| format!("/effort {effort}"))
            }
            _ => match from {
                model_stage::ModelStage::Efforts { model } => Some(format!("/model {model}")),
                _ => None,
            },
        };
        if let Some(index) = target.and_then(|target| {
            self.command_suggestions()
                .iter()
                .position(|row| row.value == target)
        }) {
            self.command_selection = index;
            self.reveal_command(index);
        }
        cx.notify();
    }

    /// Esc inside the picker: one step back, or false when it should close.
    pub(super) fn model_stage_back(&mut self, cx: &mut Context<Self>) -> bool {
        match self.model_stage.back() {
            Some(previous) => {
                self.go_to_model_stage(previous, cx);
                true
            }
            None => false,
        }
    }

    /// Flip whether `spec` is hidden and persist it. The highlight stays put.
    pub(super) fn toggle_model_hidden(&mut self, spec: &str, cx: &mut Context<Self>) {
        let next = model_stage::toggled(&crate::config::hidden_models(), spec);
        if let Err(error) = crate::config::set_hidden_models(&next) {
            self.set_transient_notice(format!("Could not save hidden models: {error}"), cx);
            return;
        }
        self.suggestions_revision += 1;
        cx.notify();
    }

    fn toggle_model_favorite(&mut self, spec: &str, cx: &mut Context<Self>) {
        let next = model_stage::toggled(&crate::config::favorite_models(), spec);
        if let Err(error) = crate::config::set_favorite_models(&next) {
            self.set_transient_notice(format!("Could not save favorite models: {error}"), cx);
            return;
        }
        self.suggestions_revision += 1;
        cx.notify();
    }

    pub(super) fn reveal_command(&self, index: usize) {
        if self.command_scroll.bounds_for_item(index).is_some() {
            self.command_scroll.scroll_to_reveal_item(index);
        } else {
            // A distant item's estimated height is not its measured height.
            // Anchor by identity instead of an estimated pixel bottom, which
            // can leave the selected row just outside the virtual viewport.
            self.command_scroll.scroll_to(gpui::ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
    }

    pub(super) fn accept_context_row(
        &mut self,
        alternate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let standalone = self.standalone_context();
        if !standalone && self.mention_token().is_none() {
            return false;
        }
        let selected = self
            .command_suggestions()
            .get(self.command_selection)
            .and_then(|row| row.context_action.clone());
        if let Some(action) = selected {
            self.apply_context_action(action, alternate, window, cx);
            true
        } else {
            standalone
                || (self.mention_token().is_some() && self.current_command_menu_close().is_none())
        }
    }

    pub(super) fn alternate_context(
        &mut self,
        _: &AlternateContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accept_context_row(true, window, cx) {
            cx.propagate();
        }
    }

    /// → on the MCP row opens it, as Enter does.
    pub(super) fn enter_selected_mcp(&mut self, cx: &mut Context<Self>) -> bool {
        match self
            .command_suggestions()
            .get(self.command_selection)
            .and_then(|r| r.context_action.clone())
        {
            Some(Action::Mcp) => self.open_mcp(None, cx),
            Some(Action::McpServer(name)) => self.open_mcp(Some(name), cx),
            _ => false,
        }
    }

    /// Hover changes selection, not the catalog. Retain rows across repaints and
    /// refresh relative usage labels on the next interaction after a minute.
    pub(super) fn command_suggestions(&self) -> Arc<Vec<CommandSuggestion>> {
        if self.current_command_menu_close().is_some() {
            return Arc::new(Vec::new());
        }
        let minute = model_menu::now_unix_secs() / 60;
        let mut cache = self.suggestions_cache.borrow_mut();
        if let Some(cached) = cache.as_ref()
            && cached.content == self.content
            && cached.cursor == self.sel.cursor()
            && cached.revision == self.suggestions_revision
            && cached.minute == minute
            && cached.completion == self.command_completion
        {
            return cached.rows.clone();
        }
        let rows = Arc::new(self.build_command_suggestions());
        // Metadata updates must not reset an independently scrolled menu. Only
        // changed identities/order or row geometry require fresh measurements.
        let same_layout = cache.as_ref().is_some_and(|old| {
            old.rows.len() == rows.len()
                && old.rows.iter().zip(rows.iter()).all(|(a, b)| {
                    a.value == b.value
                        && a.header == b.header
                        && a.detail.is_some() == b.detail.is_some()
                })
        });
        if !same_layout {
            self.command_scroll
                .reset_with_uniform_height(rows.len(), px(48.));
        }
        *cache = Some(SuggestionsCache {
            content: self.content.clone(),
            cursor: self.sel.cursor(),
            revision: self.suggestions_revision,
            minute,
            completion: self.command_completion,
            rows: rows.clone(),
        });
        rows
    }

    pub(super) fn render_command_row(
        &self,
        index: usize,
        suggestion: CommandSuggestion,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let row_width = self
            .composer_bounds
            .get()
            .map_or(window.viewport_size().width, |bounds| bounds.size.width);
        let compact = row_width < px(430.);
        let skill_row = matches!(
            suggestion.context_action,
            Some(
                Action::Skill(_)
                    | Action::Mcp
                    | Action::McpTool(_)
                    | Action::McpSkill(_)
                    | Action::McpNotice
            )
        );
        let grid_help = (!skill_row)
            .then(|| grid_description(&suggestion))
            .flatten();
        let grid = grid_help.is_some();
        let is_toggle = suggestion.toggle.is_some();
        let selected = index == self.command_selection;
        let active_choice = suggestion.active_choice;
        let model = suggestion.value.strip_prefix("/model ");
        let mode = suggestion.value.strip_prefix("/mode ");
        let speed = crate::speed_icon::command_tier(&suggestion.value);
        // Name-and-description rows (modes, skills, tools, commands): one fixed
        // line, proportional type, and a selection that lightens the row
        // instead of inverting it.
        let lean = grid || mode.is_some() || suggestion.context_action.is_some();
        let theme = Theme::global();
        let (fill, ink) = row_paint(lean, selected, mode.is_some(), theme);
        let opens_submenu = matches!(
            suggestion.context_action,
            Some(Action::Mcp | Action::McpServer(_))
        );
        let list_change = suggestion.context_action.clone().filter(changes_the_list);
        let draft_target = crate::fixture_control_targets::draft_session()
            .then(|| {
                model
                    .map(|spec| {
                        self.model_details
                            .get(spec)
                            .map_or(spec, |route| route.model.as_str())
                    })
                    .map(|model| format!("draft-model-row:{model}"))
                    .or_else(|| {
                        (suggestion.value == "/effort high").then(|| "draft-effort-high".to_owned())
                    })
            })
            .flatten();
        let active_mode =
            mode.is_some_and(|name| self.current_modes.iter().any(|active| active == name));
        let mode_icon = mode
            .map(|name| crate::mode_catalog::icon(name, self.mode_catalog.get(name)))
            .or_else(|| match suggestion.context_action.as_ref()? {
                Action::File(_) => Some(crate::mode_catalog::ModeIcon::Document),
                Action::Browse => Some(crate::mode_catalog::ModeIcon::Search),
                Action::Attach => Some(crate::mode_catalog::ModeIcon::Paperclip),
                Action::Mcp | Action::McpServer(_) | Action::McpRun(_) | Action::McpTool(_) => {
                    Some(crate::mode_catalog::ModeIcon::Plug)
                }
                Action::McpSkill(_) => Some(crate::mode_catalog::ModeIcon::Document),
                Action::McpNotice | Action::IncludeMcpSkill { .. } => None,
                Action::McpBack => Some(crate::mode_catalog::ModeIcon::ChevronLeft),
                Action::Skill(_) => None,
            });
        let mode_target = mode.map(str::to_owned);
        let logo_svg = provider_logo;
        // The row logo names the model's maker (OpenAI, Anthropic), never the
        // service it is routed through. The group header names that service.
        let logo = model.map(|model| {
            let title = model_menu::pretty_title(model, &self.model_details);
            div()
                .debug_selector(move || format!("model-picker-logo-{index}"))
                .child(logo_svg(
                    model_menu::model_logo(model, &self.model_details),
                    &title,
                    18.0,
                    ink,
                ))
        });
        let header = suggestion
            .header
            .clone()
            .map(|header| self.render_group_header(index, header, model, cx));
        // Effort rows lead with the drawn level mark (never a text glyph),
        // the same shape the composer pill paints.
        let effort_mark = suggestion
            .value
            .strip_prefix("/effort ")
            .filter(|_| model.is_none())
            .and_then(|effort| {
                let effort = effort.to_string();
                crate::effort_icon::picker_icon(&effort, 14.0).map(|icon| {
                    div()
                        .debug_selector(move || format!("effort-row-icon-{index}"))
                        .flex_none()
                        .child(icon)
                })
            });
        let stage_row = suggestion.action.is_some() && model.is_none();
        let visibility = match &suggestion.action {
            Some(model_stage::StageStep::ToggleHidden(spec)) => {
                Some(!crate::config::hidden_models().contains(spec))
            }
            Some(model_stage::StageStep::ShowAll) => {
                let hidden = crate::config::hidden_models();
                Some(
                    self.command_models
                        .iter()
                        .all(|model| !hidden.contains(model)),
                )
            }
            _ => None,
        };
        let label = if let Some(speed) = speed {
            crate::speed_icon::label(speed).into()
        } else {
            match (model, suggestion.value.strip_prefix("/effort ")) {
                (Some(model), _) => model_menu::pretty_title(model, &self.model_details),
                // Effort rows keep the level name beside the drawn mark: a
                // picker has no hover to hide it in.
                (None, Some(effort)) => effort_row_label(effort),
                _ => mode.unwrap_or(&suggestion.value).to_owned(),
            }
        };
        let speed_tooltip = speed.and(suggestion.detail.clone());
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .when(active_choice, |row| {
                row.debug_selector(move || format!("active-picker-choice-{index}"))
            })
            .children(header)
            .child(
                div()
                    .id(("slash-command", index))
                    .relative()
                    .children(visibility.and_then(|_| {
                        crate::fixture_control_targets::marker(
                            || format!("model-visibility:{}", model.unwrap_or("all")),
                            || None,
                        )
                    }))
                    .children(
                        draft_target
                            .and_then(|id| crate::fixture_control_targets::marker(|| id, || None)),
                    )
                    .debug_selector(move || {
                        if is_toggle {
                            format!("model-picker-toggle-{index}")
                        } else {
                            format!("slash-command-row-{index}")
                        }
                    })
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(compact && model.is_some(), |row| row.gap_1().px_2())
                    .when(lean, |row| {
                        row.gap_2()
                            .px_2()
                            .when(!skill_row, |row| row.h(px(LEAN_ROW)))
                            .when(skill_row, |row| row.min_h(px(LEAN_ROW)).py(px(3.)))
                            .rounded(crate::components::styles::Radius::SM)
                    })
                    .when(!lean && (!compact || model.is_none()), |row| {
                        row.gap_3().px_3()
                    })
                    .when(!lean, |row| {
                        row.py_1p5().rounded(crate::components::styles::Radius::SM)
                    })
                    .when(
                        model.is_some()
                            || speed.is_some()
                            || suggestion.value.starts_with("/effort "),
                        |row| {
                            row.border_1()
                                .border_color(match (active_choice, selected) {
                                    (true, true) => crate::theme::to_hsla(Theme::global().BG),
                                    (true, false) => crate::theme::to_hsla(Theme::global().TEXT),
                                    (false, _) => gpui::transparent_black(),
                                })
                        },
                    )
                    .bg(fill)
                    .when(!selected && lean, |row| {
                        row.hover(|style| style.bg(crate::components::styles::hover_bg()))
                    })
                    .when(!selected && !lean, |row| {
                        row.hover(|style| style.bg(Theme::global().INPUT_BG))
                    })
                    .text_size(px(if lean { 13.0 } else { 12.0 }))
                    .when(lean, |row| row.font_family(theme.FONT_UI))
                    .text_color(ink)
                    .cursor_pointer()
                    .when_some(speed_tooltip, |row, detail| {
                        row.tooltip(move |_, cx| {
                            cx.new(|_| crate::components::Tooltip::header_text(detail.clone()))
                                .into()
                        })
                    })
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.command_selection != index {
                            this.command_selection = index;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .when(!grid, |row| row.flex_1())
                            .when(grid, |row| row.max_w(relative(0.55)))
                            .when(compact && model.is_some(), |row| row.gap_1())
                            .when(!compact || model.is_none(), |row| row.gap_3())
                            .children(logo)
                            .children(effort_mark)
                            .children(speed.map(|tier| {
                                div()
                                    .flex_none()
                                    .debug_selector(move || format!("speed-picker-icon-{index}"))
                                    .child(crate::speed_icon::render(tier, 14., ink))
                            }))
                            .children(mode_icon.map(|icon| {
                                div()
                                    .debug_selector(move || {
                                        format!("mode-picker-icon-{}-{index}", icon.name())
                                    })
                                    .size(px(18.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon.render(
                                        16.0,
                                        if mode.is_some() {
                                            icon.tint(Theme::global())
                                        } else {
                                            ink
                                        },
                                    ))
                            }))
                            .font_family(
                                if model.is_some() || speed.is_some() || stage_row || lean {
                                    Theme::global().FONT_UI
                                } else {
                                    Theme::global().FONT_MONO
                                },
                            )
                            .text_color(ink)
                            .when(selected, |label| {
                                label
                                    .debug_selector(|| "picker-keyboard-focus".into())
                                    // A bolder name would push the description along.
                                    .when(!lean, |label| {
                                        label.font_weight(gpui::FontWeight::SEMIBOLD)
                                    })
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .debug_selector(move || format!("picker-name-{index}"))
                                            .min_w_0()
                                            .when(!skill_row, |el| el.truncate())
                                            .when(skill_row, |el| {
                                                el.whitespace_normal().line_height(px(16.))
                                            })
                                            .child(label),
                                    )
                                    .children(suggestion.detail.clone().filter(|_| !grid).map(
                                        |detail| {
                                            div()
                                                .debug_selector(move || {
                                                    format!("model-picker-detail-{index}")
                                                })
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(11.0))
                                                .font_weight(gpui::FontWeight::NORMAL)
                                                .text_color(if selected {
                                                    ink
                                                } else {
                                                    Theme::global().TEXT_FAINT
                                                })
                                                .child(detail)
                                        },
                                    )),
                            ),
                    )
                    .children(mode.filter(|_| skill_row).and_then(|name| {
                        let info = self.mode_catalog.get(name)?;
                        let origin = info.origin();
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .max_w(relative(0.45))
                                .text_size(px(11.))
                                .text_color(theme.OK)
                                .children(info.mode_phase(name, theme.OK))
                                .when(origin != "Skill", |el| {
                                    el.child(
                                        div()
                                            .debug_selector(move || {
                                                format!("picker-origin-{index}")
                                            })
                                            .rounded(crate::components::styles::Radius::SM)
                                            .bg(theme.TEXT_DIM.opacity(0.10))
                                            .px_1()
                                            .text_color(theme.TEXT_DIM)
                                            .child(origin.to_owned()),
                                    )
                                }),
                        )
                    }))
                    .children(grid_help.map(|text| {
                        div()
                            .debug_selector(move || format!("picker-help-{index}"))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if selected && !lean {
                                ink
                            } else {
                                Theme::global().TEXT_FAINT
                            })
                            .child(text)
                    }))
                    .children(
                        (visibility.is_none()
                            && !skill_row
                            && !grid
                            && !suggestion.help.is_empty())
                        .then(|| {
                            div()
                                .debug_selector(move || format!("picker-help-{index}"))
                                .max_w(relative(0.4))
                                .min_w_0()
                                .when(mode.is_none(), |help| help.truncate())
                                .when(mode.is_some(), |help| {
                                    help.whitespace_nowrap().overflow_hidden()
                                })
                                .text_color(if selected {
                                    ink
                                } else {
                                    Theme::global().TEXT_FAINT
                                })
                                .child(suggestion.help)
                        }),
                    )
                    .children(visibility.map(|on| {
                        div()
                            .debug_selector(move || {
                                format!(
                                    "model-filter-switch-{index}-{}",
                                    if on { "on" } else { "off" }
                                )
                            })
                            .w(px(30.))
                            .h(px(18.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .when(on, |track| track.justify_end())
                            .rounded_full()
                            .p(px(2.))
                            .bg(if on {
                                theme.ACCENT
                            } else {
                                theme.TEXT_FAINT.opacity(0.35)
                            })
                            .child(div().size(px(14.)).rounded_full().bg(theme.TEXT))
                    }))
                    .children(
                        model
                            .filter(|_| {
                                self.model_stage == model_stage::ModelStage::Models
                                    && self.picker_prefix == Some("/model")
                            })
                            .map(|spec| {
                                let spec = spec.to_owned();
                                let favorite = crate::config::favorite_models().contains(&spec);
                                div()
                                    .id(("model-favorite", index))
                                    .debug_selector(move || format!("model-favorite-{index}"))
                                    .size(px(22.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .relative()
                                    .children(crate::fixture_control_targets::marker(
                                        || format!("model-favorite:{spec}"),
                                        || None,
                                    ))
                                    .hover(|button| button.bg(ink.opacity(0.25)))
                                    .cursor_pointer()
                                    .child(if favorite { "★" } else { "☆" })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |_, _, _, cx| cx.stop_propagation()),
                                    )
                                    .on_mouse_up(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_model_favorite(&spec, cx);
                                        }),
                                    )
                            }),
                    )
                    .children(
                        model
                            .filter(|_| self.model_stage == model_stage::ModelStage::Models)
                            .and_then(|spec| self.render_row_speeds(spec, ink, cx)),
                    )
                    .children(
                        model.filter(|_| selected).and_then(|spec| {
                            self.render_row_efforts(index, spec, ink, compact, cx)
                        }),
                    )
                    .children(
                        (model.is_none() && !suggestion.value.starts_with("/effort ")).then(|| {
                            div()
                                .w(px(14.0))
                                .flex_none()
                                .text_color(ink)
                                .when(active_mode, |marker| {
                                    marker
                                        .debug_selector(move || {
                                            format!("mode-picker-active-{index}")
                                        })
                                        .child(
                                            crate::mode_catalog::ModeIcon::Check.render(12.0, ink),
                                        )
                                })
                                .when(opens_submenu, |marker| {
                                    marker
                                        .debug_selector(|| "picker-submenu-chevron".into())
                                        .child(
                                            crate::mode_catalog::ModeIcon::ChevronRight
                                                .render(14.0, Theme::global().TEXT_DIM),
                                        )
                                })
                                .when(!lean && selected, |marker| {
                                    marker
                                        .debug_selector(|| "slash-command-selected".into())
                                        .child("✓")
                                })
                        }),
                    )
                    .when_some(list_change, |row, action| {
                        row.on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                                cx.stop_propagation();
                                this.apply_context_action(
                                    action.clone(),
                                    event.modifiers.alt,
                                    window,
                                    cx,
                                );
                            }),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.focus_handle, cx);
                            if let Some(action) = suggestion.context_action.clone() {
                                this.command_selection = index;
                                // These swap the whole list. Done on press, the list
                                // shrinks under the held button and the release lands
                                // outside the popup, which dismisses it. They run on release.
                                if !changes_the_list(&action) {
                                    this.apply_context_action(
                                        action,
                                        event.modifiers.alt,
                                        window,
                                        cx,
                                    );
                                }
                                return;
                            }
                            if this.embedded_command_token().is_some() {
                                this.command_selection = index;
                                this.command_selection_explicit = Some(suggestion.value.clone());
                                cx.notify();
                                return;
                            }
                            if let Some(name) = &mode_target {
                                this.command_selection = index;
                                this.toggle_mode_row(name, window, cx);
                                return;
                            }
                            if let Some(key) = suggestion.toggle.clone() {
                                this.toggle_model_group(key, cx);
                                return;
                            }
                            if let Some(step) = suggestion.action.clone() {
                                this.command_selection = index;
                                this.run_stage_step(step, false, window, cx);
                                return;
                            }
                            if matches!(suggestion.value.as_str(), "/model" | "/models") {
                                this.set_content("/model ".into(), cx);
                                if let Some(on_change) = &this.on_change {
                                    on_change(&this.content, cx);
                                }
                            } else {
                                this.submit_command(suggestion.value.clone(), false, window, cx);
                            }
                        }),
                    ),
            )
            .into_any_element()
    }

    /// A provider/account group header: logo, label, `active`, and the
    /// credential's live quota bars. Shared by list rows and the pinned
    /// header of a filtered source.
    pub(super) fn render_group_header(
        &self,
        index: usize,
        header: String,
        model: Option<&str>,
        cx: &App,
    ) -> gpui::Div {
        let logo_svg = provider_logo;
        if header.is_empty() {
            // A bare divider between groups, no label.
            return div()
                .debug_selector(move || format!("picker-separator-{index}"))
                .px_2()
                .py_1()
                .child(crate::components::Divider::horizontal());
        }
        let faint = Theme::global().TEXT_FAINT;
        let base = div()
            .debug_selector(move || format!("model-picker-group-{index}"))
            .flex()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .px_3()
            .pt_3()
            .pb_1()
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(faint);
        let Some(model) = model else {
            return base.child(header);
        };
        let parts = model_menu::header_parts(model, &self.model_details);
        // Show the credential's live quota instead of how it signs in:
        // one bar per window with what is left and when it resets.
        let quota = self.route_quota(model, cx);
        let label = header.clone();
        let label_tooltip = header;
        let detail = self.model_details.get(model);
        // The account's icon leads its group, and the group the session
        // runs on says so in words.
        let icon = detail.and_then(model_menu::ModelDetails::account_icon);
        let in_use = detail.is_some_and(|detail| {
            detail.account.is_some() && detail.account == self.current_account
        });
        base.children(icon.map(|icon| {
            div()
                .debug_selector(move || format!("model-picker-account-icon-{index}"))
                .flex_none()
                .text_size(px(12.0))
                .child(icon)
        }))
        .child(logo_svg(parts.logo, &parts.provider, 13.0, faint))
        .child(
            div()
                .id(gpui::SharedString::from(format!(
                    "model-picker-label-{index}"
                )))
                .debug_selector(move || format!("model-picker-group-label-{index}"))
                .min_w(px(42.))
                .truncate()
                .text_color(Theme::global().TEXT_DIM)
                .child(label)
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::components::Tooltip::header_text(label_tooltip.clone()))
                        .into()
                }),
        )
        .children(in_use.then(|| {
            div()
                .debug_selector(move || format!("model-picker-account-active-{index}"))
                .flex_none()
                .text_color(Theme::global().ACCENT)
                .id(gpui::SharedString::from(format!(
                    "model-picker-active-{index}"
                )))
                .child("◆")
                .tooltip(|_, cx| {
                    cx.new(|_| crate::components::Tooltip::header_text("Active account"))
                        .into()
                })
        }))
        .children(quota.map(|quota| header_quota(index, &quota)))
    }

    /// The live quota of the credential serving `model`, if any is known.
    pub(super) fn route_quota(&self, model: &str, cx: &App) -> Option<model_menu::RouteQuota> {
        self.model_details
            .get(model)
            .and_then(|detail| {
                let host = crate::harness::remote_host(&self.account_session_id);
                let draft_host = crate::remote_targets::remote_draft_host(&self.account_session_id);
                if host.is_none()
                    && draft_host.is_none()
                    && (self
                        .account_session_id
                        .starts_with("startup://draft/remote/")
                        || crate::harness::is_remote_session(&self.account_session_id))
                {
                    return None;
                }
                crate::account_status::accounts_for_host(cx, host.as_deref().or(draft_host)).map(
                    |accounts| {
                        model_menu::route_quota_for_account(
                            accounts,
                            &detail.provider,
                            &detail.api_method,
                            detail.account.as_deref(),
                        )
                    },
                )
            })
            .filter(|quota| !quota.is_empty())
    }

    pub(super) fn render_highlighted_pin(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<crate::components::Button> {
        if self.pending_session
            || self.select_model_only
            || self.on_model_pin.is_none()
            || self.model_stage != model_stage::ModelStage::Models
        {
            return None;
        }
        let route = self.model_details.get(&self.selected_model_row()?)?;
        let choice = ModelPinChoice {
            model: route.model.clone(),
            provider: route.provider.clone(),
            api_method: route.api_method.clone(),
            account: route.account.clone(),
        };
        Some(
            crate::components::Button::new("picker-pin-model", "Pin highlighted model…")
                .button_style(crate::components::ButtonStyle::Subtle)
                .debug_selector("model-picker-pin")
                .aria_label("Pin the highlighted model and account")
                .keep_focus()
                .on_click(cx.listener(move |input, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(pin) = &input.on_model_pin {
                        pin(choice.clone(), window, cx);
                    }
                })),
        )
    }

    fn render_row_speeds(
        &self,
        spec: &str,
        ink: gpui::Rgba,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        self.on_model_speed.as_ref()?;
        let active = self.row_speed(spec);
        let model = self
            .model_details
            .get(spec)
            .map_or(spec, |route| &route.model);
        let buttons: Vec<_> = speed_icon::ACCELERATED
            .into_iter()
            .filter_map(|mode| {
                let detail = self.row_speed_detail(spec, mode)?;
                let on = active == mode;
                let label = speed_icon::label(mode);
                let spec = spec.to_owned();
                let selector = format!(
                    "model-row-speed-{model}-{label}-{}",
                    if on { "on" } else { "off" }
                );
                let marker = format!("model-speed:{model}:{label}");
                let tooltip = format!(
                    "{label}. {detail} {} Option+Shift+←/→ changes speed.",
                    if on { "Click to use Standard." } else { "" }
                );
                Some(
                    div()
                        .id(format!("model-row-speed:{spec}:{label}"))
                        .relative()
                        .children(crate::fixture_control_targets::marker(|| marker, || None))
                        .debug_selector(move || selector.clone())
                        .size(px(22.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .when(on, |button| {
                            button
                                .bg(ink.opacity(0.18))
                                .border_1()
                                .border_color(ink.opacity(0.55))
                        })
                        .hover(|button| button.bg(ink.opacity(0.25)))
                        .cursor_pointer()
                        .child(speed_icon::render(
                            mode,
                            12.,
                            if on { ink } else { ink.opacity(0.75) },
                        ))
                        .tooltip(move |_, cx| {
                            cx.new(|_| crate::components::Tooltip::header_text(tooltip.clone()))
                                .into()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let next = if this.row_speed(&spec) == mode {
                                    SpeedMode::Standard
                                } else {
                                    mode
                                };
                                this.choose_row_speed(&spec, next, cx);
                            }),
                        ),
                )
            })
            .collect();
        (!buttons.is_empty()).then(|| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_0p5()
                .children(buttons)
        })
    }

    /// The highlighted model row's levels as a strip of drawn marks. The
    /// level the switch will use is filled; a click picks another. Enter or
    /// a click on the row then switches model and effort together.
    fn render_row_efforts(
        &self,
        index: usize,
        spec: &str,
        ink: gpui::Rgba,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let ladder = self.picker_efforts(spec);
        if ladder.is_empty() {
            return None;
        }
        let chosen = self.row_effort(spec);
        let commit_draft_choice = self.pending_session && self.picker_prefix == Some("/model");
        let marks = ladder.into_iter().enumerate().map(|(rung, effort)| {
            let on = chosen == Some(effort);
            let command = commit_draft_choice
                .then(|| format!("/model {spec}{}{effort}", model_stage::EFFORT_FLAG));
            div()
                .id(("model-row-effort", index * 16 + rung))
                .debug_selector(move || format!("model-row-effort-{index}-{effort}"))
                .flex()
                .items_center()
                .gap_1()
                .when(compact, |pill| pill.px_0p5())
                .when(!compact, |pill| pill.px_1p5())
                .h(px(20.))
                .rounded_full()
                .when(on, |pill| pill.bg(ink.opacity(0.14)))
                .text_size(px(10.5))
                .text_color(ink)
                .cursor_pointer()
                .children(crate::effort_icon::picker_icon(effort, 11.0))
                .when(on && !compact, |pill| pill.child(effort_row_label(effort)))
                .tooltip(move |_, cx| {
                    cx.new(|_| {
                        crate::components::Tooltip::header_text(
                            crate::effort_presentation::tooltip(effort),
                        )
                    })
                    .into()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(command) = &command {
                            this.submit_command(command.clone(), false, window, cx);
                        } else {
                            this.set_picker_effort(effort, cx);
                        }
                    }),
                )
        });
        Some(
            div()
                .debug_selector(move || format!("model-row-efforts-{index}"))
                .flex_none()
                .flex()
                .items_center()
                .gap_0p5()
                .children(marks)
                .into_any_element(),
        )
    }
}

/// A provider's logo, or its lettermark when no logo is bundled.
pub(super) fn provider_logo(
    provider: &str,
    fallback: &str,
    size: f32,
    color: gpui::Rgba,
) -> gpui::AnyElement {
    match crate::accounts::logo(provider) {
        Some(bytes) => gpui::svg()
            .data(bytes)
            .size(px(size))
            .flex_none()
            .text_color(color)
            .into_any_element(),
        None => div()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.6))
            .text_color(color)
            .child(crate::accounts::lettermark(fallback))
            .into_any_element(),
    }
}

/// The label of an `/effort <level>` row in the picker's effort step: the level
/// name, because a list row has no hover to hide it in. The level's shape is
/// drawn beside it by `effort_icon`, so the label carries no text glyph.
pub(super) fn effort_row_label(effort: &str) -> String {
    crate::effort_presentation::spoken(effort)
}

/// Quota beside a provider header: per window a short name, a thin bar, the
/// share left (or used, per `display.usage_display`), and the reset time.
fn header_quota(index: usize, quota: &model_menu::RouteQuota) -> gpui::Div {
    let theme = Theme::global();
    let show_used = jcode_base::config::config().display.usage_display_used();
    let windows = quota.windows.iter().enumerate().map(|(window, limit)| {
        let used = limit.used;
        let (percent, reading) = if show_used {
            (used, "used")
        } else {
            (100. - used, "left")
        };
        let figure = format!("{percent:.0}%");
        let color = crate::account_status::usage_color(used, theme);
        let summary = match &limit.reset_in {
            Some(reset) => format!("{} · {percent}% {reading} · Resets in {reset}", limit.name),
            None => format!("{} · {percent}% {reading}", limit.name),
        };
        div()
            .id(gpui::SharedString::from(format!(
                "model-picker-quota-window-{index}-{window}"
            )))
            .debug_selector(move || format!("model-picker-quota-{index}-{window}"))
            .flex()
            .items_center()
            .flex_none()
            .gap_1()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.TEXT_FAINT)
                    .child(limit.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(6.))
                    .h(px(6.))
                    .rounded_full()
                    .bg(color),
            )
            .child(
                div()
                    .debug_selector(move || format!("model-picker-quota-figure-{index}-{window}"))
                    .flex_none()
                    .text_color(color)
                    .child(figure),
            )
            .tooltip(move |_, cx| {
                cx.new(|_| crate::components::Tooltip::header_text(summary.clone()))
                    .into()
            })
    });
    div()
        .debug_selector(move || format!("model-picker-quota-{index}"))
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_weight(gpui::FontWeight::NORMAL)
        .font_family(theme.FONT_MONO)
        .text_size(px(10.5))
        .children(windows)
        .children((quota.banked_resets > 0).then(|| {
            let count = quota.banked_resets;
            div()
                .id(gpui::SharedString::from(format!(
                    "model-picker-resets-{index}"
                )))
                .flex_none()
                .text_color(theme.TEXT_DIM)
                .child(format!("↻ {count}"))
                .tooltip(move |_, cx| {
                    cx.new(|_| {
                        crate::components::Tooltip::header_text(format!("{count} banked resets"))
                    })
                    .into()
                })
        }))
        .children(
            quota
                .credit
                .as_ref()
                .map(|credit| header_credit(index, credit, quota.compact_credit.as_deref(), theme)),
        )
        .children(
            quota
                .money
                .clone()
                .filter(|_| quota.credit.is_none())
                .map(|money| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.TEXT_DIM)
                        .child(money)
                }),
        )
        .children(
            quota
                .billing_reset
                .as_ref()
                .filter(|_| quota.credit.is_none())
                .map(|reset| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.TEXT_FAINT)
                        .child(crate::account_status::billing_cycle_note(reset, false))
                }),
        )
}

/// A credit or budget account beside its provider header, drawn like a quota
/// window: the amount spent of the allowance, a thin bar, and the reset.
fn header_credit(
    index: usize,
    credit: &crate::accounts::CreditMeter,
    compact: Option<&str>,
    theme: &crate::theme::Palette,
) -> gpui::Stateful<gpui::Div> {
    let color = crate::account_status::credit_color(credit, theme);
    let summary = match &credit.reset {
        Some(reset) => format!("{} · {reset}", credit.reading),
        None => credit.reading.clone(),
    };
    div()
        .id(gpui::SharedString::from(format!(
            "model-picker-credit-tooltip-{index}"
        )))
        .debug_selector(move || format!("model-picker-credit-{index}"))
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .gap_1()
        .child(
            div()
                .flex_none()
                .w(px(6.))
                .h(px(6.))
                .rounded_full()
                .bg(color)
                .debug_selector(move || format!("model-picker-credit-bar-{index}")),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(color)
                .child(compact.unwrap_or(&credit.reading).to_owned()),
        )
        .tooltip(move |_, cx| {
            cx.new(|_| crate::components::Tooltip::header_text(summary.clone()))
                .into()
        })
}
