//! Regression coverage for cached, viewport-only model suggestions.
use super::*;

struct Fixture(Entity<PromptInput>);

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .pt(px(500.))
            .px(px(20.))
            .child(self.0.clone())
    }
}

fn routes(count: usize) -> Vec<jcode_sdk::ModelRouteInfo> {
    (0..count)
        .map(|index| jcode_sdk::ModelRouteInfo {
            account: None,
            icon: None,
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: format!("atlas-{index:04}"),
            provider: "OpenAI".into(),
            api_method: "openai-api-key".into(),
            available: true,
            detail: String::new(),
            usage: None,
        })
        .collect()
}

#[gpui::test]
fn model_suggestions_cache_invalidates_for_query_routes_current_and_groups(
    cx: &mut gpui::TestAppContext,
) {
    let input = cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {}));
    input.update(cx, |input, cx| {
        let mut routes = routes(8);
        input.set_model_routes(Vec::new(), &routes, None, cx);
        input.set_content("/model ".into(), cx);
        let collapsed = input.command_suggestions();
        assert_eq!(collapsed.len(), 5);
        assert!(Arc::ptr_eq(&collapsed, &input.command_suggestions()));

        // Changing only highlight must not rebuild the metadata vector.
        input.command_selection = 1;
        assert!(Arc::ptr_eq(&collapsed, &input.command_suggestions()));

        input.set_content("/model atlas-0007".into(), cx);
        let filtered = input.command_suggestions();
        assert!(!Arc::ptr_eq(&collapsed, &filtered));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].value, "/model openai-api:atlas-0007");

        routes[7].available = false;
        input.set_model_routes(Vec::new(), &routes, None, cx);
        let unavailable = input.command_suggestions();
        assert!(!Arc::ptr_eq(&filtered, &unavailable));
        assert!(unavailable.is_empty());

        input.set_content("/model ".into(), cx);
        let before_current = input.command_suggestions();
        input.set_current_model(Some("atlas-0006".into()), cx);
        let current = input.command_suggestions();
        assert!(!Arc::ptr_eq(&before_current, &current));
        assert_eq!(current[0].value, "/model openai-api:atlas-0006");
        assert!(current[0].active_choice);
        assert!(current[0].help.is_empty());

        let group = current.iter().find_map(|row| row.toggle.clone()).unwrap();
        input.toggle_model_group(group.clone(), cx);
        let expanded = input.command_suggestions();
        assert!(!Arc::ptr_eq(&current, &expanded));
        assert_eq!(expanded.len(), 9);
        assert_eq!(expanded[expanded.len() - 2].value, "Show fewer models");
        input.toggle_model_group(group, cx);
        let recollapsed = input.command_suggestions();
        assert!(!Arc::ptr_eq(&expanded, &recollapsed));
        assert_eq!(recollapsed.as_ref(), current.as_ref());
    });
}

#[gpui::test]
fn unchanged_runtime_routes_skip_rebuilding_the_catalog(cx: &mut gpui::TestAppContext) {
    let input = cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {}));
    input.update(cx, |input, cx| {
        let mut routes = routes(8);
        input.set_model_routes(Vec::new(), &routes, None, cx);
        input.set_content("/model ".into(), cx);
        let first = input.command_suggestions();
        let revision = input.suggestions_revision;

        input.set_model_routes(Vec::new(), &routes, None, cx);
        assert_eq!(input.suggestions_revision, revision);
        assert!(Arc::ptr_eq(&first, &input.command_suggestions()));

        input.set_model_routes(Vec::new(), &routes, Some("atlas-0006".into()), cx);
        assert!(input.command_suggestions()[0].active_choice);

        routes[7].available = false;
        input.set_model_routes(Vec::new(), &routes, Some("atlas-0006".into()), cx);
        assert!(
            !input
                .command_models
                .iter()
                .any(|m| m.ends_with("atlas-0007"))
        );

        // Offline fallback models replace the catalog, so the next identical
        // RuntimeInfo must restore routes rather than hit a stale cache.
        input.set_command_models(vec!["fallback".into()], cx);
        input.set_model_routes(Vec::new(), &routes, Some("atlas-0006".into()), cx);
        assert_eq!(input.command_models.len(), 7);
    });
}

#[gpui::test]
fn effort_choice_remains_active_as_the_keyboard_highlight_moves(cx: &mut gpui::TestAppContext) {
    let input = cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {}));
    input.update(cx, |input, cx| {
        input.set_effort_state(vec!["low", "medium", "high"], Some("medium".into()), cx);
        input.start_picker_search("/effort", Vec::new(), cx);
        let rows = input.command_suggestions();
        assert_eq!(input.command_selection, 1);
        assert_eq!(rows[1].value, "/effort medium");
        assert!(rows[1].active_choice);
        assert_eq!(rows[1].help, "Set reasoning effort");

        input.command_selection = 2;
        let rows = input.command_suggestions();
        assert!(!rows[2].active_choice);
        assert!(rows[1].active_choice);
    });
}

