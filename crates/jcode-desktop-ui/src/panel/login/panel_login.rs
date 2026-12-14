//! Native login UI. Secrets and OAuth state never enter the conversation or snapshots.
use super::*;
use crate::login_input::LoginInput;
use gpui::AnyElement;
use jcode_sdk::{
    AuthClient, AuthFlow, AuthInputKind, AuthOptions, AuthPrompt, LoginMethod, LoginProvider,
};

use connection::{ConnectionStatus, ConnectionStatuses};
use jcode_desktop_accounts_ui::connection;
#[path = "panel_login_accounts.rs"]
mod accounts;
use jcode_desktop_accounts_ui::catalog;
#[path = "panel_account_rows.rs"]
mod account_rows;
#[cfg(test)]
#[path = "panel_account_rows_tests.rs"]
mod account_rows_tests;
#[path = "panel_provider_picker.rs"]
mod provider_picker;
#[cfg(test)]
#[path = "panel_provider_picker_tests.rs"]
mod provider_picker_tests;
#[path = "panel_login_steps.rs"]
mod steps;
use steps::{StepAction, StepView};

pub(super) struct LoginState {
    _remote_accounts: Option<gpui::Subscription>,
    /// Composer account selection never starts a sign-in flow.
    selection_only: bool,
    client: AuthClient,
    providers: Vec<LoginProvider>,
    provider: Option<LoginProvider>,
    api_key_label: Option<String>,
    flow: Option<AuthFlow>,
    prompt: Option<AuthPrompt>,
    input: Entity<LoginInput>,
    busy: bool,
    browser_opened: bool,
    scroll: ScrollHandle,
    error: Option<String>,
    complete: bool,
    focus_pending: bool,
    task: Option<Task<()>>,
    callback_task: Option<Task<()>>,
    callback_waiting: bool,
    /// The browser returned an authorization to the local callback. This is
    /// the only signal that confirms the approve step without guessing.
    authorized: bool,
    /// The user chose to paste a callback URL while automatic return waits.
    manual_entry: bool,
    statuses: Option<ConnectionStatuses>,
    status_loading: bool,
    status_task: Option<Task<()>>,
    search: Entity<PromptInput>,
    usage: Option<catalog::MethodUsage>,
    accounts: accounts::AccountsData,
    accounts_task: Option<Task<()>>,
    /// Provider ids with a live smoke test in flight.
    live_testing: std::collections::HashSet<String>,
    /// A "Test all" run is in flight.
    live_test_all: bool,
    /// Failure reasons from the most recent live test, by provider id.
    live_errors: HashMap<String, String>,
    live_tasks: Vec<Task<()>>,
}

impl LoginState {
    fn steps(&self, provider: LoginProvider) -> StepView<'_> {
        StepView {
            provider,
            prompt: self.prompt.as_ref(),
            input: &self.input,
            busy: self.busy,
            authorized: self.authorized,
            complete: self.complete,
            error: self.error.as_deref(),
            callback_waiting: self.callback_waiting,
            manual_entry: self.manual_entry,
            manual_input_visible: manual_input_visible(self),
        }
    }
}

fn manual_input_visible(state: &LoginState) -> bool {
    !state.complete
        && !state.busy
        && !state.authorized
        && state
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.input_kind != AuthInputKind::DeviceCode)
        && (state.manual_entry || !state.callback_waiting)
}

impl Drop for LoginState {
    fn drop(&mut self) {
        // Cancellation can involve process cleanup. Never block the UI thread.
        if let Some(flow) = self.flow.take() {
            std::thread::spawn(move || {
                let _ = flow.cancel();
            });
        }
    }
}

enum LoginUpdate {
    Prompt(AuthPrompt),
    Complete { validation_warning: bool },
}

fn completed_login_copy(
    provider: Option<&str>,
    has_target_session: bool,
) -> (&'static str, &'static str) {
    match (provider, has_target_session) {
        (Some("claude"), true) => (
            "Claude connected. The session's model is unchanged. Pick a Claude model to switch.",
            "Choose Claude model",
        ),
        (_, true) => (
            "Account connected. This session now uses it.",
            "Pick a different model",
        ),
        (_, false) => ("Account connected.", "Pick a different model"),
    }
}

/// What a user runs on a remote machine to give its daemon an account.
const REMOTE_LOGIN_COMMAND: &str = "jcode login";

/// Why the model list is empty. Whether a machine has logins is not among the
/// causes: no runtime reports its logins, and an empty list proves nothing
/// about them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EmptyModels {
    /// The runtime has not answered yet.
    Loading,
    /// The session's connection is down, with the reason.
    Lost(String),
    /// The runtime could not give a usable list, with the reason.
    Failed(String),
}

