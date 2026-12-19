//! A draft panel: its model choice, config commands and the deferred request
//! that turns it into a session on the first prompt.
use super::*;

impl Panel {
    pub(super) fn seed_models(&mut self, cx: &mut Context<Self>) {
        if !self.session_deferred() {
            return;
        }
        if self.is_remote_draft() {
            if matches!(self.remote_draft_models, RemoteDraftModels::Idle) {
                self.refresh_remote_draft_models(cx);
            }
        } else if let Some(local) = cx.try_global::<LocalDraftModels>() {
            self.apply_draft_catalog(local.0.clone(), true, cx);
        } else if let Some(known) = cx.try_global::<KnownLocalModelRoutes>() {
            self.apply_draft_catalog(
                harness::DraftModelCatalog {
                    current: None,
                    routes: known.0.clone(),
                },
                false,
                cx,
            );
        }
    }

    pub(super) fn refresh_remote_draft_models(&mut self, cx: &mut Context<Self>) {
        if !self.session_deferred()
            || !self.is_remote_draft()
            || matches!(self.remote_draft_models, RemoteDraftModels::Loading)
        {
            return;
        }
        self.remote_draft_models = RemoteDraftModels::Loading;
        self.models_error = None;
        self.bridge.send(Command::LoadRemoteDraftModels {
            request_id: self.session_id.clone(),
        });
        cx.notify();
    }

    pub(crate) fn receive_remote_draft_models(
        &mut self,
        result: Result<harness::DraftModelCatalog, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.session_deferred()
            || !matches!(self.remote_draft_models, RemoteDraftModels::Loading)
        {
            return;
        }
        match result {
            Ok(catalog) if !catalog.routes.is_empty() => {
                self.remote_draft_models = RemoteDraftModels::Available(catalog.clone());
                self.apply_draft_catalog(catalog, true, cx);
            }
            result => {
                let reason = result.err().unwrap_or_else(|| {
                    "No models were reported before session start. You can still send a message.".into()
                });
                self.remote_draft_models = RemoteDraftModels::Unavailable;
                self.models_error = Some(reason);
                cx.notify();
            }
        }
    }

    fn apply_draft_catalog(
        &mut self,
        catalog: harness::DraftModelCatalog,
        provides_default: bool,
        cx: &mut Context<Self>,
    ) {
        let harness::DraftModelCatalog { current, routes } = catalog;
        if self.draft_config.model.is_none() && provides_default {
            self.model = current;
        }
        if provides_default {
            self.sync_draft_speed(&routes);
            self.sync_open_speed_picker(cx);
        }
        let models = available_model_names(&routes);
        self.available_models = models.clone();
        self.models_loaded = true;
        self.models_error = None;
        let panel = cx.weak_entity();
        let request_id = self.session_id.clone();
        cx.defer(move |cx| {
            let _ = panel.update(cx, |panel, cx| {
                if !panel.session_deferred() || panel.session_id != request_id {
                    return;
                }
                let current = panel
                    .draft_config
                    .model
                    .clone()
                    .or_else(|| panel.model.clone());
                panel.input.update(cx, |input, cx| {
                    input.set_model_routes(models.clone(), &routes, current.clone(), cx);
                });
                if let Some((PickerKind::Model, picker)) = &panel.picker_search {
                    picker.update(cx, |input, cx| {
                        input.set_model_routes(models, &routes, current, cx)
                    });
                } else if panel.recovery_picker_open && !panel.available_models.is_empty() {
                    panel.open_model_picker(cx);
                }
                panel.sync_effort_menu(cx);
                cx.notify();
            });
        });
    }

    pub(super) fn change_draft_model_destination(
        &mut self,
        previous: &str,
        cx: &mut Context<Self>,
    ) {
        // No valid remote host is empty. Local choices use that key rather than
        // a label that could also name a real remote.
        let previous = remote_draft_host(previous).unwrap_or_default();
        let destination = remote_draft_host(&self.session_id).unwrap_or_default();
        let draft = &mut self.draft_config;
        let choice = DraftModelChoice {
            model: draft.model.take(),
            effort: draft.effort.take(),
            speed: draft.speed.take(),
        };
        if choice != DraftModelChoice::default() {
            draft
                .model_choices_by_host
                .insert(previous.to_owned(), choice);
        }
        let choice = draft
            .model_choices_by_host
            .remove(destination)
            .unwrap_or_default();
        draft.model = choice.model;
        draft.effort = choice.effort;
        draft.speed = choice.speed;
        self.model = draft.model.as_deref().map(chosen_model_label);
        self.reasoning_effort.clone_from(&draft.effort);
        self.remote_draft_models = RemoteDraftModels::Idle;
        self.available_models.clear();
        self.models_loaded = false;
        self.models_error = None;
        self.speed.clear_options();
        if matches!(&self.picker_search, Some((PickerKind::Model, _))) {
            self.close_model_picker(cx);
        }
        self.effort_menu = None;
        self.input.update(cx, |input, cx| {
            input.scope_account_usage_to(&self.session_id);
            input.set_model_routes(Vec::new(), &[], self.draft_config.model.clone(), cx);
        });
        self.load_model_defaults(cx);
        self.seed_models(cx);
        self.sync_effort_menu(cx);
        self.sync_open_speed_picker(cx);
    }