#[gpui::test]
fn model_suggestions_cache_survives_real_hover_selection(cx: &mut gpui::TestAppContext) {
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update(vcx, |input, cx| {
        input.set_model_routes(Vec::new(), &routes(40), None, cx);
        input.set_content("/model atlas".into(), cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    for (selector, selected) in [("slash-command-row-1", 1), ("slash-command-row-0", 0)] {
        let position = vcx.debug_bounds(selector).unwrap().center();
        assert!(
            vcx.debug_bounds("slash-command-scroll")
                .unwrap()
                .contains(&position)
        );
        vcx.update(|window, cx| {
            let before = input.read(cx).command_suggestions();
            window.simulate_mouse_move(position, cx);
            assert_eq!(input.read(cx).command_selection, selected);
            assert!(Arc::ptr_eq(&before, &input.read(cx).command_suggestions()));
            window.draw(cx).clear(cx);
            assert!(Arc::ptr_eq(&before, &input.read(cx).command_suggestions()));
        });
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds(selector)
                .unwrap()
                .contains(&vcx.debug_bounds("picker-keyboard-focus").unwrap().center())
        );
    }
}

#[gpui::test]
fn model_picker_virtualizes_thousand_routes_and_clicks_exact_last_route(
    cx: &mut gpui::TestAppContext,
) {
    let submitted = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = submitted.clone();
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| {
            PromptInput::new(cx, "test", move |text, _, _, _| {
                sink.borrow_mut().push(text)
            })
        }))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    let mut catalog = routes(1000);
    catalog[1].model = "atlas-0000-long".into();
    input.update(vcx, |input, cx| {
        input.set_model_routes(Vec::new(), &catalog, Some("atlas-0000-long".into()), cx);
        input.set_content("/model atlas".into(), cx);
        let rows = input.command_suggestions();
        assert_eq!(rows.len(), 1000);
        assert_eq!(rows[0].value, "/model openai-api:atlas-0000-long");
        assert_eq!(rows[999].value, "/model openai-api:atlas-0000");
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    // debug_bounds accepts static selectors. These test-only names are leaked
    // once for the process lifetime, never from production rendering.
    let selectors: Vec<&'static str> = (0..1000)
        .map(|index| {
            Box::leak(format!("slash-command-row-{index}").into_boxed_str()) as &'static str
        })
        .collect();
    let visible = selectors
        .iter()
        .filter(|selector| vcx.debug_bounds(selector).is_some())
        .count();
    assert!((2..50).contains(&visible), "painted {visible} of 1000 rows");
    assert!(vcx.debug_bounds("slash-command-row-999").is_none());

    input.update_in(vcx, |input, window, cx| {
        input.command_selection = 998;
        input.history_next(&HistoryNext, window, cx);
        assert_eq!(input.command_selection, 999);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    let last = vcx
        .debug_bounds("slash-command-row-999")
        .expect("last route is reachable");
    assert!(
        vcx.debug_bounds("slash-command-scroll")
            .unwrap()
            .contains(&last.center())
    );
    assert!(vcx.debug_bounds("slash-command-row-0").is_none());
    let visible = selectors
        .iter()
        .filter(|selector| vcx.debug_bounds(selector).is_some())
        .count();
    assert!((1..50).contains(&visible), "painted {visible} rows at end");
    vcx.simulate_click(last.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(
        submitted.borrow().as_slice(),
        ["/model openai-api:atlas-0000"]
    );
}

/// The picker's effort step has no hover, so each row keeps the level name.
/// The level's shape is drawn beside it, so the label holds no text glyph.
#[test]
fn effort_step_rows_keep_the_name_and_no_text_glyph() {
    use super::model_picker::effort_row_label;
    assert_eq!(effort_row_label("none"), "None");
    assert_eq!(effort_row_label("low"), "Low");
    assert_eq!(effort_row_label("medium"), "Medium");
    assert_eq!(effort_row_label("high"), "High");
    assert_eq!(effort_row_label("xhigh"), "xHigh");
    assert_eq!(effort_row_label("max"), "Max");
    assert_eq!(effort_row_label("swarm"), "Swarm");
}

/// Provider headers show the credential's quota bars and resets, not how it
/// signs in, and the highlighted model row carries its effort ladder.
#[gpui::test]
fn headers_show_quota_and_the_highlighted_row_offers_effort(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(crate::panel::usage::StatusAccounts(vec![
            crate::accounts::Account {
                id: "openai".into(),
                display_name: "OpenAI".into(),
                status: "available".into(),
                auth_kind: "OAuth".into(),
                method: String::new(),
                limits: Vec::new(),
                usage_reports: vec![crate::accounts::UsageReport {
                    models: None,
                    identity: None,
                    credits: None,
                    provider_name: "OpenAI (ChatGPT) (a@x)".into(),
                    account_label: None,
                    limits: vec![
                        crate::accounts::UsageLimit {
                            name: "5-hour window".into(),
                            usage_percent: 30.,
                            reset_in: Some("2h".into()),
                        },
                        crate::accounts::UsageLimit {
                            name: "7-day window".into(),
                            usage_percent: 100.,
                            reset_in: Some("2d 20h".into()),
                        },
                        crate::accounts::UsageLimit {
                            name: "7-day model window".into(),
                            usage_percent: 0.,
                            reset_in: Some("2d 20h".into()),
                        },
                    ],
                    extra_info: Vec::new(),
                    banked_reset: Some(crate::accounts::BankedReset {
                        provider: crate::accounts::ResetProvider::OpenAi,
                        available_count: 2,
                        usable_count: Some(2),
                        account_label: None,
                        expires_at: None,
                        cached_source: None,
                        session_reset_available: None,
                        limit_reached: false,
                        next_available_at: None,
                    }),
                }],
            },
        ]))
    });
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        let route = jcode_sdk::ModelRouteInfo {
            account: None,
            icon: None,
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: "gpt-5.6-sol".into(),
            provider: "OpenAI".into(),
            api_method: "openai-oauth".into(),
            available: true,
            detail: String::new(),
            usage: None,
        };
        input.set_model_routes(Vec::new(), &[route], None, cx);
        input.set_effort_state(
            crate::effort::ladder(None, Some("gpt-5.6-sol")),
            Some("high".into()),
            cx,
        );
        input.set_content("/model ".into(), cx);
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("model-picker-quota-0").is_some(),
        "quota beside the header"
    );
    assert!(vcx.debug_bounds("model-picker-quota-0-0").is_some());
    assert!(vcx.debug_bounds("model-picker-quota-0-1").is_some());
    assert!(
        vcx.debug_bounds("model-picker-auth-0").is_none(),
        "no Signed in badge"
    );
    assert!(vcx.debug_bounds("model-row-efforts-0").is_some());
    let medium = vcx
        .debug_bounds("model-row-effort-0-medium")
        .expect("medium mark on the highlighted row");
    vcx.simulate_click(medium.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    input.read_with(vcx, |input, _| {
        assert_eq!(input.row_effort("openai-oauth:gpt-5.6-sol"), Some("medium"));
    });

    vcx.simulate_window_resize(handle, size(px(320.), px(800.)));
    vcx.run_until_parked();
    let assert_quota_row = |vcx: &mut gpui::VisualTestContext| {
        let label = vcx.debug_bounds("model-picker-group-label-0").unwrap();
        let first = vcx.debug_bounds("model-picker-quota-0-0").unwrap();
        let second = vcx.debug_bounds("model-picker-quota-0-1").unwrap();
        let header = vcx.debug_bounds("model-picker-group-0").unwrap();
        assert!((label.center().y - first.center().y).abs() <= px(1.));
        let third = vcx.debug_bounds("model-picker-quota-0-2").unwrap();
        assert_eq!(first.center().y, second.center().y);
        assert_eq!(second.center().y, third.center().y);
        assert!(third.origin.x + third.size.width <= header.origin.x + header.size.width);
        assert!(first.size.width > px(30.) && second.size.width > px(30.));
        assert!(second.origin.x + second.size.width <= header.origin.x + header.size.width);
        for (window, selector) in [
            (first, "model-picker-quota-figure-0-0"),
            (second, "model-picker-quota-figure-0-1"),
            (third, "model-picker-quota-figure-0-2"),
        ] {
            let figure = vcx.debug_bounds(selector).unwrap();
            assert!(
                figure.origin.x + figure.size.width <= window.origin.x + window.size.width,
                "{selector}: {figure:?} is clipped by {window:?} in {header:?}"
            );
        }
    };
    assert_quota_row(vcx);

    input.update(vcx, |input, cx| {
        input.account_session_id = "paired://0123456789abcdef0123456789abcdef/session".into();
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("model-picker-quota-0").is_none(),
        "local quota is not shown for a remote session"
    );
    vcx.update(|_, cx| {
        let accounts = cx
            .global::<crate::account_status::StatusAccounts>()
            .0
            .clone();
        cx.set_global(crate::account_status::RemoteStatusAccounts(
            std::collections::HashMap::from([(
                "paired:0123456789abcdef0123456789abcdef".into(),
                accounts,
            )]),
        ));
    });
    input.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert_quota_row(vcx);
    input.update(vcx, |input, cx| {
        input.account_session_id =
            "startup://draft/remote/paired:0123456789abcdef0123456789abcdef/request".into();
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("model-picker-quota-0").is_some(),
        "remote draft uses its destination's quota"
    );
    input.update(vcx, |input, cx| {
        input.account_session_id =
            "startup://draft/remote/paired:ffffffffffffffffffffffffffffffff/request".into();
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("model-picker-quota-0").is_none(),
        "unknown remote draft never uses local quota"
    );
}

#[gpui::test]
fn source_rows_distinguish_direct_openai_keys_from_routed_openai_models(
    cx: &mut gpui::TestAppContext,
) {
    let route =
        |model: &str, provider: &str, api_method: &str, available| jcode_sdk::ModelRouteInfo {
            model: model.into(),
            provider: provider.into(),
            api_method: api_method.into(),
            available,
            detail: String::new(),
            account: None,
            icon: None,
            usage: None,
            speed_options: Vec::new(),
            reasoning_efforts: None,
        };
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(750.), px(800.)));
    for session in ["local", "paired://0123456789abcdef0123456789abcdef/work"] {
        let mut routes = vec![
            route("gpt-local", "OpenAI", "openai-oauth", true),
            route("openai/gpt-routed", "OpenAI", "openrouter", true),
            route("gpt-unavailable", "OpenAI", "openai-api-key", false),
        ];
        for configured in [false, true] {
            if configured {
                routes.push(route("gpt-direct", "OpenAI", "openai-api-key", true));
            }
            input.update_in(vcx, |input, window, cx| {
                window.focus(&input.focus_handle, cx);
                input.account_session_id = session.into();
                input.set_model_routes(Vec::new(), &routes, None, cx);
                input.start_picker_search("/model", Vec::new(), cx);
            });
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("model-picker-sources-pane").is_some());
            input.read_with(vcx, |input, _| {
                let sources = input.model_source_items();
                assert!(
                    sources.iter().any(|source| {
                        source.provider == "OpenRouter"
                            && source.logo == Some("openrouter")
                            && source.label == "OpenRouter · OpenAI"
                    }),
                    "{session}: OpenRouter is the credential, not its endpoint"
                );
                assert_eq!(
                    sources
                        .iter()
                        .filter(|source| {
                            source.provider == "OpenAI" && source.label.contains("API key")
                        })
                        .count(),
                    usize::from(configured),
                    "{session}: show only a real direct OpenAI key",
                );
            });
        }
    }
}

fn billing_route(
    model: &str,
    provider: &str,
    method: &str,
    account: Option<&str>,
) -> jcode_sdk::ModelRouteInfo {
    jcode_sdk::ModelRouteInfo {
        model: model.into(),
        provider: provider.into(),
        api_method: method.into(),
        account: account.map(str::to_owned),
        available: true,
        detail: String::new(),
        icon: None,
        usage: None,
        speed_options: Vec::new(),
        reasoning_efforts: None,
    }
}

#[gpui::test]
fn picker_sources_name_the_service_for_direct_and_compatible_api_keys(
    cx: &mut gpui::TestAppContext,
) {
    let routes = [
        billing_route(
            "deepseek-v4-flash",
            "OpenCode Go",
            "openai-compatible:opencode-go",
            None,
        ),
        billing_route(
            "deepseek-v4-pro",
            "OpenCode Go",
            "openai-compatible:opencode-go",
            Some("opencode-go:work"),
        ),
        billing_route(
            "kimi-k2.5",
            "OpenCode Go",
            "openai-compatible:opencode-go",
            Some("opencode-go:home"),
        ),
        billing_route(
            "custom-model",
            "North Inference",
            "openai-compatible:north",
            None,
        ),
        billing_route("gpt-5.6-pro", "OpenAI", "openai-api-key", None),
    ];
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(640.), px(800.)));
    for session in ["local", "paired://0123456789abcdef0123456789abcdef/work"] {
        input.update_in(vcx, |input, window, cx| {
            window.focus(&input.focus_handle, cx);
            input.account_session_id = session.into();
            input.set_model_routes(Vec::new(), &routes, None, cx);
            input.start_picker_search("/model", Vec::new(), cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("model-picker-sources-pane").is_some());
        input.read_with(vcx, |input, _| {
            let sources = input.model_source_items();
            let direct = sources
                .iter()
                .find(|source| source.provider == "OpenAI")
                .unwrap();
            assert_eq!(direct.label, "OpenAI · API key", "{session}");
            assert_eq!(direct.logo, Some("openai"));
            for source in sources.iter().filter(|source| {
                source.provider == "OpenCode Go" || source.provider == "North Inference"
            }) {
                assert_ne!(source.logo, Some("openai"), "{}: {session}", source.label);
                assert!(
                    source.label.starts_with(&source.provider),
                    "{}: {session}",
                    source.label
                );
            }
            for label in [
                "OpenCode Go · API key",
                "OpenCode Go · work · API key",
                "OpenCode Go · home · API key",
                "North Inference · API key",
            ] {
                assert!(
                    sources.iter().any(|source| source.label == label),
                    "{session}: missing {label}"
                );
            }
        });
    }
}

#[gpui::test]
fn chatgpt_web_picker_shows_only_quota_attributed_to_the_browser_account(
    cx: &mut gpui::TestAppContext,
) {
    use crate::account_status::{RemoteStatusAccounts, StatusAccounts};

    const PAIRED: &str = "0123456789abcdef0123456789abcdef";
    let mut accounts = quota_accounts(Some(90.));
    let mut browser = accounts[0].usage_reports[0].clone();
    browser.account_label = Some("browser".into());
    browser.limits[0].usage_percent = 27.;
    accounts[0].usage_reports[0].account_label = None;
    accounts[0].usage_reports[0].provider_name.push_str(" ✦");
    accounts[0].usage_reports.push(browser);
    cx.update(|cx| {
        cx.set_global(StatusAccounts(accounts.clone()));
        cx.set_global(RemoteStatusAccounts(
            [(format!("paired:{PAIRED}"), accounts)].into(),
        ));
    });
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    let model = jcode_provider_core::CHATGPT_WEB_MODEL;
    vcx.simulate_window_resize(handle, size(px(640.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    for session in ["local".to_owned(), format!("paired://{PAIRED}/work")] {
        for account in [
            None,
            Some("openai"),
            Some("openai:other"),
            Some("openai:browser"),
        ] {
            input.update(vcx, |input, cx| {
                input.account_session_id = session.clone();
                input.set_model_routes(
                    Vec::new(),
                    &[billing_route(model, "OpenAI", "chatgpt-web", account)],
                    None,
                    cx,
                );
                cx.notify();
            });
            vcx.run_until_parked();
            let attributed = account == Some("openai:browser");
            input.read_with(vcx, |input, cx| {
                assert!(
                    input
                        .model_source_items()
                        .iter()
                        .any(|source| source.label == "ChatGPT Web")
                );
                let used = input
                    .route_quota(model, cx)
                    .map(|quota| quota.windows[0].used);
                assert_eq!(used, attributed.then_some(27.), "{session}: {account:?}");
            });
            assert_eq!(
                vcx.debug_bounds("model-picker-quota-0").is_some(),
                attributed,
                "{session}: {account:?}"
            );
        }
    }
}

/// A credit-billed account (Cursor's billing cycle) draws a usage bar with the
/// amount spent and the reset, like a quota window, not a line of text.
#[gpui::test]
fn credit_billed_headers_draw_a_bar_with_amount_and_reset(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(crate::panel::usage::StatusAccounts(vec![
            crate::accounts::Account {
                id: "cursor".into(),
                display_name: "Cursor".into(),
                status: "available".into(),
                auth_kind: "OAuth".into(),
                method: String::new(),
                limits: Vec::new(),
                usage_reports: vec![crate::accounts::UsageReport {
                    models: None,
                    identity: None,
                    credits: Some(crate::accounts::Credits {
                        known: true,
                        summary: "$59.78 of $700.00 used".into(),
                        used_fraction: Some(59.78 / 700.),
                        balance: Some(640.22),
                        used: Some(59.78),
                        limit: Some(700.),
                        unit: Some(jcode_base::usage::CreditUnit::Usd),
                        resets_at: Some("2999-01-01T00:00:00Z".into()),
                        resets_estimated: false,
                    }),
                    provider_name: "Cursor Team".into(),
                    account_label: None,
                    limits: Vec::new(),
                    extra_info: Vec::new(),
                    banked_reset: None,
                }],
            },
        ]))
    });
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        let route = jcode_sdk::ModelRouteInfo {
            account: None,
            icon: None,
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: "composer-2".into(),
            provider: "Cursor".into(),
            api_method: "cursor".into(),
            available: true,
            detail: String::new(),
            usage: None,
        };
        input.set_model_routes(Vec::new(), &[route], None, cx);
        input.set_content("/model ".into(), cx);
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("model-picker-credit-0").is_some(),
        "credit meter beside the header"
    );
    let bar = vcx
        .debug_bounds("model-picker-credit-bar-0")
        .expect("the usage bar of a credit-billed account");
    assert!(bar.size.width > px(0.) && bar.size.height > px(0.));
}

/// A workspace Business login with a monthly cap and a zero prepaid balance
/// draws the cap's remaining credits in the picker header, not `0/2.5k`.
#[gpui::test]
fn business_credit_header_uses_the_monthly_cap_remaining(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(crate::panel::usage::StatusAccounts(vec![
            crate::accounts::Account {
                id: "openai".into(),
                display_name: "OpenAI".into(),
                status: "available".into(),
                auth_kind: "OAuth".into(),
                method: String::new(),
                limits: Vec::new(),
                usage_reports: vec![crate::accounts::UsageReport {
                    models: None,
                    identity: Some(crate::accounts::LoginIdentity {
                        label: "business".into(),
                        display_name: "Business".into(),
                        icon: None,
                        kind: crate::accounts::LoginKind::Credits,
                        active: true,
                    }),
                    credits: Some(crate::accounts::Credits {
                        known: true,
                        summary: "0 credits left · 125.5 of 2500 credits used".into(),
                        used_fraction: Some(125.5 / 2500.),
                        balance: Some(0.0),
                        used: Some(125.5),
                        limit: Some(2500.),
                        unit: Some(jcode_base::usage::CreditUnit::Credits),
                        resets_at: Some("2026-12-01T00:00:00Z".into()),
                        resets_estimated: false,
                    }),
                    provider_name: "OpenAI (ChatGPT)".into(),
                    account_label: Some("business".into()),
                    limits: Vec::new(),
                    extra_info: Vec::new(),
                    banked_reset: None,
                }],
            },
        ]))
    });
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        let route = jcode_sdk::ModelRouteInfo {
            account: Some("openai:business".into()),
            icon: None,
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: "gpt-6".into(),
            provider: "OpenAI".into(),
            api_method: "openai-oauth@business".into(),
            available: true,
            detail: String::new(),
            usage: None,
        };
        input.set_model_routes(Vec::new(), &[route], None, cx);
        input.set_content("/model ".into(), cx);
    });
    vcx.run_until_parked();
    let key = input
        .read_with(vcx, |input, _| input.model_details.keys().next().cloned())
        .expect("the Business route detail");
    let quota = input
        .read_with(vcx, |input, cx| input.route_quota(&key, cx))
        .expect("the Business route quota");
    assert_eq!(quota.compact_credit.as_deref(), Some("2.4k/2.5k"));
    assert!(
        vcx.debug_bounds("model-picker-credit-0").is_some(),
        "credit meter beside the Business header"
    );
}