impl Panel {
    // The model list popover shares the login picker's overlay slot: each
    // offers the other as its way out, so they live together.
    pub(crate) fn toggle_model_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Opening a draft's picker must not create a runtime session.
        self.seed_draft_models(cx);
        if self.recovery_picker_open {
            self.recovery_picker_open = false;
        } else if self.model_picker_open && self.picker_search.is_some() {
            self.close_model_picker(cx);
        } else {
            self.open_recovery_models(cx);
        }
        self.focus_input(window, cx);
        cx.notify();
    }

    pub(crate) fn set_models_error(&mut self, reason: String, cx: &mut Context<Self>) {
        self.models_error = Some(reason);
        cx.notify();
    }

    pub(crate) fn open_recovery_models(&mut self, cx: &mut Context<Self>) {
        self.login = None;
        if self.available_models.is_empty() {
            self.recovery_picker_open = true;
        } else {
            self.open_model_picker(cx);
        }
        self.focus_pending = true;
        cx.notify();
    }

    /// Why the model list is empty. An empty picker must never be silent: each
    /// cause has its own sentence, and a remote machine is named, not hidden.
    pub(crate) fn empty_models(&self) -> EmptyModels {
        if let Some(reason) = self.status.strip_prefix("lost:") {
            EmptyModels::Lost(reason.trim().to_owned())
        } else if let Some(error) = &self.models_error {
            EmptyModels::Failed(error.clone())
        } else if !self.models_loaded {
            EmptyModels::Loading
        } else {
            EmptyModels::Failed("no model is available".to_owned())
        }
    }

    /// The machine a remote session runs on, by the name its owner gave it.
    /// Never the internal destination id.
    pub(crate) fn remote_machine_label(&self) -> Option<String> {
        let host = self.login_remote_host()?;
        Some(
            jcode_desktop_harness::paired::label(&host).unwrap_or_else(|| {
                crate::managed_cloud::Destination::parse(&host)
                    .map_or(host.clone(), |cloud| cloud.label().to_owned())
            }),
        )
    }

    pub(crate) fn empty_models_message(&self) -> String {
        let machine = self.remote_machine_label();
        let on = machine
            .as_deref()
            .map(|name| format!(" on {name}"))
            .unwrap_or_default();
        match self.empty_models() {
            EmptyModels::Loading => format!("Loading the model list{on}…"),
            EmptyModels::Lost(reason) => {
                let to = machine
                    .as_deref()
                    .map(|name| format!(" to {name}"))
                    .unwrap_or_default();
                format!("Not connected{to}, so its models cannot be listed. {reason}")
            }
            EmptyModels::Failed(error) => format!("Could not load the model list{on}: {error}"),
        }
    }

    pub(super) fn render_recovery_model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::global();
        let state = self.empty_models();
        let remote = self.remote_machine_label().is_some();
        let action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|el| el.bg(theme.ACCENT_DIM))
                .child(label)
        };
        let connected = !matches!(state, EmptyModels::Lost(_));
        div()
            .id("recovery-model-picker")
            .debug_selector(|| "recovery-model-picker".into())
            .w_full()
            .min_w_0()
            .occlude()
            .p_2()
            .rounded_lg()
            .bg(theme.PANEL_BG)
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .flex()
            .flex_col()
            .gap_1()
            .text_size(px(12.))
            .text_color(theme.TEXT_DIM)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_color(theme.TEXT)
                    .child("Choose a model")
                    .child(
                        action("recovery-model-close", "Close").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.recovery_picker_open = false;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "recovery-model-message".into())
                    .child(self.empty_models_message()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    // A login belongs to the machine it runs on. Desktop signs in
                    // on this computer only, so a remote machine gets the command
                    // to run there, never a button that would sign in locally.
                    .when(!remote && connected, |el| {
                        el.child(
                            action("recovery-connect-account", "Connect account")
                                .on_click(cx.listener(|this, _, _, cx| this.open_login_picker(cx))),
                        )
                    })
                    .when(connected, |el| {
                        el.child(
                            action("recovery-refresh-models", "Refresh choices").on_click(
                                cx.listener(|this, _, _, cx| {
                                    if this.session_deferred() && this.is_remote_draft() {
                                        this.refresh_remote_draft_models(cx);
                                    } else {
                                        this.models_error = None;
                                        this.bridge.send(Command::RefreshRuntime {
                                            session_id: this.session_id.clone(),
                                        });
                                    }
                                }),
                            ),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(super) fn login_input_focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        let state = self.login.as_ref()?;
        if state.provider.is_none() {
            return Some(state.search.focus_handle(cx));
        }
        (state
            .provider
            .as_ref()
            .is_some_and(|provider| provider.method == LoginMethod::ApiKey)
            || manual_input_visible(state))
        .then(|| state.input.read(cx).focus_handle.clone())
    }

    fn login_remote_host(&self) -> Option<String> {
        let source = self
            .session_id
            .strip_prefix("accounts://")
            .unwrap_or(&self.session_id);
        crate::harness::remote_host(source)
            .or_else(|| crate::panel::remote_draft_host(source).map(str::to_owned))
    }

    fn login_is_remote(&self) -> bool {
        self.login_remote_host().is_some()
    }

    pub(super) fn open_login_picker(&mut self, cx: &mut Context<Self>) {
        self.recovery_picker_open = false;
        if self.login.is_some() {
            return;
        }
        let client = AuthClient::new(AuthOptions {
            binary: crate::platform::companion_executable("jcode"),
            ..Default::default()
        });
        let remote = self.login_is_remote();
        let providers = if remote {
            Vec::new()
        } else if self.preview_state.is_some() {
            vec![
                LoginProvider {
                    id: "openai",
                    display_name: "OpenAI",
                    detail: "Offline OAuth preview",
                    method: LoginMethod::OAuth,
                },
                LoginProvider {
                    id: "openai-api",
                    display_name: "OpenAI API key",
                    detail: "Offline credential preview",
                    method: LoginMethod::ApiKey,
                },
            ]
        } else {
            client.providers()
        };
        let change = cx.weak_entity();
        let cancel = change.clone();
        let search = cx.new(|cx| {
            let mut search = PromptInput::new(cx, "Search accounts…", |_, _, _, _| {})
                .without_command_completion()
                .with_on_overlay_cancel(move |app| {
                    let restored = cancel.update(app, |panel, cx| {
                        panel.close_login_picker(cx);
                        if panel.is_accounts_panel() {
                            cx.emit(AccountsPanelClosed);
                            None
                        } else {
                            Some(panel.input_focus_handle(cx))
                        }
                    });
                    if let Ok(Some(focus)) = &restored
                        && let Some(window) = app.active_window()
                    {
                        let _ = window.update(app, |_, window, cx| focus.focus(window, cx));
                    }
                    restored.is_ok()
                })
                .with_on_change(move |_, app| {
                    let _ = change.update(app, |panel, cx| {
                        if let Some(state) = &panel.login {
                            state.scroll.set_offset(point(px(0.), px(0.)));
                        }
                        cx.notify();
                    });
                });
            search.set_submission_enabled(false, cx);
            search
        });
        self.login = Some(LoginState {
            _remote_accounts: remote.then(|| {
                cx.observe_global::<crate::account_status::RemoteStatusAccounts>(|_, cx| {
                    cx.notify()
                })
            }),
            selection_only: false,
            client,
            providers,
            provider: None,
            api_key_label: None,
            flow: None,
            prompt: None,
            input: cx.new(|cx| LoginInput::new(cx, "Paste the code or callback URL")),
            busy: false,
            browser_opened: false,
            scroll: ScrollHandle::new(),
            error: None,
            complete: false,
            focus_pending: true,
            task: None,
            callback_task: None,
            callback_waiting: false,
            authorized: false,
            manual_entry: false,
            statuses: None,
            status_loading: false,
            status_task: None,
            search,
            usage: None,
            accounts: accounts::AccountsData::default(),
            accounts_task: None,
            live_testing: Default::default(),
            live_test_all: false,
            live_errors: HashMap::new(),
            live_tasks: Vec::new(),
        });
        if !remote {
            self.refresh_login_status(cx);
        }
        // Offline screenshot fixture: an OAuth sign-in waiting for the
        // browser, so the checklist can be reviewed without a network.
        if crate::harness::screenshot_mode()
            && std::env::var("JCODE_DESKTOP_SCREENSHOT_SIGN_IN_STEPS").as_deref() == Ok("1")
            && let Some(state) = self.login.as_mut()
        {
            state.provider = state
                .providers
                .iter()
                .find(|provider| provider.method == LoginMethod::OAuth)
                .copied();
            state.prompt = Some(AuthPrompt {
                auth_url: "https://example.invalid/authorize".into(),
                input_kind: AuthInputKind::AuthCodeOrCallbackUrl,
                user_code: None,
                expires_at_ms: i64::MAX,
            });
            state.browser_opened = true;
            state.callback_waiting = true;
        }
        cx.notify();
    }

    fn refresh_login_status(&mut self, cx: &mut Context<Self>) {
        let offline =
            self.preview_state.is_some() || cfg!(test) || crate::harness::screenshot_mode();
        let Some(state) = self.login.as_mut() else {
            return;
        };
        if offline {
            state.statuses = Some(ConnectionStatuses::from([
                ("openai".into(), ConnectionStatus::Connected),
                ("openai-api".into(), ConnectionStatus::NotConnected),
                ("claude".into(), ConnectionStatus::Expired),
                ("gemini".into(), ConnectionStatus::Unverified),
                ("copilot".into(), ConnectionStatus::Failed),
            ]));
            state.accounts = if crate::harness::screenshot_mode()
                && std::env::var_os("JCODE_DESKTOP_SCREENSHOT_ACCOUNT_BUDGETS").is_some()
            {
                state
                    .statuses
                    .as_mut()
                    .unwrap()
                    .insert("cursor".into(), ConnectionStatus::Connected);
                accounts::offline_budgets()
            } else {
                accounts::offline_data()
            };
            cx.notify();
            return;
        }
        if state.status_loading {
            return;
        }
        state.status_loading = true;
        state.statuses = None;
        let accounts_task = cx.background_executor().spawn(async move {
            use jcode_base::auth::account_pool::{labelled_key_logins, oauth_logins};

            // A default chosen elsewhere (model picker, /account, CLI
            // login) before this sync existed still reorders the list.
            let default_route = jcode_base::config::Config::load().provider.default_provider;
            if let Some(route) = default_route.as_deref()
                && let Err(error) =
                    jcode_base::auth::account_pool::sync_order_with_default_route(route)
            {
                eprintln!("[accounts] could not sync order with default: {error}");
            }
            let labelled_keys = labelled_key_logins();
            let mut default_api_keys: std::collections::HashSet<_> =
                labelled_keys.iter().map(|login| login.provider).collect();
            default_api_keys.retain(|provider| {
                jcode_base::auth::api_key_accounts(provider)
                    .iter()
                    .any(|account| account.label.is_none())
            });
            accounts::AccountsData {
                accounts: crate::accounts::fetch(),
                logins: oauth_logins().into_iter().chain(labelled_keys).collect(),
                default_api_keys,
                pool: jcode_base::auth::account_pool::AccountPool::load(),
                default_route,
                default_key: None,
            }
        });
        state.accounts_task = Some(cx.spawn(async move |this, cx| {
            let data = accounts_task.await;
            let _ = this.update(cx, |panel, cx| {
                if let Some(state) = panel.login.as_mut() {
                    let mut data = data;
                    data.resolve_default(&state.providers);
                    state.accounts = data;
                    cx.notify();
                }
            });
        }));
        let task = cx.background_executor().spawn(async {
            (
                connection::fetch_connection_statuses(),
                jcode_base::model_usage::method_usage_counts().ok(),
            )
        });
        state.status_task = Some(cx.spawn(async move |this, cx| {
            let (statuses, usage) = task.await;
            let _ = this.update(cx, |panel, cx| {
                if let Some(state) = panel.login.as_mut() {
                    state.statuses = statuses;
                    state.usage = usage;
                    state.status_loading = false;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// Send one real request through `provider` (or every configured
    /// provider) and fold the results into the row statuses.
    pub(super) fn live_test_providers(&mut self, provider: Option<String>, cx: &mut Context<Self>) {
        let offline =
            self.preview_state.is_some() || cfg!(test) || crate::harness::screenshot_mode();
        let Some(state) = self.login.as_mut() else {
            return;
        };
        if state.live_test_all
            || provider
                .as_ref()
                .is_some_and(|id| state.live_testing.contains(id))
        {
            return;
        }
        match &provider {
            Some(id) => {
                state.live_testing.insert(id.clone());
                state.live_errors.remove(id);
            }
            None => {
                state.live_test_all = true;
                state.live_errors.clear();
            }
        }
        let arg = provider.clone();
        let task = cx.background_executor().spawn(async move {
            if offline {
                None
            } else {
                connection::run_live_test(arg.as_deref())
            }
        });
        state.live_tasks.push(cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |panel, cx| {
                let Some(state) = panel.login.as_mut() else {
                    return;
                };
                match &provider {
                    Some(id) => {
                        state.live_testing.remove(id);
                    }
                    None => state.live_test_all = false,
                }
                match results {
                    Some(results) => {
                        let statuses = state.statuses.get_or_insert_with(Default::default);
                        for (id, result) in results {
                            // A single-provider run only reports that provider.
                            if provider.as_ref().is_some_and(|p| *p != id) {
                                continue;
                            }
                            if let Some(error) = result.error {
                                state.live_errors.insert(id.clone(), error);
                            }
                            statuses.insert(id, result.status);
                        }
                    }
                    None if !offline => {
                        state.error = Some(
                            "The live test did not finish. Check your network and try again."
                                .into(),
                        );
                    }
                    None => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn set_preview_login_error(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.login.as_mut() {
            state.error = Some("Sign-in failed: the authorization code has expired. Offline preview: no browser was opened and no credentials were changed.".into());
            state.busy = false;
        }
        cx.notify();
    }

    pub(super) fn close_login_picker(&mut self, cx: &mut Context<Self>) {
        self.login = None;
        cx.notify();
    }

    pub(crate) fn login_command(&mut self, content: &str, cx: &mut Context<Self>) -> bool {
        let mut words = content.split_whitespace();
        if words.next() != Some("/login") {
            return false;
        }
        self.open_login_picker(cx);
        if self.login_is_remote() {
            return true;
        }
        if let Some(provider) = words.next() {
            if words.next().is_some() {
                self.login.as_mut().unwrap().error =
                    Some("Choose a provider below to sign in.".into());
            } else if let Some(provider) = {
                let state = self.login.as_ref().unwrap();
                if self.preview_state.is_some() {
                    state
                        .providers
                        .iter()
                        .find(|entry| entry.id == provider)
                        .copied()
                } else {
                    state.client.resolve_provider(provider)
                }
            } {
                self.select_login_provider(provider, cx);
            } else {
                self.login.as_mut().unwrap().error =
                    Some("That provider is not available here. Choose one below.".into());
            }
        }
        true
    }

    fn select_login_provider(&mut self, provider: LoginProvider, cx: &mut Context<Self>) {
        self.select_login_provider_for(provider, None, cx)
    }

    /// Sign in to `provider`. `account` identifies the credential to refresh
    /// or the label for a new OAuth login.
    fn select_login_provider_for(
        &mut self,
        provider: LoginProvider,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.login_is_remote() {
            return;
        }
        // Keep the client and cached status. Cancel only the previous attempt.
        let Some(state) = self.login.as_mut() else {
            return;
        };
        state.task = None;
        state.callback_task = None;
        state.callback_waiting = false;
        state.authorized = false;
        state.manual_entry = false;
        let previous_flow = state.flow.take();
        state.provider = Some(provider);
        state.prompt = None;
        state.error = None;
        state.complete = false;
        state.busy = false;
        state.browser_opened = false;
        state.focus_pending = true;
        state.scroll.set_offset(point(px(0.), px(0.)));
        state.input = cx.new(|cx| LoginInput::new(cx, "Paste the code or callback URL"));
        state.api_key_label = if provider.method == LoginMethod::ApiKey {
            account.clone()
        } else {
            None
        };
        if self.preview_state.is_some() {
            if provider.method == LoginMethod::ApiKey {
                state.input = cx.new(|cx| LoginInput::new(cx, "Paste your API key"));
            }
            self.set_preview_login_error(cx);
            return;
        }
        if provider.method == LoginMethod::ApiKey {
            if let Some(flow) = previous_flow {
                std::thread::spawn(move || {
                    let _ = flow.cancel();
                });
            }
            state.input = cx.new(|cx| LoginInput::new(cx, "Paste your API key"));
        } else {
            match state.client.begin(provider.id, account.as_deref()) {
                Ok(flow) => {
                    state.flow = Some(flow.clone());
                    self.run_login_task(
                        move || {
                            // Release the old callback port before binding the new
                            // attempt. Parallel cancellation made retries manual-only.
                            if let Some(previous) = previous_flow {
                                previous.cancel().map_err(|e| e.to_string())?;
                            }
                            flow.start()
                                .map(LoginUpdate::Prompt)
                                .map_err(|e| e.to_string())
                        },
                        cx,
                    );
                }
                Err(error) => state.error = Some(error.to_string()),
            }
        }
        cx.notify();
    }

    fn run_login_task(
        &mut self,
        work: impl FnOnce() -> Result<LoginUpdate, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.preview_state.is_some() {
            self.set_preview_login_error(cx);
            return;
        }
        let state = self.login.as_mut().unwrap();
        state.busy = true;
        state.error = None;
        let attempt = state.input.entity_id();
        let task = cx.background_executor().spawn(async move {
            if crate::harness::screenshot_mode() {
                return Err(
                    "Sign-in is disabled in the offline preview. No credentials were changed."
                        .into(),
                );
            }
            work()
        });
        state.task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |panel, cx| {
                let Some(state) = panel.login.as_mut() else {
                    return;
                };
                if state.input.entity_id() != attempt || state.complete {
                    return;
                }
                state.busy = false;
                match result {
                    Ok(LoginUpdate::Prompt(prompt)) => {
                        state.focus_pending = true;
                        state.prompt = Some(prompt);
                    }
                    Ok(LoginUpdate::Complete { validation_warning }) => {
                        panel.complete_login(validation_warning, cx);
                    }
                    Err(error) => state.error = Some(error),
                }
                // Device authorization finishes automatically. Keep its code and
                // browser controls visible while the background poll is running.
                let poll_device = panel.login.as_ref().is_some_and(|state| {
                    !state.complete
                        && state.error.is_none()
                        && state
                            .prompt
                            .as_ref()
                            .is_some_and(|prompt| prompt.input_kind == AuthInputKind::DeviceCode)
                });
                if poll_device {
                    panel.submit_login(cx);
                } else {
                    panel.wait_for_login_callback(cx);
                }
                cx.notify();
            });
        }));
    }

    fn complete_login(&mut self, validation_warning: bool, cx: &mut Context<Self>) {
        let Some(state) = self.login.as_mut() else {
            return;
        };
        if state.complete {
            return;
        }
        state.complete = true;
        state.busy = false;
        state.callback_waiting = false;
        state.flow = None;
        state.prompt = None;
        state.input.update(cx, |input, cx| input.clear(cx));
        state.error = validation_warning.then(|| "Credentials were saved, but the provider could not be verified. Choose a model to try it. You do not need to reuse the sign-in code.".into());
        let provider = state.provider.map(|provider| provider.id.to_string());
        // The CLI and API-key paths notify the daemon on a throwaway
        // connection. Notify the affected session too so it receives the
        // refreshed routes immediately and can choose a model.
        if let Some(session_id) = self.login_target_session() {
            self.bridge.send(match provider {
                Some(provider) => Command::AuthChanged {
                    session_id,
                    provider,
                },
                None => Command::RefreshRuntime { session_id },
            });
        }
        crate::accounts::request_refresh();
        cx.notify();
    }

    /// The live session to notify after login, if any. An Accounts panel signs
    /// in on behalf of the chat it was opened from.
    fn login_target_session(&self) -> Option<String> {
        if let Some(source) = self.session_id.strip_prefix("accounts://") {
            // Drafts, settings pages and remote sessions have no local runtime.
            return (!source.is_empty() && !source.contains("://")).then(|| source.to_string());
        }
        self.can_refresh_account_runtime()
            .then(|| self.session_id.clone())
    }

    fn wait_for_login_callback(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.login.as_mut() else {
            return;
        };
        if state.complete || state.callback_task.is_some() || state.error.is_some() {
            return;
        }
        let Some(flow) = state
            .flow
            .as_ref()
            .filter(|flow| flow.has_callback_listener())
            .cloned()
        else {
            return;
        };
        let attempt = state.input.entity_id();
        state.callback_waiting = true;
        let (sender, receiver) = async_channel::unbounded();
        let task = cx.background_executor().spawn(async move {
            let result = flow.wait_for_callback_with_progress(|| {
                let _ = sender.send_blocking(None);
            });
            let _ = sender.send_blocking(Some(result));
        });
        state.callback_task = Some(cx.spawn(async move |this, cx| {
            let _worker = task;
            let mut exchanging = false;
            while let Ok(update) = receiver.recv().await {
                let done = update.is_some();
                let keep_going = this
                    .update(cx, |panel, cx| {
                        let Some(state) = panel.login.as_mut() else {
                            return false;
                        };
                        if state.input.entity_id() != attempt || state.complete {
                            return false;
                        }
                        match update {
                            None => {
                                exchanging = true;
                                state.authorized = true;
                                state.callback_waiting = false;
                                state.busy = true;
                            }
                            Some(result) => {
                                state.callback_waiting = false;
                                match result {
                                    Ok(result) => {
                                        panel.complete_login(result.validation_warning, cx)
                                    }
                                    Err(_) if state.busy && !exchanging => {} // Manual submission owns completion.
                                    Err(error) => {
                                        state.busy = false;
                                        state.error = Some(error.to_string());
                                    }
                                }
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if done || !keep_going {
                    break;
                }
            }
        }));
    }

    fn submit_login(&mut self, cx: &mut Context<Self>) {
        if self.preview_state.is_some() {
            if let Some(state) = self.login.as_mut() {
                state.input.update(cx, |input, cx| input.clear(cx));
            }
            self.set_preview_login_error(cx);
            return;
        }
        let Some(state) = self.login.as_mut() else {
            return;
        };
        if state.busy || state.complete {
            return;
        }
        let Some(provider) = state.provider else {
            return;
        };
        // Enter while the browser is expected to return must not fail the step.
        if provider.method != LoginMethod::ApiKey
            && state
                .prompt
                .as_ref()
                .is_some_and(|prompt| prompt.input_kind != AuthInputKind::DeviceCode)
            && !manual_input_visible(state)
        {
            return;
        }
        let secret = state.input.update(cx, |input, cx| input.take(cx));
        if provider.method == LoginMethod::ApiKey {
            if secret.trim().is_empty() {
                state.error = Some("Paste an API key first.".into());
                cx.notify();
                return;
            }
            let label = state.api_key_label.clone();
            self.run_login_task(
                move || {
                    let client = jcode_sdk::JcodeClient::connect(jcode_sdk::ConnectOptions {
                        client_name: "jcode-desktop-login".into(),
                        ensure_runtime: false,
                        ..Default::default()
                    })
                    .map_err(|_| {
                        "Could not connect to Jcode. Try again when the connection is restored."
                            .to_string()
                    })?;
                    let save_error = "Could not save this API key. Check the key and try again.";
                    if let Some(label) = label {
                        jcode_base::auth::save_labelled_api_key(provider.id, &label, secret.trim())
                            .map_err(|_| save_error)?;
                        client.notify_auth_changed(provider.id).map_err(|_| {
                            "The API key was saved, but Jcode could not reload it.".to_string()
                        })?;
                    } else {
                        client
                            .set_api_key(provider.id, secret.trim())
                            .map_err(|_| save_error)?;
                    }
                    Ok(LoginUpdate::Complete {
                        validation_warning: false,
                    })
                },
                cx,
            );
            return;
        }
        let (Some(flow), Some(prompt)) = (state.flow.clone(), state.prompt.as_ref()) else {
            return;
        };
        let kind = prompt.input_kind;
        if kind != AuthInputKind::DeviceCode && secret.trim().is_empty() {
            state.error = Some("Paste the code or callback URL from your browser first.".into());
            cx.notify();
            return;
        }
        self.run_login_task(
            move || {
                let result = match kind {
                    AuthInputKind::DeviceCode => flow.complete_device(),
                    AuthInputKind::CallbackUrl => flow.submit_callback(secret.trim()),
                    AuthInputKind::AuthCode => flow.submit_code(secret.trim()),
                    AuthInputKind::AuthCodeOrCallbackUrl => {
                        if secret.trim().starts_with("http") {
                            flow.submit_callback(secret.trim())
                        } else {
                            flow.submit_code(secret.trim())
                        }
                    }
                };
                let result = result.map_err(|e| e.to_string())?;
                Ok(LoginUpdate::Complete {
                    validation_warning: result.validation_warning,
                })
            },
            cx,
        );
    }

    fn render_remote_account_catalog(&self, host: &str, query: &str, cx: &App) -> gpui::Div {
        let theme = Theme::global();
        let machine = self
            .remote_machine_label()
            .unwrap_or_else(|| host.to_owned());
        let snapshot = crate::account_status::accounts_for_host(cx, Some(host));
        let accounts = snapshot
            .unwrap_or_default()
            .iter()
            .filter(|account| account.status != "not_configured" && !account.account_only());
        let query = query.trim().to_lowercase();
        let row = |account: &crate::accounts::Account, name: &str, icon: Option<&str>| {
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !account.display_name.to_lowercase().contains(&query)
            {
                return None;
            }
            let leading = icon.map_or_else(
                || crate::provider_mark::render(Some(&account.id), None, 14., theme.TEXT_DIM),
                |icon| div().flex_none().child(icon.to_owned()).into_any_element(),
            );
            Some(
                div()
                    .debug_selector({
                        let id = account.id.clone();
                        move || format!("remote-login-provider-{id}")
                    })
                    .rounded_full()
                    .bg(theme.INLINE_CODE_BG)
                    .px_3()
                    .py_1p5()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(leading)
                    .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(theme.TEXT_DIM)
                            .child(account.status_label()),
                    ),
            )
        };
        let mut rows = accounts
            .flat_map(|account| match account.login_entries() {
                Some(entries) => entries
                    .into_iter()
                    .filter_map(|entry| {
                        let identity = entry.report.identity.as_ref();
                        let name = identity
                            .map(|item| item.display_name.as_str())
                            .or(entry.label)
                            .unwrap_or(&account.display_name);
                        row(
                            account,
                            name,
                            identity.and_then(|item| item.icon.as_deref()),
                        )
                    })
                    .collect::<Vec<_>>(),
                None => row(account, &account.display_name, None)
                    .into_iter()
                    .collect(),
            })
            .peekable();
        let empty = rows.peek().is_none();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .debug_selector(|| "remote-login-catalog".into())
            .child(div().text_color(theme.TEXT_DIM).child(format!(
                "{machine} · Read only. To add an account, run {REMOTE_LOGIN_COMMAND} there."
            )))
            .when(empty, |body| {
                body.child(div().text_color(theme.TEXT_DIM).child(
                    if !query.is_empty() && snapshot.is_some() {
                        "No accounts match your search."
                    } else if snapshot.is_some() {
                        "No accounts reported."
                    } else {
                        "Account data unavailable."
                    },
                ))
            })
            .children(rows)
    }

    pub(super) fn render_login_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if self
            .login
            .as_ref()
            .is_some_and(|state| state.selection_only)
        {
            return None;
        }
        if let Some(state) = self.login.as_mut()
            && state.focus_pending
        {
            state.focus_pending = false;
            if state.provider.is_none() {
                state.search.focus_handle(cx).focus(window, cx);
            } else if state
                .provider
                .as_ref()
                .is_some_and(|provider| provider.method == LoginMethod::ApiKey)
                || manual_input_visible(state)
            {
                let focus = state.input.read(cx).focus_handle.clone();
                focus.focus(window, cx);
            } else {
                self.focus_handle.focus(window, cx);
            }
        }
        if let Some(state) = self.login.as_mut()
            && !state.browser_opened
            && let Some(prompt) = &state.prompt
        {
            state.browser_opened = true;
            if !cfg!(test) && self.preview_state.is_none() && !crate::harness::screenshot_mode() {
                cx.open_url(&prompt.auth_url);
            }
        }
        let state = self.login.as_ref()?;
        let theme = Theme::global();
        let remote_host = self.login_remote_host();
        let show_catalog = state.provider.is_none() && !state.complete && remote_host.is_none();
        let mut body = div().flex().flex_col().gap_2();
        // An in-progress sign-in shows its error inside the failed step.
        if let Some(error) = state
            .error
            .as_ref()
            .filter(|_| state.provider.is_none() || state.complete)
        {
            body = body.child(
                div()
                    .debug_selector(|| "login-error".into())
                    .text_color(theme.ERROR)
                    .child(error.clone()),
            );
        }
        if state.complete {
            let (status, choose_model_label) = completed_login_copy(
                state.provider.map(|provider| provider.id),
                self.login_target_session().is_some(),
            );
            if let Some(provider) = state.provider {
                body = body.child(state.steps(provider).render(
                    self.preview_state.is_some(),
                    Self::handle_login_step,
                    cx,
                ));
            }
            body = body
                .child(
                    div()
                        .debug_selector(|| "login-complete".into())
                        .text_color(if state.error.is_some() {
                            theme.WARN
                        } else {
                            theme.OK
                        })
                        .child(status),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(login_button("login-done", "Done").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.close_login_picker(cx);
                                if this.is_accounts_panel() {
                                    cx.emit(AccountsPanelClosed);
                                } else {
                                    this.focus_input(window, cx);
                                }
                            },
                        )))
                        .child(
                            login_button("login-choose-model", choose_model_label).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.close_login_picker(cx);
                                    if this.is_accounts_panel() {
                                        cx.emit(AccountsPanelChooseModel);
                                    } else {
                                        this.open_recovery_models(cx);
                                    }
                                }),
                            ),
                        ),
                );
        } else if let Some(provider) = state.provider {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(login_logo(&provider))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Sign in to {}", provider.display_name)),
                    ),
            );
            let status =
                connection::status_for(state.statuses.as_ref(), provider.id, state.status_loading);
            if matches!(status, ConnectionStatus::Expired | ConnectionStatus::Failed) {
                body = body.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.TEXT_DIM)
                        .child(status.detail()),
                );
            }
            body = body.child(state.steps(provider).render(
                self.preview_state.is_some(),
                Self::handle_login_step,
                cx,
            ));
        } else if let Some(host) = remote_host.as_deref() {
            body = body.child(self.render_remote_account_catalog(host, "", cx));
        } else {
            let providers = catalog::filtered_providers(
                &state.providers,
                &state.search.read(cx).text(),
                state.statuses.as_ref(),
                state.status_loading,
                state.usage.as_ref(),
            );
            if providers.is_empty() {
                body = body.child(
                    div()
                        .debug_selector(|| "login-search-empty".into())
                        .text_color(theme.TEXT_DIM)
                        .child("No accounts match your search."),
                );
            }
            let rows = self.render_account_catalog(&providers, cx);
            body = body.children(rows);
        }
        Some(
            div()
                .id("login-dialog")
                .debug_selector(|| "login-dialog".into())
                .absolute()
                .inset_0()
                .size_full()
                .bg(theme.PANEL_BG)
                .occlude()
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" && !event.is_held {
                        this.submit_login(cx);
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .p_3()
                .gap_2()
                .text_size(px(14.))
                .text_color(theme.TEXT)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .when(!show_catalog, |el| el.flex_1())
                                .whitespace_nowrap()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Accounts"),
                        )
                        .when(show_catalog, |el| {
                            el.child(
                                div()
                                    .debug_selector(|| "login-search".into())
                                    .flex_1()
                                    .min_w(px(144.))
                                    .child(state.search.clone()),
                            )
                        })
                        .when(show_catalog, |el| {
                            let running = state.live_test_all;
                            el.child(
                                login_button(
                                    "login-test-all",
                                    if running {
                                        "Testing all…"
                                    } else {
                                        "Test all"
                                    },
                                )
                                .when(running, |el| el.opacity(0.6))
                                .tooltip(|_, cx| {
                                    cx.new(|_| {
                                        super::meter::MeterTooltip(
                                            "Test all accounts · Uses quota or credit".into(),
                                        )
                                    })
                                    .into()
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.live_test_providers(None, cx)
                                    }),
                                ),
                            )
                        })
                        .child(
                            login_button(
                                "login-close",
                                if state.busy { "Cancel" } else { "Close" },
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.close_login_picker(cx);
                                    if this.is_accounts_panel() {
                                        cx.emit(AccountsPanelClosed);
                                    } else {
                                        this.focus_input(window, cx);
                                    }
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .id("login-body")
                        .track_scroll(&state.scroll)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn handle_login_step(
        &mut self,
        action: StepAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            StepAction::ChangeProvider => {
                self.close_login_picker(cx);
                self.open_login_picker(cx);
            }
            StepAction::EnterCallbackManually => {
                if let Some(state) = self.login.as_mut() {
                    state.manual_entry = true;
                    state.focus_pending = true;
                }
                cx.notify();
            }
            StepAction::Paste => self.paste_login(window, cx),
            StepAction::Submit => self.submit_login(cx),
            StepAction::Retry(provider) => self.select_login_provider(provider, cx),
        }
    }

    fn paste_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = &self.login {
            state.input.update(cx, |input, cx| input.paste(window, cx));
        }
    }
}

fn login_method_icon(method: LoginMethod) -> gpui::AnyElement {
    let (icon, label) = match method {
        LoginMethod::ApiKey => ("key", catalog::method_label(method)),
        LoginMethod::OAuth => ("browser", catalog::method_label(method)),
        LoginMethod::DeviceCode => ("computer", catalog::method_label(method)),
    };
    div()
        .debug_selector(move || format!("login-method-{icon}"))
        .flex_none()
        .flex()
        .items_center()
        .gap_1p5()
        .text_size(px(11.))
        .text_color(Theme::global().TEXT_DIM)
        .child(if method == LoginMethod::ApiKey {
            gpui::svg()
                .data(include_bytes!("../../../../../assets/icons/key.svg") as &'static [u8])
                .size(px(14.))
                .text_color(Theme::global().TEXT_DIM)
                .into_any_element()
        } else {
            crate::tool_icon::render(icon).into_any_element()
        })
        .child(label)
        .into_any_element()
}

fn login_logo(provider: &LoginProvider) -> gpui::AnyElement {
    let id = format!("login-logo-{}", provider.id);
    div()
        .debug_selector(move || id.clone())
        .size(px(22.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(match crate::accounts::logo(provider.id) {
            Some(bytes) => gpui::svg()
                .data(bytes)
                .size(px(20.))
                .text_color(Theme::global().TEXT)
                .into_any_element(),
            None => div()
                .child(crate::accounts::lettermark(provider.display_name))
                .into_any_element(),
        })
        .into_any_element()
}

fn login_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .px_4()
        .py_1p5()
        .rounded_full()
        .bg(Theme::global().ACCENT_DIM)
        .text_color(Theme::global().TEXT)
        .cursor_pointer()
        .hover(|el| el.bg(Theme::global().PANEL_BORDER))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn login_status_badges_and_search_are_visible(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new_accounts("login-test", None, crate::harness::spawn_inert(), cx)
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("accounts-panel").is_some());
        assert!(vcx.debug_bounds("login-status-openai").is_some());
        assert!(vcx.debug_bounds("login-refresh-status").is_none());
        assert!(vcx.debug_bounds("login-search").is_some());
        panel.read_with(vcx, |panel, _| {
            let state = panel.login.as_ref().unwrap();
            assert!(!state.status_loading);
            assert_eq!(
                state.statuses.as_ref().unwrap()["openai"],
                ConnectionStatus::Connected
            );
        });
        vcx.simulate_input("no-such-provider");
        assert!(vcx.debug_bounds("login-search-empty").is_some());
        assert!(vcx.debug_bounds("login-provider-openai").is_none());
        panel.update(vcx, |panel, cx| {
            panel
                .login
                .as_ref()
                .unwrap()
                .search
                .update(cx, |input, cx| input.set_content("OPENAI".into(), cx));
            cx.notify();
        });
        assert!(vcx.debug_bounds("login-provider-openai").is_some());
    }

    #[gpui::test]
    fn login_accounts_back_keeps_dedicated_panel_and_remote_does_not_probe(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new_accounts("login-test", None, crate::harness::spawn_inert(), cx)
        });
        panel.update(vcx, |panel, cx| {
            panel.login_command("/login openai-api", cx);
        });
        let back = vcx.debug_bounds("login-back").unwrap();
        vcx.simulate_click(back.center(), gpui::Modifiers::default());
        assert!(vcx.debug_bounds("accounts-panel").is_some());
        assert!(vcx.debug_bounds("login-provider-openai").is_some());
        panel.update(vcx, |panel, cx| {
            panel.close_login_picker(cx);
            panel.session_id = "accounts://ssh://test-host/session".into();
            panel.open_login_picker(cx);
            let state = panel.login.as_ref().unwrap();
            assert!(state.error.is_none());
            assert!(state.status_task.is_none());
        });
        assert!(vcx.debug_bounds("remote-login-catalog").is_some());
        assert!(vcx.debug_bounds("login-provider-openai").is_none());
    }

    #[gpui::test]
    fn native_login_is_clickable_private_and_preserves_draft(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("login-test".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.input.update(cx, |input, cx| {
                input.set_content("keep my draft".into(), cx)
            });
        });
        // The bar carries no method pill: provider switching lives in the
        // sidebar's quota row and the Accounts page.
        assert!(vcx.debug_bounds("panel-login").is_none());
        // Workspace tests exercise the footer opening a separate adjacent panel.
        panel.update(vcx, |panel, cx| panel.open_login_picker(cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("login-dialog").is_some());
        for _ in 0..20 {
            let dialog = vcx.debug_bounds("login-dialog").unwrap();
            let provider = vcx.debug_bounds("login-provider-openai-api").unwrap();
            if provider.bottom() < dialog.bottom() - px(20.) {
                break;
            }
            vcx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: dialog.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100.))),
                modifiers: gpui::Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
            });
            vcx.run_until_parked();
        }
        let button = vcx
            .debug_bounds("login-provider-openai-api")
            .expect("API key choice");
        vcx.simulate_click(button.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("login-submit").is_some(),
            "provider={:?}, dialog={:?}, choice={button:?}",
            panel.read_with(vcx, |p, _| p.login.as_ref().unwrap().provider.map(|p| p.id)),
            vcx.debug_bounds("login-dialog")
        );
        vcx.simulate_input("typed-private-value");
        panel.read_with(vcx, |panel, cx| {
            assert!(!panel.login.as_ref().unwrap().input.read(cx).content_empty());
            assert_eq!(panel.input.read(cx).content.as_ref(), "keep my draft");
        });
        vcx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                "dummy-secret-not-for-chat".into(),
            ))
        });
        let paste = vcx.debug_bounds("login-paste").expect("mouse paste action");
        vcx.simulate_click(paste.center(), gpui::Modifiers::default());
        panel.read_with(vcx, |panel, cx| {
            let state = panel.login.as_ref().unwrap();
            assert!(!state.input.read(cx).content_empty());
            let snapshot = serde_json::to_string(&panel.snapshot(cx)).unwrap();
            assert!(!snapshot.contains("dummy-secret"));
            assert!(snapshot.contains("keep my draft"));
            assert!(panel.items.is_empty());
        });
        let close = vcx.debug_bounds("login-close").unwrap();
        vcx.simulate_click(close.center(), gpui::Modifiers::default());
        panel.read_with(vcx, |panel, cx| {
            assert!(panel.login.is_none());
            assert_eq!(panel.input.read(cx).content.as_ref(), "keep my draft");
        });
        assert!(
            commands.try_recv().is_err(),
            "login secrets must never be sent as messages"
        );
    }

    #[gpui::test]
    fn login_completion_refreshes_routes_and_offers_model_selection(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("login-test".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.open_login_picker(cx);
            panel.run_login_task(
                || {
                    Ok(LoginUpdate::Complete {
                        validation_warning: true,
                    })
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(
            matches!(commands.try_recv(), Ok(Command::RefreshRuntime { session_id }) if session_id == "login-test")
        );
        panel.read_with(vcx, |panel, _| {
            let state = panel.login.as_ref().unwrap();
            assert!(state.complete);
            assert!(
                state
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("Credentials were saved")
            );
            assert!(panel.items.is_empty());
        });
        let choose = vcx
            .debug_bounds("login-choose-model")
            .expect("native post-login action");
        vcx.simulate_click(choose.center(), gpui::Modifiers::default());
        assert!(vcx.debug_bounds("recovery-model-picker").is_some());
        assert!(vcx.debug_bounds("login-dialog").is_none());
        assert!(
            commands.try_recv().is_err(),
            "login must not replay user prompts"
        );
    }

    #[gpui::test]
    fn claude_login_offers_model_choice_without_changing_the_source_session(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new_accounts("chat-session", None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            let state = panel.login.as_mut().unwrap();
            state.provider = state.client.resolve_provider("claude");
            panel.complete_login(false, cx);
        });
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::AuthChanged { session_id, provider })
                if session_id == "chat-session" && provider == "claude"
        ));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("login-done").is_some());
        let choose = vcx.debug_bounds("login-choose-model").unwrap();
        assert_eq!(
            completed_login_copy(Some("claude"), true),
            (
                "Claude connected. The session's model is unchanged. Pick a Claude model to switch.",
                "Choose Claude model",
            )
        );
        vcx.simulate_click(choose.center(), gpui::Modifiers::default());
        assert!(
            commands.try_recv().is_err(),
            "opening the model picker is not a switch or resend"
        );
        // Nothing live behind a draft, settings page or remote host.
        for source in ["startup://draft", "ssh://host/session", ""] {
            panel.update(vcx, |panel, _| {
                panel.session_id = format!("accounts://{source}");
                assert_eq!(panel.login_target_session(), None, "{source}");
            });
        }
    }

    #[gpui::test]
    fn login_slash_command_opens_ui_and_remote_login_never_touches_local_credentials(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "ssh://test-host/session".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            cx.set_global(crate::account_status::StatusAccounts(
                crate::accounts::parse(r#"{"providers":[{"id":"openai","status":"available"}]}"#)
                    .unwrap(),
            ));
            assert!(panel.handle_slash_command("/login openai", cx));
            let state = panel.login.as_ref().unwrap();
            assert!(state.error.is_none());
            assert!(state.provider.is_none());
            assert!(state.flow.is_none());
            assert!(state.task.is_none());
            assert!(!panel.login_command("/login-custom", cx));
        });
        assert!(vcx.debug_bounds("login-dialog").is_some());
        assert!(vcx.debug_bounds("remote-login-provider-claude").is_none());
        vcx.update(|_, cx| {
            cx.set_global(crate::account_status::RemoteStatusAccounts(HashMap::from(
                [(
                    "test-host".into(),
                    crate::accounts::parse(
                        r#"{"providers":[{"id":"claude","status":"available"}]}"#,
                    )
                    .unwrap(),
                )],
            )));
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("remote-login-provider-claude").is_some());
        assert!(vcx.debug_bounds("remote-login-provider-openai").is_none());
        assert!(vcx.debug_bounds("login-provider-openai").is_none());
    }

    #[gpui::test]
    fn login_unknown_provider_and_empty_key_have_native_recovery(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "login-test".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            assert!(panel.handle_slash_command("/login does-not-exist", cx));
            assert!(panel.login.as_ref().unwrap().error.is_some());
            assert!(panel.handle_slash_command("/login openai-api", cx));
            panel.submit_login(cx);
            assert_eq!(
                panel.login.as_ref().unwrap().error.as_deref(),
                Some("Paste an API key first.")
            );
            assert!(panel.login.as_ref().unwrap().task.is_none());
            assert!(panel.items.is_empty());
        });
        assert!(vcx.debug_bounds("login-paste").is_some());
    }
}

#[cfg(test)]
#[path = "panel_preview_login_tests.rs"]
mod preview_tests;

#[cfg(all(test, unix))]
#[path = "panel_login_flow_tests.rs"]
mod flow_tests;
