//! Sidebar usage meters and the Settings entries for the Jcode account.
use super::account_sign_in::account_button;
use super::jcode_account::{JcodeAccount, set_show_email, show_email};
use super::*;

impl Workspace {
    pub(super) fn render_sidebar_usage(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let host = self
            .slots
            .get(self.active)
            .filter(|slot| !slot.closing && slot.row == self.active_row)
            .and_then(|slot| {
                let session = slot.panel.session_id(cx);
                let session = session.strip_prefix("accounts://").unwrap_or(&session);
                harness::remote_host(session)
                    .or_else(|| crate::panel::remote_draft_host(session).map(str::to_owned))
            })
            .or_else(|| self.row_host(self.active_row).map(str::to_owned));
        let quota = self.render_sidebar_quota(host.as_deref(), cx);
        if quota.is_empty() {
            return None;
        }
        let theme = Theme::global();
        Some(
            div()
                .id("sidebar-account")
                .debug_selector(|| "sidebar-account".into())
                .mx_2()
                .mt_1()
                .mb_2()
                .px_3()
                .h(px(32.0))
                .flex_none()
                .rounded_full()
                .bg(theme.INLINE_CODE_BG)
                .flex()
                .items_center()
                .gap_2()
                .when_some(host.as_deref(), |el, host| {
                    el.child(
                        div()
                            .debug_selector(|| "sidebar-account-machine".into())
                            .max_w(px(80.0))
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.TEXT)
                            .child(machines::machine_label(host)),
                    )
                })
                .child(
                    div()
                        .id("sidebar-quota-scroll")
                        .debug_selector(|| "sidebar-quota-strip".into())
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .overflow_x_scroll()
                        .whitespace_nowrap()
                        .children(quota),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_account_status_setting(&self, cx: &mut Context<Self>) -> gpui::Div {
        let account = JcodeAccount::current(cx);
        let can_login = !account.signed_in && super::account_sign_in::backend_configured();
        let title = account.title(show_email());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                account_button("settings-account-status", "Backend status", false, false)
                    .relative()
                    .children(crate::fixture_control_targets::marker(
                        || "settings-account-status".into(),
                        || None,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_account_menu(cx))),
            )
            .children(
                self.account_menu
                    .is_open()
                    .then(|| self.render_account_menu()),
            )
            .when(can_login, |el| {
                el.child(
                    account_button(
                        "settings-account-provider-login",
                        "Sign in via Accounts",
                        false,
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        let source = this
                            .slots
                            .get(this.active)
                            .filter(|slot| !slot.closing)
                            .map(|slot| slot.panel.entity_id());
                        if let Some(source) = source {
                            this.open_accounts(
                                &OpenAccounts {
                                    source,
                                    login_command: Some("/login jcode".into()),
                                },
                                window,
                                cx,
                            );
                        } else {
                            this.open_account_sign_in(window, cx);
                        }
                    })),
                )
            })
            .when(
                account.signed_in && show_email() && !self.account_menu.is_open(),
                |el| {
                    el.child(
                        div()
                            .truncate()
                            .text_color(Theme::global().TEXT_DIM)
                            .child(title),
                    )
                },
            )
    }

    /// Provider quota icons for the account block: one icon plus figure per
    /// configured credential, red at exhaustion, each with the same hover card
    /// it had in the composer bar. Clicking one opens the account picker.
    fn render_sidebar_quota(
        &self,
        host: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let source = self
            .slots
            .get(self.active)
            .filter(|slot| !slot.closing && slot.row == self.active_row)
            .map(|slot| slot.panel.entity_id());
        let accounts = crate::account_status::accounts_for_host(cx, host);
        let chips = accounts
            .map(crate::panel::usage::quota_chips)
            .unwrap_or_default();
        if host.is_some() && chips.is_empty() {
            return vec![
                div()
                    .id("remote-accounts-no-report")
                    .debug_selector(|| "remote-quota-no-report".into())
                    .cursor_pointer()
                    .text_size(px(10.))
                    .text_color(Theme::global().TEXT_DIM)
                    .child(if accounts.is_some() {
                        "Accounts"
                    } else {
                        "Accounts · No usage report"
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(source) = source {
                            this.open_accounts(
                                &OpenAccounts {
                                    source,
                                    login_command: None,
                                },
                                window,
                                cx,
                            );
                        } else {
                            this.status = "Open a session to view accounts".into();
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
            ];
        }
        let Some(accounts) = accounts else {
            return Vec::new();
        };
        if chips.is_empty() {
            return Vec::new();
        }
        let theme = Theme::global();
        {
            chips
                .into_iter()
                .map(|chip| {
                    let id = format!(
                        "sidebar-quota-{}-{}",
                        chip.logo,
                        chip.report_index.unwrap_or(0)
                    );
                    let selector = match chip.report_index {
                        Some(index) if index > 0 => format!("sidebar-quota-{}-{index}", chip.logo),
                        _ => format!("sidebar-quota-{}", chip.logo),
                    };
                    let account = accounts
                        .iter()
                        .find(|account| account.id == chip.logo && account.status == "available")
                        .expect("quota chip has a matching account");
                    let figure = chip.label();
                    let label = if host.is_some() {
                        let name = chip
                            .report_index
                            .and_then(|index| account.usage_reports.get(index))
                            .and_then(|report| report.identity.as_ref())
                            .map(|identity| identity.display_name.as_str())
                            .or(chip.account.as_deref())
                            .unwrap_or(&account.display_name);
                        if figure == "—" {
                            name.to_owned()
                        } else {
                            format!("{name} {figure}")
                        }
                    } else {
                        figure.clone()
                    };
                    let mut tooltip = crate::panel::usage::quota_card(account, &chip);
                    // The daemon's icon for the login wins over the default.
                    let reported_icon = chip
                        .report_index
                        .and_then(|i| account.usage_reports.get(i))
                        .and_then(|report| report.identity.as_ref())
                        .and_then(|identity| identity.icon.clone());
                    let icon = reported_icon.or_else(|| {
                        chip.account
                            .as_deref()
                            .filter(|_| host.is_none())
                            .and_then(|label| self.account_icon(&account.id, label))
                    });
                    tooltip.icon.clone_from(&icon);
                    let color = match chip.ramp_percent() {
                        Some(percent) if percent >= 70. => {
                            crate::account_status::usage_color(percent, theme)
                        }
                        _ => theme.TEXT_DIM,
                    };
                    // A provider without a vendored mark gets its lettermark, as in
                    // every other list, never a blank or a box.
                    let logo = match crate::accounts::logo(&chip.logo) {
                        Some(bytes) => gpui::svg()
                            .data(bytes)
                            .size(px(12.))
                            .flex_none()
                            .text_color(color)
                            .into_any_element(),
                        None => div()
                            .flex_none()
                            .text_size(px(10.0))
                            .child(crate::accounts::lettermark(&account.display_name))
                            .into_any_element(),
                    };
                    div()
                        .id(gpui::SharedString::from(id))
                        .debug_selector(move || selector.clone())
                        .role(gpui::Role::Button)
                        .aria_label(label)
                        .flex()
                        // Keep every chip whole and scroll the strip when needed.
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .h(px(22.))
                        .px(px(5.0))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|el| el.bg(theme.HEADER_BG))
                        .text_size(px(10.5))
                        .font_family(theme.FONT_MONO)
                        .text_color(color)
                        .when(chip.cached, |el| el.opacity(0.6))
                        .tooltip(move |_, cx| cx.new(|_| tooltip.clone()).into())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            match source {
                                Some(source) => this.open_accounts(
                                    &OpenAccounts {
                                        source,
                                        login_command: None,
                                    },
                                    window,
                                    cx,
                                ),
                                None => {
                                    this.status = "Open a session to switch provider".into();
                                    cx.notify();
                                }
                            }
                        }))
                        .children(icon.map(|icon| {
                            let selector = match chip.report_index {
                                Some(index) if index > 0 => {
                                    format!("sidebar-quota-{}-{index}-icon", chip.logo)
                                }
                                _ => format!("sidebar-quota-{}-icon", chip.logo),
                            };
                            div()
                                .debug_selector(move || selector.clone())
                                .flex_none()
                                .text_size(px(10.0))
                                .child(icon)
                        }))
                        .child(logo)
                        .child(div().min_w_0().truncate().child(figure))
                        .into_any_element()
                })
                .collect()
        }
    }

    /// Settings row: reveal the Jcode account email. Off by default.
    pub(super) fn render_account_email_setting(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let enabled = show_email();
        div()
            .id("settings-show-account-email")
            .debug_selector(|| "settings-show-account-email".into())
            .flex_none()
            .px_2()
            .py_2()
            .rounded_sm()
            .flex()
            .justify_between()
            .gap_2()
            .cursor_pointer()
            .bg(theme.PANEL_BG)
            .hover(|el| el.bg(theme.TOOL_BG))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let enabled = !show_email();
                    if let Err(error) = crate::config::persist_show_account_email(enabled) {
                        this.status = format!("Could not save account email setting: {error}");
                    }
                    set_show_email(enabled);
                    cx.notify();
                }),
            )
            .child("Show Jcode account email")
            .child(
                div()
                    .text_color(if enabled {
                        theme.ACCENT
                    } else {
                        theme.TEXT_DIM
                    })
                    .child(if enabled { "On" } else { "Off" }),
            )
            .into_any_element()
    }
}