fn account_routes() -> Vec<jcode_sdk::ModelRouteInfo> {
    ["claude-otter", "claude-fox", "claude-panda"]
        .into_iter()
        .map(|label| jcode_sdk::ModelRouteInfo {
            account: Some(format!("claude:{label}")),
            icon: Some(
                jcode_session_types::account_icon::account_icon(label, None).replace("🦊", "🚀"),
            ),
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: "claude-opus-4-8".into(),
            provider: "Anthropic".into(),
            api_method: format!("claude-oauth@{label}"),
            available: true,
            detail: String::new(),
            usage: None,
        })
        .collect()
}

#[gpui::test]
fn the_same_model_lists_one_route_per_account_and_marks_the_serving_one(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(900.)));
    input.update(vcx, |input, cx| {
        input.set_model_routes(
            Vec::new(),
            &account_routes(),
            Some("claude-opus-4-8".into()),
            cx,
        );
        input.set_current_account(Some("claude:claude-fox".into()), cx);
        input.set_content("/model ".into(), cx);
        let rows = input.command_suggestions();
        let models: Vec<_> = rows
            .iter()
            .filter(|row| row.value.starts_with("/model "))
            .collect();
        assert_eq!(models.len(), 3, "one selectable route per account");
        let specs: HashSet<_> = models.iter().map(|row| row.value.clone()).collect();
        assert_eq!(specs.len(), 3, "each account has its own spec");
        let active: Vec<_> = models.iter().filter(|row| row.active_choice).collect();
        assert_eq!(active.len(), 1);
        assert!(
            active[0].value.contains("claude-fox"),
            "the account the session runs on is the marked one: {}",
            active[0].value
        );
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    let icons: Vec<_> = (0..12)
        .filter_map(|index| {
            let selector = Box::leak(format!("model-picker-account-icon-{index}").into_boxed_str())
                as &'static str;
            vcx.debug_bounds(selector)
        })
        .collect();
    assert_eq!(icons.len(), 3, "every account group leads with its icon");
    let active_marks = (0..12)
        .filter(|index| {
            let selector =
                Box::leak(format!("model-picker-account-active-{index}").into_boxed_str())
                    as &'static str;
            vcx.debug_bounds(selector).is_some()
        })
        .count();
    assert_eq!(
        active_marks, 1,
        "only the serving account's group says active"
    );
    for index in 0..12 {
        let label =
            Box::leak(format!("model-picker-group-label-{index}").into_boxed_str()) as &'static str;
        let icon = Box::leak(format!("model-picker-account-icon-{index}").into_boxed_str())
            as &'static str;
        if let (Some(label), Some(icon)) = (vcx.debug_bounds(label), vcx.debug_bounds(icon)) {
            assert!(
                icon.right() <= label.left(),
                "icon first: {icon:?} {label:?}"
            );
            assert_eq!(
                icon.top() < label.bottom() && label.top() < icon.bottom(),
                true,
                "one line"
            );
        }
    }
}

#[gpui::test]
fn every_account_group_and_the_serving_marker_are_reachable_in_a_short_window(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::input::bind_keys);
    let labels = [
        "claude-otter",
        "claude-fox",
        "claude-panda",
        "claude-hare",
        "claude-wren",
    ];
    let routes: Vec<_> = labels
        .into_iter()
        .flat_map(|label| {
            ["claude-opus-4-8", "claude-sonnet-5-5"].map(|model| jcode_sdk::ModelRouteInfo {
                account: Some(format!("claude:{label}")),
                icon: Some("🦊".into()),
                speed_options: Vec::new(),
                reasoning_efforts: None,
                model: model.into(),
                provider: "Anthropic".into(),
                api_method: format!("claude-oauth@{label}"),
                available: true,
                detail: String::new(),
                usage: None,
            })
        })
        .collect();
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(640.)));
    input.update(vcx, |input, cx| {
        input.set_model_routes(Vec::new(), &routes, Some("claude-opus-4-8".into()), cx);
        input.set_current_account(Some("claude:claude-wren".into()), cx);
        input.set_content("/model ".into(), cx);
    });
    vcx.update(|window, cx| {
        let focus = input.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
    });
    vcx.run_until_parked();
    let rows = input.read_with(vcx, |input, _| input.command_suggestions().len());
    let mut headers = HashSet::new();
    let mut active_seen = false;
    let visible = |vcx: &mut gpui::VisualTestContext, name: String| {
        let viewport = vcx.debug_bounds("slash-command-scroll")?;
        vcx.debug_bounds(Box::leak(name.into_boxed_str()))
            .filter(|bounds| bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom())
    };
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let on_screen = (0..rows)
        .filter(|index| visible(vcx, format!("model-picker-group-label-{index}")).is_some())
        .count();
    assert!(
        on_screen < labels.len(),
        "the window must be too short to show every group"
    );
    for step in 0..rows {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let viewport = vcx.debug_bounds("slash-command-scroll").expect("list");
        let focus = vcx
            .debug_bounds("picker-keyboard-focus")
            .expect("a highlighted row");
        assert!(
            focus.top() >= viewport.top() && focus.bottom() <= viewport.bottom(),
            "step {step}: the highlighted row is outside the list: {focus:?} in {viewport:?}"
        );
        for index in 0..rows {
            if visible(vcx, format!("model-picker-group-label-{index}")).is_some() {
                headers.insert(index);
            }
            active_seen |= visible(vcx, format!("model-picker-account-active-{index}")).is_some();
        }
        vcx.simulate_keystrokes("down");
        vcx.run_until_parked();
    }
    assert_eq!(
        headers.len(),
        labels.len(),
        "groups that were ever on screen: {headers:?}"
    );
    assert!(
        active_seen,
        "the serving account's marker never came into view"
    );
}