    pub(super) fn pick_model(&mut self, model: &str, cx: &mut Context<Self>) {
        if self.draft_config.model.as_deref().or(self.model.as_deref()) != Some(model) {
            self.draft_config.speed = None;
            self.speed.clear_options();
        }
        self.draft_config.model = Some(model.to_string());
        let catalog = if self.is_remote_draft() {
            match &self.remote_draft_models {
                RemoteDraftModels::Available(catalog) => Some(catalog.clone()),
                _ => None,
            }
        } else {
            cx.try_global::<LocalDraftModels>()
                .map(|local| local.0.clone())
        };
        if let Some(catalog) = catalog {
            self.sync_draft_speed(&catalog.routes);
        }
        if self
            .draft_config
            .effort
            .as_deref()
            .is_some_and(|level| !crate::effort::ladder(None, Some(model)).contains(&level))
        {
            self.draft_config.effort = None;
            self.reasoning_effort = None;
        }
        // The runtime reports the bare id once it serves the model. Show the
        // same name now, without the picker's route prefix.
        self.model = Some(chosen_model_label(model));
        // Deferred: `/model` runs inside the composer's own submit callback.
        let input = self.input.clone();
        let current = Some(model.to_owned());
        cx.defer(move |cx| input.update(cx, |input, cx| input.set_current_model(current, cx)));
        self.sync_effort_menu(cx);
        self.sync_open_speed_picker(cx);
        cx.notify();
    }

    pub(super) fn apply_config(&mut self, cx: &mut Context<Self>) {
        let ladder = self.effort_ladder();
        let DraftConfig {
            model,
            effort,
            speed,
            modes,
            ..
        } = std::mem::take(&mut self.draft_config);
        let (model, effort, speed) = match (model, effort, speed) {
            (Some(model), effort, Some(speed)) => {
                let safe = self.safe_draft_speed(speed);
                self.send_model_speed(model, effort, safe, cx);
                self.report_draft_speed_fallback(speed, safe, cx);
                (None, None, None)
            }
            config => config,
        };
        if let Some(model) = model {
            self.bridge.send(Command::SetModel {
                session_id: self.session_id.clone(),
                model,
            });
        }
        if let Some(effort) = effort {
            self.reasoning_effort = None;
            self.request_effort_on(&ladder, &effort, cx);
        }
        if let Some(speed) = speed {
            self.apply_draft_speed(speed, cx);
        }
        for mode in modes {
            self.bridge.send(Command::RuntimeCommand {
                session_id: self.session_id.clone(),
                command: jcode_sdk::api::RuntimeCommand::Mode,
                args: vec!["toggle".into(), mode],
            });
        }
    }

    pub(super) fn attach_startup(
        &mut self,
        session: jcode_sdk::SessionInfo,
        cx: &mut Context<Self>,
    ) {
        self.context_usage = context_usage::State::default();
        self.session_id = session.session_id;
        self.remote_draft_models = RemoteDraftModels::Idle;
        self.models_error = None;
        self.pending_await_refresh = None;
        self.pending_awaits.clear();
        self.refresh_local_pending_awaits(cx);
        if let Some(title) = session.title.filter(|title| !title.trim().is_empty()) {
            self.title = title.into();
        } else if self.items.is_empty() && self.title.as_ref() == "New session" {
            self.title = short_id(&self.session_id).into();
        }
        // Older bridges report no directory for a session that has not
        // persisted yet. Keep the draft's requested directory in that case.
        if let Some(dir) = session.working_dir.filter(|dir| !dir.trim().is_empty()) {
            self.working_dir = Some(dir);
        }
        self.status = "idle".into();
        self.input.update(cx, |input, cx| {
            input.set_submission_enabled(true, cx);
            input.set_pending_session(!self.history_loaded(), cx);
        });
        self.apply_draft_config(cx);
        self.send_queued_prompts(cx);
        cx.notify();
    }

    pub(super) fn load_model_defaults(&mut self, cx: &mut Context<Self>) {
        if self.is_remote_draft()
            || self.draft_config.model.is_some()
            || self.draft_config.effort.is_some()
        {
            return;
        }
        let defaults = cx
            .try_global::<RememberedDraftModel>()
            .map(|defaults| defaults.0.clone())
            .unwrap_or_else(|| {
                #[cfg(not(test))]
                {
                    crate::config::get().models.draft_defaults.clone()
                }
                #[cfg(test)]
                crate::config::DraftModelDefaults::default()
            });
        if let Some(model) = defaults.model {
            self.pick_draft_model(&model, cx);
        }
        self.draft_config.effort = defaults.effort.clone();
        self.reasoning_effort = defaults.effort;
        self.sync_effort_menu(cx);
    }
}

fn chosen_model_label(model: &str) -> String {
    match model.split_once(':') {
        Some((route, bare)) if !route.contains('/') && !bare.is_empty() => bare,
        _ => model,
    }
    .to_owned()
}