impl Workspace {
    pub(super) fn render_account_settings(&self, cx: &mut Context<Self>) -> gpui::Div {
        let connected = self.account_sign_in.is_connected();
        if !self.account_sign_in.offers_email() && !connected {
            if !super::account_sign_in::backend_configured() {
                return div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .py_3()
                    .child(div().text_size(px(12.0)).child("Jcode account"))
                    .child(
                        div()
                            .debug_selector(|| "settings-account-not-configured".into())
                            .text_color(Theme::global().TEXT_DIM)
                            .child("Not configured. Set JCODE_API_BASE to a Jcode backend to use account features."),
                    );
            }
            return div();
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .child(div().text_size(px(12.0)).child("Jcode account"))
            .child(
                div()
                    .text_color(Theme::global().TEXT_DIM)
                    .child(if connected {
                        "Account saved on this computer"
                    } else {
                        "Optional · Separate from your AI providers"
                    }),
            )
            .when(!connected, |el| {
                el.child(
                    account_button(
                        "settings-account-sign-in",
                        "Sign in with email",
                        false,
                        false,
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_account_sign_in(window, cx)),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::JcodeAccount;

    #[gpui::test]
    fn the_quota_icons_lead_the_sidebar_footer_without_an_avatar(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"claude","status":"available"},{"id":"openai","status":"available"}]}"#,
            )
            .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"Anthropic (Claude)","limits":[{"name":"7-day window","usage_percent":41.0,"reset_in":"1d 11h"}],"extra_info":[],"error":null}]}"#,
            );
            cx.set_global(crate::account_status::StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx)
        });
        let _ = &workspace;
        vcx.run_until_parked();
        let block = vcx
            .debug_bounds("sidebar-account")
            .expect("the account block paints");
        let chip = vcx
            .debug_bounds("sidebar-quota-claude")
            .expect("Claude's figure sits in the block");
        assert!(
            chip.left() >= block.left()
                && chip.right() <= block.right()
                && chip.top() >= block.top()
                && chip.bottom() <= block.bottom(),
            "the quota icon lives inside the account pill: {chip:?} {block:?}"
        );
        assert!(vcx.debug_bounds("sidebar-account-avatar").is_none());
        assert!(chip.left() - block.left() <= super::px(14.0));
        assert!(
            vcx.debug_bounds("sidebar-account-name").is_none(),
            "the block no longer spells the account name inline"
        );
        assert!(vcx.debug_bounds("sidebar-account-detail").is_none());
        vcx.update(|window, cx| window.simulate_mouse_move(chip.center(), cx));
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-limits-tooltip").is_some());
        assert!(vcx.debug_bounds("panel-limit-0").is_some());
        assert!(vcx.debug_bounds("panel-limit-bar-0").is_some());
        assert!(
            vcx.debug_bounds("sidebar-quota").is_none(),
            "no separate quota row above the block"
        );
    }

    const OTTER_USAGE: &str = r#"{"providers":[{"provider_name":"Anthropic (Claude)","limits":[{"name":"7-day window","usage_percent":41.0,"reset_in":"1d 11h"}],"extra_info":[["Account label","claude-otter"]],"error":null}]}"#;

    fn claude_view(logins: &[&str]) -> jcode_session_types::routing::RoutingView {
        let mut view = crate::routing::feed::fixture();
        let template = view.accounts[0].clone();
        view.accounts = logins
            .iter()
            .map(|label| {
                let id = format!("claude:{label}");
                jcode_session_types::routing::RoutingAccountView {
                    icon: (logins.len() > 1)
                        .then(|| jcode_session_types::account_icon::account_icon(&id, None)),
                    id,
                    ..template.clone()
                }
            })
            .collect();
        view
    }

    /// The icon names a login among its siblings. A provider with one login has
    /// nothing to tell apart, so neither the chip nor the hover card shows one.
    #[gpui::test]
    fn a_lone_login_shows_no_icon_on_its_chip_or_its_card(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts =
                crate::accounts::parse(r#"{"providers":[{"id":"claude","status":"available"}]}"#)
                    .unwrap();
            crate::accounts::merge_usage_for_tests(&mut accounts, OTTER_USAGE);
            cx.set_global(crate::account_status::StatusAccounts(accounts));
        });
        let (_workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            w.set_test_routing_view(claude_view(&["claude-otter"]), cx);
            w
        });
        vcx.run_until_parked();
        let chip = vcx.debug_bounds("sidebar-quota-claude").expect("chip");
        assert!(vcx.debug_bounds("sidebar-quota-claude-icon").is_none());
        vcx.update(|window, cx| window.simulate_mouse_move(chip.center(), cx));
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-limits-tooltip").is_some());
        assert!(vcx.debug_bounds("panel-limits-tooltip-icon").is_none());
    }

    /// A chip is a glyph and a number. What the number means (left or used) is
    /// the hover card's to say.
    #[test]
    fn a_chip_shows_the_figure_alone_and_the_card_words_it() {
        let mut accounts = crate::accounts::parse(
            r#"{"providers":[{"id":"claude","status":"available"},{"id":"openrouter","status":"available"}]}"#,
        )
        .unwrap();
        crate::accounts::merge_usage_for_tests(
            &mut accounts,
            r#"{"providers":[{"provider_name":"Anthropic (Claude)","limits":[{"name":"7-day window","usage_percent":26.0}],"error":null},{"provider_name":"OpenRouter","limits":[],"extra_info":[["Balance","$12.34 / $20.00"]],"error":null}]}"#,
        );
        let chips = crate::panel::usage::quota_chips(&accounts);
        let labels: Vec<_> = chips
            .iter()
            .map(crate::panel::usage::QuotaChip::label)
            .collect();
        assert_eq!(labels, ["74%", "$12.34"]);
        assert!(chips[0].detail[0].contains("left"), "{:?}", chips[0].detail);
    }

    /// The strip shares what the avatar leaves: a narrow sidebar or a long
    /// figure clips inside the pill instead of stretching it.
    #[gpui::test]
    fn the_strip_never_outgrows_its_pill(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"claude","status":"available"},{"id":"openai","status":"available"},{"id":"openrouter","status":"available"},{"id":"opencode-go","display_name":"OpenCode Go","status":"available"}]}"#,
            )
            .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"Anthropic (Claude)","limits":[{"name":"7-day window","usage_percent":26.0}],"error":null},{"provider_name":"OpenAI (ChatGPT)","limits":[{"name":"5-hour window","usage_percent":100.0}],"error":null},{"provider_name":"OpenRouter","limits":[],"extra_info":[["Balance","$123456789012.34 / $200000000000.00"]],"error":null},{"provider_name":"OpenCode Go","limits":[{"name":"5-hour window","usage_percent":100.0}],"error":null}]}"#,
            );
            cx.set_global(crate::account_status::StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            w.sidebar_custom_width = 180.0;
            w
        });
        let _ = &workspace;
        vcx.run_until_parked();
        let sidebar = vcx.debug_bounds("sidebar").expect("sidebar");
        let pill = vcx.debug_bounds("sidebar-account").expect("pill");
        let strip = vcx.debug_bounds("sidebar-quota-strip").expect("strip");
        assert!(pill.right() <= sidebar.right(), "{pill:?} in {sidebar:?}");
        assert!(strip.right() <= pill.right(), "{strip:?} in {pill:?}");
        assert!(
            vcx.debug_bounds("sidebar-quota-claude").is_some(),
            "the first figure still shows"
        );
        let mut last_right = strip.left();
        for id in [
            "sidebar-quota-claude",
            "sidebar-quota-openai",
            "sidebar-quota-openrouter",
            "sidebar-quota-opencode-go",
        ] {
            if let Some(chip) = vcx.debug_bounds(id) {
                assert!(
                    chip.size.height <= gpui::px(22.5),
                    "{id} does not wrap: {chip:?}"
                );
                assert!(
                    chip.left() >= last_right - gpui::px(0.5),
                    "chips keep their order"
                );
                last_right = chip.right();
            }
        }
    }

    /// A provider with no live login or no reading is not listed: a bare mark
    /// beside nothing reads as a broken meter.
    #[test]
    fn a_provider_without_a_live_login_and_a_reading_is_not_listed() {
        let usage = r#"{"providers":[{"provider_name":"OpenCode Go","limits":[{"name":"5-hour window","usage_percent":100.0}],"error":null}]}"#;
        for status in ["not_configured", "expired"] {
            let mut accounts = crate::accounts::parse(&format!(
                r#"{{"providers":[{{"id":"opencode-go","display_name":"OpenCode Go","status":"{status}"}}]}}"#
            ))
            .unwrap();
            crate::accounts::merge_usage_for_tests(&mut accounts, usage);
            assert!(
                crate::panel::usage::quota_chips(&accounts).is_empty(),
                "{status}"
            );
        }
        let mut accounts = crate::accounts::parse(
            r#"{"providers":[{"id":"opencode-go","display_name":"OpenCode Go","status":"available"}]}"#,
        )
        .unwrap();
        let chips = crate::panel::usage::quota_chips(&accounts);
        assert_eq!(chips[0].label(), "—", "a login with no reading is unknown");
        crate::accounts::merge_usage_for_tests(&mut accounts, usage);
        assert_eq!(crate::panel::usage::quota_chips(&accounts).len(), 1);
    }

    /// A quota figure belongs to one login. When its provider has several, the
    /// login's icon leads the chip and the hover card.
    #[gpui::test]
    fn a_named_logins_icon_leads_its_chip_and_its_card(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts =
                crate::accounts::parse(r#"{"providers":[{"id":"claude","status":"available"}]}"#)
                    .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"Anthropic (Claude)","limits":[{"name":"7-day window","usage_percent":41.0,"reset_in":"1d 11h"}],"extra_info":[["Account label","claude-otter"]],"error":null}]}"#,
            );
            cx.set_global(crate::account_status::StatusAccounts(accounts));
        });
        let (_workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            w.set_test_routing_view(claude_view(&["claude-otter", "claude-fox"]), cx);
            w
        });
        vcx.run_until_parked();
        let chip = vcx.debug_bounds("sidebar-quota-claude").expect("chip");
        let icon = vcx
            .debug_bounds("sidebar-quota-claude-icon")
            .expect("the login's icon on the chip");
        assert!(icon.left() >= chip.left() && icon.right() <= chip.right());
        let figure_start = chip.left() + (chip.size.width - icon.size.width) / 2.0;
        assert!(
            icon.left() < figure_start,
            "the icon comes first: {icon:?} in {chip:?}"
        );
        vcx.update(|window, cx| window.simulate_mouse_move(chip.center(), cx));
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("panel-limits-tooltip-icon").is_some(),
            "the hover card names the login with its icon first"
        );
    }

    #[gpui::test]
    fn multiple_logins_and_cursor_render_as_separate_chips(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"},{"id":"cursor","status":"available","display_name":"Cursor"}]}"#).unwrap();
            crate::accounts::merge_usage_for_tests(&mut accounts, r#"{"providers":[
                {"provider_name":"Anthropic (Claude)","limits":[{"name":"Weekly","usage_percent":41.0}],"extra_info":[["Account label","claude-otter"]]},
                {"provider_name":"Anthropic (Claude)","limits":[],"extra_info":[["Account label","claude-fox"]],"credits":{"state":"known","summary":"$194.13 left"}},
                {"provider_name":"Cursor Team","limits":[{"name":"Included","usage_percent":38.0}]}
            ]}"#);
            cx.set_global(crate::account_status::StatusAccounts(accounts));
        });
        let (_workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            w.sidebar_custom_width = 400.0;
            w.set_test_routing_view(claude_view(&["claude-otter", "claude-fox"]), cx);
            w
        });
        vcx.run_until_parked();
        let first = vcx
            .debug_bounds("sidebar-quota-claude")
            .expect("subscription chip");
        let second = vcx
            .debug_bounds("sidebar-quota-claude-1")
            .expect("credits chip");
        assert!(second.left() >= first.right());
        assert!(vcx.debug_bounds("sidebar-quota-claude-icon").is_some());
        assert!(vcx.debug_bounds("sidebar-quota-claude-1-icon").is_some());
        assert!(vcx.debug_bounds("sidebar-quota-cursor").is_some());
        vcx.update(|window, cx| window.simulate_mouse_move(second.center(), cx));
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-limits-tooltip-icon").is_some());
    }

    #[test]
    fn signed_in_account_names_email_and_sign_in_status() {
        let account = JcodeAccount {
            signed_in: true,
            email: Some("ada@example.com".into()),
        };
        assert_eq!(account.title(true), "ada@example.com");
    }

    #[test]
    fn hidden_email_never_reaches_the_pill() {
        let account = JcodeAccount {
            signed_in: true,
            email: Some("ada@example.com".into()),
        };
        assert_eq!(account.title(false), "Jcode account");
        assert!(
            !crate::config::DesktopConfig::default()
                .workspace
                .show_account_email
        );
    }

    #[test]
    fn signed_out_account_invites_sign_in() {
        let account = JcodeAccount {
            signed_in: false,
            email: Some("stale@example.com".into()),
        };
        assert_eq!(account.title(true), "Sign in to Jcode");
    }
}