#[gpui::test]
fn the_wheel_scrolls_the_model_list_down_to_its_last_account_group(cx: &mut gpui::TestAppContext) {
    let routes: Vec<_> = [
        "claude-otter",
        "claude-fox",
        "claude-panda",
        "claude-hare",
        "claude-wren",
    ]
    .into_iter()
    .flat_map(|label| {
        ["claude-opus-4-8", "claude-sonnet-5-5"].map(|model| jcode_sdk::ModelRouteInfo {
            account: Some(format!("claude:{label}")),
            icon: Some("🦊".into()),
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: model.into(),
            provider: "Anthropic".into(),
            api_method: format!("claude-oauth@{label}"),
            available: true,
            detail: String::new(),
            usage: None,
        })
    })
    .collect();
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(640.)));
    input.update(vcx, |input, cx| {
        input.set_model_routes(Vec::new(), &routes, Some("claude-opus-4-8".into()), cx);
        input.set_content("/model ".into(), cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let viewport = vcx.debug_bounds("slash-command-scroll").expect("list");
    let last_group = input.read_with(vcx, |input, _| {
        input
            .command_suggestions()
            .iter()
            .rposition(|row| row.header.is_some())
            .expect("groups")
    });
    let label = Box::leak(format!("model-picker-group-label-{last_group}").into_boxed_str())
        as &'static str;
    assert!(
        vcx.debug_bounds(label).is_none(),
        "the last group starts below the fold"
    );
    let mut reached = false;
    for _ in 0..40 {
        vcx.simulate_event(gpui::ScrollEvent {
            position: viewport.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-120.))),
            ..Default::default()
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        if vcx
            .debug_bounds(label)
            .is_some_and(|bounds| bounds.bottom() <= viewport.bottom())
        {
            reached = true;
            break;
        }
    }
    assert!(
        reached,
        "the wheel never brought the last group's header into view"
    );
}

#[gpui::test]
fn picker_arrows_stop_at_both_ends_where_a_card_wraps(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    input.update(vcx, |input, cx| {
        input.set_model_routes(Vec::new(), &routes(2), None, cx);
        input.set_content("/model ".into(), cx);
        input.command_selection = 0;
    });
    vcx.update(|window, cx| {
        let focus = input.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
    });
    vcx.run_until_parked();
    let rows = input.read_with(vcx, |input, _| input.command_suggestions().len());
    assert!(rows >= 3, "the picker has rows to walk through");
    let selected = |vcx: &mut gpui::VisualTestContext| {
        input.read_with(vcx, |input, _| input.command_selection)
    };
    vcx.simulate_keystrokes("up");
    assert_eq!(selected(vcx), 0, "Up on the first row keeps it highlighted");
    for _ in 0..rows + 2 {
        vcx.simulate_keystrokes("down");
    }
    assert_eq!(selected(vcx), rows - 1, "Down stops on the last row");
}

/// A Cursor catalog that grouped `deepseek-v41-flash-1017-{none,low,...,max}`
/// into one row shows one picker row, and that row's own effort icons pick the
/// level: the levels the row lists, not the ladder its name would infer.
#[gpui::test]
fn a_grouped_cursor_row_is_one_row_with_its_own_effort_icons(cx: &mut gpui::TestAppContext) {
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        let route = jcode_sdk::ModelRouteInfo {
            account: None,
            icon: None,
            speed_options: Vec::new(),
            reasoning_efforts: Some(["low", "high", "max"].map(String::from).into()),
            model: "deepseek-v41-flash-1017".into(),
            provider: "Cursor".into(),
            api_method: "cursor".into(),
            available: true,
            detail: String::new(),
            usage: None,
        };
        input.set_model_routes(Vec::new(), &[route], None, cx);
        input.set_content("/model ".into(), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("model-row-efforts-0").is_some());
    assert!(
        vcx.debug_bounds("model-row-efforts-1").is_none(),
        "one row for the model, not one per level"
    );
    assert!(vcx.debug_bounds("model-row-effort-0-max").is_some());
    assert!(
        vcx.debug_bounds("model-row-effort-0-medium").is_none(),
        "only the levels the row lists"
    );
    let low = vcx
        .debug_bounds("model-row-effort-0-low")
        .expect("low mark on the row");
    vcx.simulate_click(low.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    input.read_with(vcx, |input, _| {
        let spec = input.model_details.keys().next().cloned().unwrap();
        assert_eq!(input.row_effort(&spec), Some("low"));
    });
}

fn two_provider_routes() -> Vec<jcode_sdk::ModelRouteInfo> {
    let mut routes = routes(2);
    let template = routes[0].clone();
    routes.extend((0..2).map(|index| jcode_sdk::ModelRouteInfo {
        model: format!("claude-{index}"),
        provider: "Anthropic".into(),
        api_method: "anthropic-api-key".into(),
        ..template.clone()
    }));
    routes
}

#[gpui::test]
fn favorites_source_shows_only_favorite_routes(cx: &mut gpui::TestAppContext) {
    crate::config::set_hidden_models(&[]).unwrap();
    let input = cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {}));
    input.update(cx, |input, cx| {
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        let favorite = input.command_models[0].clone();
        crate::config::set_favorite_models(std::slice::from_ref(&favorite)).unwrap();
        input.start_picker_search("/model", Vec::new(), cx);
        assert!(input.toggle_source_focus(cx));
        assert!(input.step_source_selection(-1, cx));
        assert!(input.accept_source_row(cx));
        let rows = input.command_suggestions();
        let models: Vec<_> = rows
            .iter()
            .filter_map(|row| row.value.strip_prefix("/model "))
            .collect();
        assert_eq!(models, [favorite.as_str()]);
        assert!(
            rows.iter()
                .filter(|row| row.value.starts_with("/model "))
                .all(|row| row.detail.is_none())
        );
    });
    crate::config::set_favorite_models(&[]).unwrap();
}

#[gpui::test]
fn sources_pane_tab_arrows_and_enter_narrow_the_model_list(cx: &mut gpui::TestAppContext) {
    crate::config::set_hidden_models(&[]).unwrap();
    let input = cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {}));
    input.update(cx, |input, cx| {
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
        assert!(input.model_two_pane());
        let all = input.command_suggestions();
        assert!(all.iter().any(|row| row.header.is_some()));

        assert!(input.toggle_source_focus(cx));
        let sources: Vec<_> = input
            .model_source_items()
            .iter()
            .map(|item| item.label.clone())
            .collect();
        assert_eq!(sources.first().map(String::as_str), Some("Favorites"));
        assert_eq!(
            sources.len(),
            4,
            "Favorites, All, and one source per provider: {sources:?}"
        );

        // Down, Enter: the list narrows to that source, headerless (its
        // header is pinned), and the keyboard returns to the models.
        assert!(input.step_source_selection(1, cx));
        assert!(input.accept_source_row(cx));
        assert!(input.model_sources.group().is_some());
        let narrowed = input.command_suggestions();
        let models: Vec<_> = narrowed
            .iter()
            .filter_map(|row| row.value.strip_prefix("/model "))
            .collect();
        assert_eq!(models.len(), 2, "{models:?}");
        let prefix = models[0].split(':').next().unwrap().to_owned();
        assert!(models.iter().all(|model| model.starts_with(&prefix)));
        assert!(narrowed.iter().all(|row| row.header.is_none()));
        assert!(!narrowed.iter().any(|row| row.value == "Filter models"));
        assert!(!input.step_source_selection(1, cx));

        // Typing while Sources has the keyboard filters sources only.
        assert!(input.toggle_source_focus(cx));
        let content = input.content.clone();
        assert!(input.type_into_sources("anthro", cx));
        assert_eq!(input.content, content);
        let filtered = input.model_source_items();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].provider, "Anthropic");
        assert!(input.type_into_sources("", cx));
        assert_eq!(input.model_sources.query_for_test(), "anthr");
    });
}

#[gpui::test]
fn filter_footer_and_switches_change_visibility(cx: &mut gpui::TestAppContext) {
    crate::config::set_hidden_models(&[]).unwrap();
    crate::config::set_favorite_models(&[]).unwrap();
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("model-source-favorites-icon").is_some());
    let star = vcx
        .debug_bounds("model-favorite-0")
        .expect("favorite button");
    vcx.simulate_click(star.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(crate::config::favorite_models().len(), 1);
    let footer = vcx
        .debug_bounds("model-picker-filter")
        .expect("filter button");
    vcx.simulate_click(footer.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(input.read_with(vcx, |input, _| input.model_stage
        == model_stage::ModelStage::Manage));
    let toggle = vcx
        .debug_bounds("model-filter-switch-1-on")
        .expect("model switch");
    vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(crate::config::hidden_models().len(), 1);
    assert!(vcx.debug_bounds("model-filter-switch-1-off").is_some());
    let bulk = vcx
        .debug_bounds("model-filter-switch-0-off")
        .expect("show all switch");
    vcx.simulate_click(bulk.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(crate::config::hidden_models().is_empty());
    crate::config::set_hidden_models(&[]).unwrap();
    crate::config::set_favorite_models(&[]).unwrap();
}

#[gpui::test]
fn filter_footer_opens_on_a_draft(cx: &mut gpui::TestAppContext) {
    crate::config::set_hidden_models(&[]).unwrap();
    crate::config::set_favorite_models(&[]).unwrap();
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_pending_session(true, cx);
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    vcx.run_until_parked();
    let footer = vcx
        .debug_bounds("model-picker-filter")
        .expect("filter button");
    vcx.simulate_click(footer.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(input.read_with(vcx, |input, _| input.model_stage
        == model_stage::ModelStage::Manage));
    assert!(vcx.debug_bounds("model-filter-switch-1-on").is_some());
}

#[gpui::test]
fn inline_model_menu_keeps_the_single_list(cx: &mut gpui::TestAppContext) {
    let input = cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {}));
    input.update(cx, |input, cx| {
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.set_content("/model ".into(), cx);
        assert!(!input.model_two_pane());
        assert!(!input.toggle_source_focus(cx));
    });
}

#[gpui::test]
fn two_pane_picker_renders_sources_beside_models_and_pins_the_chosen_header(
    cx: &mut gpui::TestAppContext,
) {
    crate::config::set_hidden_models(&[]).unwrap();
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    vcx.run_until_parked();
    let sources = vcx
        .debug_bounds("model-picker-sources-pane")
        .expect("Sources column");
    let models = vcx
        .debug_bounds("model-picker-models-pane")
        .expect("Models column");
    assert!(sources.right() <= models.left(), "{sources:?} {models:?}");
    assert!(vcx.debug_bounds("model-source-filter").is_some());
    assert!(vcx.debug_bounds("model-picker-pinned-header").is_none());

    let row = vcx
        .debug_bounds("model-source-row-2")
        .expect("a source row");
    vcx.simulate_click(row.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("model-picker-pinned-header").is_some(),
        "the chosen source's header is pinned above the list"
    );
    assert!(input.read_with(vcx, |input, _| input.model_sources.group().is_some()));

    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    assert!(input.read_with(vcx, |input, _| input.model_sources.focused_for_test()));
    // Typing goes to the Sources filter, Enter picks, focus returns.
    vcx.simulate_keystrokes("a l l enter");
    vcx.run_until_parked();
    input.read_with(vcx, |input, _| {
        assert!(!input.model_sources.focused_for_test());
        assert!(input.model_sources.group().is_none(), "All chosen");
        assert!(input.content.is_empty(), "model query untouched");
    });
    assert!(vcx.debug_bounds("model-picker-pinned-header").is_none());
}

#[gpui::test]
fn clicking_model_search_returns_keyboard_focus_from_sources_to_models(
    cx: &mut gpui::TestAppContext,
) {
    crate::config::set_hidden_models(&[]).unwrap();
    cx.update(crate::input::bind_keys);
    let submitted = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = submitted.clone();
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| {
            PromptInput::new(cx, "test", move |text, _, _, _| {
                sink.borrow_mut().push(text)
            })
        }))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    vcx.run_until_parked();

    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    assert!(input.read_with(vcx, |input, _| input.model_sources.focused_for_test()));

    let search = vcx
        .debug_bounds("picker-search-field")
        .expect("model search field");
    vcx.simulate_click(search.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(!input.read_with(vcx, |input, _| input.model_sources.focused_for_test()));

    vcx.simulate_keystrokes("c l a u d e - x backspace 1");
    vcx.run_until_parked();
    input.read_with(vcx, |input, _| {
        assert!(!input.model_sources.focused_for_test());
        assert_eq!(input.model_sources.query_for_test(), "");
        assert_eq!(input.content, "claude-1");
    });

    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        submitted.borrow().as_slice(),
        ["/model claude-api:claude-1"]
    );
}

#[gpui::test]
fn pasting_while_sources_has_focus_filters_sources_not_models(cx: &mut gpui::TestAppContext) {
    crate::config::set_hidden_models(&[]).unwrap();
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    vcx.run_until_parked();

    vcx.simulate_keystrokes("c l a");
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    assert!(input.read_with(vcx, |input, _| input.model_sources.focused_for_test()));

    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("Anthro".into())));
    vcx.dispatch_action(Paste);
    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("pic\n".into())));
    vcx.dispatch_action(PastePlainText);
    vcx.run_until_parked();
    input.read_with(vcx, |input, _| {
        assert!(input.model_sources.focused_for_test());
        assert_eq!(input.model_sources.query_for_test(), "Anthropic");
        assert_eq!(input.content, "cla");
        assert!(input.attachments.is_empty());
    });
}

#[gpui::test]
fn the_model_picker_keeps_a_usable_models_column_in_a_narrow_window(cx: &mut gpui::TestAppContext) {
    crate::config::set_hidden_models(&[]).unwrap();
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    for width in [420.0_f32, 600.0, 900.0, 1400.0] {
        vcx.simulate_window_resize(handle, size(px(width), px(800.)));
        input.update_in(vcx, |input, window, cx| {
            window.focus(&input.focus_handle, cx);
            input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
            input.start_picker_search("/model", Vec::new(), cx);
        });
        vcx.run_until_parked();
        let models = vcx
            .debug_bounds("model-picker-models-pane")
            .expect("Models column");
        assert!(
            models.size.width >= px(300.0),
            "the model list stays readable at {width} pt: {models:?}"
        );
        let popup = vcx
            .debug_bounds("slash-command-overlay")
            .expect("picker popup");
        assert!(
            popup.right() <= px(width),
            "the picker stays inside the window at {width} pt: {popup:?}"
        );
        let input_bounds = vcx.debug_bounds("prompt-input").expect("input bounds");
        assert!(
            popup.size.width >= input_bounds.size.width - px(2.0),
            "the picker fills the input at {width} pt: {popup:?}, {input_bounds:?}"
        );
        // Sources only sit beside the list when both columns fit.
        assert_eq!(
            vcx.debug_bounds("model-picker-sources-pane").is_some(),
            width >= 600.0,
            "Sources column at {width} pt"
        );
    }
}

#[gpui::test]
fn deleting_while_sources_has_focus_edits_sources_not_models(cx: &mut gpui::TestAppContext) {
    crate::config::set_hidden_models(&[]).unwrap();
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_model_routes(Vec::new(), &two_provider_routes(), None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    vcx.run_until_parked();

    vcx.simulate_keystrokes("c l a");
    vcx.simulate_keystrokes("tab");
    vcx.simulate_keystrokes("a n t h r o p i c space p i c");
    vcx.run_until_parked();
    input.read_with(vcx, |input, _| {
        assert_eq!(input.model_sources.query_for_test(), "anthropic pic");
        assert_eq!(input.content, "cla");
    });

    vcx.dispatch_action(DeleteWordBack);
    input.read_with(vcx, |input, _| {
        assert_eq!(input.model_sources.query_for_test(), "anthropic ");
        assert_eq!(input.content, "cla");
    });

    // The Sources filter has no selection and no text after its cursor, so
    // forward deletion and cut leave both queries alone.
    vcx.dispatch_action(Delete);
    vcx.dispatch_action(DeleteWordForward);
    vcx.dispatch_action(Cut);
    vcx.dispatch_action(KillToEnd);
    vcx.run_until_parked();
    input.read_with(vcx, |input, _| {
        assert!(input.model_sources.focused_for_test());
        assert_eq!(input.model_sources.query_for_test(), "anthropic ");
        assert_eq!(input.content, "cla");
    });

    vcx.dispatch_action(KillToStart);
    input.read_with(vcx, |input, _| {
        assert_eq!(input.model_sources.query_for_test(), "");
        assert_eq!(input.content, "cla");
    });
}

/// Routes on two OAuth logins and two API keys. `busy` is the API-key model usage favours.
fn multi_account_routes(busy: usize) -> Vec<jcode_sdk::ModelRouteInfo> {
    let route = |model: &str, provider: &str, api_method: &str, account: &str, detail: &str| {
        jcode_sdk::ModelRouteInfo {
            account: Some(account.into()),
            icon: None,
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: model.into(),
            provider: provider.into(),
            api_method: api_method.into(),
            available: true,
            detail: detail.into(),
            usage: None,
        }
    };
    let mut routes = vec![
        route(
            "gpt-5.5",
            "OpenAI",
            "openai-oauth@personal",
            "openai:personal",
            "account personal · m***x@example.com",
        ),
        route(
            "claude-opus-4-8",
            "Anthropic",
            "claude-oauth@claude-fox",
            "claude:claude-fox",
            "account claude-fox · x***g@example.com",
        ),
        route("gpt-a", "OpenAI", "openai-api-key", "openai-api:work", ""),
        route("gpt-b", "OpenAI", "openai-api-key", "openai-api:home", ""),
    ];
    routes[0].icon = Some("🦊".into());
    routes[2 + busy].usage = Some(jcode_sdk::ModelUsage {
        count: 5,
        last_used_unix_secs: Some(100),
        tracking_started_unix_secs: Some(10),
        selection_count: 0,
        last_selected_unix_secs: None,
    });
    routes
}

fn quota_accounts(used: Option<f32>) -> Vec<crate::accounts::Account> {
    vec![crate::accounts::Account {
        id: "openai".into(),
        display_name: "OpenAI".into(),
        status: "available".into(),
        auth_kind: "OAuth".into(),
        method: String::new(),
        limits: Vec::new(),
        usage_reports: used
            .map(|used| crate::accounts::UsageReport {
                models: None,
                identity: None,
                credits: None,
                provider_name: "OpenAI (ChatGPT)".into(),
                account_label: Some("personal".into()),
                limits: vec![crate::accounts::UsageLimit {
                    name: "5-hour window".into(),
                    usage_percent: used,
                    reset_in: Some("2h".into()),
                }],
                extra_info: Vec::new(),
                banked_reset: None,
            })
            .into_iter()
            .collect(),
    }]
}

/// The Sources rows the user saw flicker: a usage tick reorders a group's
/// routes, and a quota hint coming or going re-truncated the account name.
/// Neither may change what a row says or how wide its name is.
#[gpui::test]
fn source_rows_keep_their_account_and_width_across_frames_and_usage_ticks(
    cx: &mut gpui::TestAppContext,
) {
    crate::config::set_hidden_models(&[]).unwrap();
    cx.update(|cx| {
        cx.set_global(crate::account_status::StatusAccounts(quota_accounts(Some(
            92.,
        ))))
    });
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        Fixture(cx.new(|cx| PromptInput::new(cx, "test", |_, _, _, _| {})))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(800.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_model_routes(
            Vec::new(),
            &multi_account_routes(0),
            Some("gpt-5.5".into()),
            cx,
        );
        input.set_current_account(Some("openai:personal".into()), cx);
        input.start_picker_search("/model", Vec::new(), cx);
    });
    vcx.run_until_parked();

    let rows = |vcx: &mut gpui::VisualTestContext| {
        input.read_with(vcx, |input, _| {
            input
                .model_source_items()
                .iter()
                .map(|item| (item.label.clone(), item.active, item.sample_spec.clone()))
                .collect::<Vec<_>>()
        })
    };
    let first = rows(vcx);
    let labels: Vec<_> = first.iter().map(|(label, ..)| label.as_str()).collect();
    assert!(labels.contains(&"m***x@example.com"), "{labels:?}");
    assert!(labels.contains(&"x***g@example.com"), "{labels:?}");
    assert!(labels.contains(&"OpenAI · work · API key"), "{labels:?}");
    assert!(labels.contains(&"OpenAI · home · API key"), "{labels:?}");
    let oauth = first
        .iter()
        .position(|(label, ..)| label == "m***x@example.com")
        .unwrap();
    assert!(first[oauth].1, "the serving login is active");
    let label_selector =
        Box::leak(format!("model-source-label-{oauth}").into_boxed_str()) as &'static str;
    let quota_selector =
        Box::leak(format!("model-source-quota-{oauth}").into_boxed_str()) as &'static str;
    let icon_selector =
        Box::leak(format!("model-source-account-icon-{oauth}").into_boxed_str()) as &'static str;
    assert!(vcx.debug_bounds(icon_selector).is_some());
    assert!(vcx.debug_bounds(quota_selector).is_some(), "8% left");
    let width = vcx.debug_bounds(label_selector).expect("label").size.width;

    let sorted = |mut rows: Vec<_>| {
        rows.sort();
        rows
    };
    let first = sorted(first);
    // Usage may reorder keys, but it never relabels a source or swaps its model.
    for busy in [0, 1, 0, 1] {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        input.update(vcx, |input, cx| {
            input.set_model_routes(
                Vec::new(),
                &multi_account_routes(busy),
                Some("gpt-5.5".into()),
                cx,
            );
        });
        vcx.run_until_parked();
        assert_eq!(sorted(rows(vcx)), first, "usage tick {busy}");
        assert_eq!(vcx.debug_bounds(label_selector).unwrap().size.width, width);
    }

    vcx.update(|_, cx| cx.set_global(crate::account_status::StatusAccounts(quota_accounts(None))));
    input.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds(quota_selector).is_none());
    assert_eq!(sorted(rows(vcx)), first);
    assert_eq!(vcx.debug_bounds(label_selector).unwrap().size.width, width);
}

#[gpui::test]
fn accounts_with_only_unavailable_routes_are_listed_unselectable_with_sign_in(
    cx: &mut gpui::TestAppContext,
) {
    crate::config::set_hidden_models(&[]).unwrap();
    crate::config::set_favorite_models(&[]).unwrap();
    let mut routes = account_routes();
    routes[0].available = false;
    routes[0].detail = "account claude-otter · usage limit reached (runtime-error, 8m ago)".into();
    routes[1].available = false;
    routes[1].detail =
        "account claude-fox · saved login expired or missing credentials; run /login".into();
    let opened = std::rc::Rc::new(std::cell::Cell::new(0));
    let (fixture, vcx) = cx.add_window_view(|_, cx| {
        let opened = opened.clone();
        Fixture(cx.new(|cx| {
            PromptInput::new(cx, "test", |_, _, _, _| {})
                .with_on_open_accounts(move |_, _| opened.set(opened.get() + 1))
        }))
    });
    let input = fixture.read_with(vcx, |fixture, _| fixture.0.clone());
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, size(px(1000.), px(900.)));
    input.update_in(vcx, |input, window, cx| {
        window.focus(&input.focus_handle, cx);
        input.set_model_routes(Vec::new(), &routes, None, cx);
        input.start_picker_search("/model", Vec::new(), cx);
        let held: Vec<_> = input
            .held_accounts_for_test()
            .iter()
            .map(|hold| (hold.account.as_str(), hold.reason.as_str(), hold.sign_in))
            .collect();
        assert_eq!(
            held,
            [
                (
                    "claude:claude-otter",
                    "unavailable: usage limit reached (runtime-error, 8m ago)",
                    false
                ),
                ("claude:claude-fox", "sign in again", true),
            ]
        );
        for query in ["/model ", "/model fox", "/model otter"] {
            input.set_content(query.into(), cx);
            assert!(
                input.command_suggestions().iter().all(|row| {
                    !row.value.contains("claude-fox") && !row.value.contains("claude-otter")
                }),
                "{query} must not offer a held account"
            );
        }
        input.set_content(String::new(), cx);
        assert!(input.toggle_source_focus(cx));
        let sources = input.model_source_items();
        assert!(
            sources
                .iter()
                .all(|item| !item.label.contains("fox") && !item.label.contains("otter")),
            "the keyboard cannot reach a held account: {:?}",
            sources.iter().map(|item| &item.label).collect::<Vec<_>>()
        );
        for _ in 0..sources.len() {
            assert!(input.step_source_selection(1, cx));
        }
        assert!(input.accept_source_row(cx));
        assert!(
            input
                .command_suggestions()
                .iter()
                .all(|row| !row.value.contains("claude-fox"))
        );
        assert!(input.toggle_source_focus(cx));
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("model-source-held-0").is_some());
    assert!(vcx.debug_bounds("model-source-sign-in-0").is_none());
    let sign_in = vcx
        .debug_bounds("model-source-sign-in-1")
        .expect("the signed-out account offers sign in");
    vcx.simulate_click(sign_in.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(opened.get(), 1);
}
