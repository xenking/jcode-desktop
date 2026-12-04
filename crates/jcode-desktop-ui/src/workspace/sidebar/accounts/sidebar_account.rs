//! The Jcode account pill pinned to the bottom of the sidebar.
//!
//! Clicking it opens the backend status card, or sign-in when signed out.
use super::account_sign_in::account_button;
use super::jcode_account::{JcodeAccount, set_show_email, show_email};
use super::*;

impl Workspace {
    pub(super) fn render_sidebar_account(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        // The avatar is the app's single update control. `render_sidebar` has
        // already started the release check for this frame.
        let offer = version::offered_update();
        let theme = Theme::global();
        let account = JcodeAccount::current(cx);
        let signed_in = account.signed_in;
        let show_email = show_email();
        let ink = if signed_in {
            theme.TEXT
        } else {
            theme.TEXT_DIM
        };
        let account_off = !super::account_sign_in::backend_configured();
        let menu_open = self.account_menu.is_open();
        // The block spells out whom it belongs to only on hover now.
        let account_tooltip = format!("{} · {}", account.title(show_email), account.detail());

        div()
            .id("sidebar-account-area")
            .flex_none()
            .px_2()
            .pt_1()
            .pb_2()
            .flex()
            .flex_col()
            .gap_1()
            .when(menu_open, |el| {
                el.on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_account_menu(cx)))
                    .child(self.render_account_menu())
            })
            .child(
                div()
                    .id("sidebar-account")
                    .debug_selector(|| "sidebar-account".into())
                    .h(px(40.0))
                    .pl(px(8.0))
                    .pr_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if menu_open {
                        theme.HEADER_BG
                    } else {
                        theme.INLINE_CODE_BG
                    })
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if signed_in || account_off {
                                this.toggle_account_menu(cx);
                                return;
                            }
                            // Email sign-in is paused, so reuse the Jcode
                            // provider login the Accounts page already runs.
                            let source = this
                                .slots
                                .get(this.active)
                                .filter(|slot| !slot.closing)
                                .map(|slot| slot.panel.entity_id());
                            match source {
                                Some(source) => this.open_accounts(
                                    &OpenAccounts {
                                        source,
                                        login_command: Some("/login jcode".into()),
                                    },
                                    window,
                                    cx,
                                ),
                                None => this.open_account_sign_in(window, cx),
                            }
                        }),
                    )
                    .child(
                        div()
                            .debug_selector(|| "sidebar-account-avatar".into())
                            .relative()
                            .size(px(26.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(if signed_in {
                                theme.ACCENT_DIM
                            } else {
                                theme.PANEL_BG
                            })
                            .text_size(px(11.0))
                            .text_color(ink)
                            .child(account.initial(show_email))
                            // Update indication lives on the avatar and nowhere
                            // else. No update means a plain avatar with no
                            // extra text, exactly as before.
                            .when_some(offer, |el, offer| {
                                el.child(
                                    div()
                                        .id("sidebar-update-badge")
                                        .debug_selector(|| "sidebar-update-badge".into())
                                        .absolute()
                                        .top(px(-3.0))
                                        .right(px(-3.0))
                                        .size(px(13.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .bg(theme.ACCENT)
                                        .text_color(theme.BG)
                                        .text_size(px(9.0))
                                        .line_height(px(9.0))
                                        .cursor_pointer()
                                        .hover(|el| el.opacity(0.85))
                                        .tooltip(
                                            sidebar_atoms::tab_tooltip(format!(
                                                "{}\nClick to {}",
                                                offer.label,
                                                offer.action.to_lowercase()
                                            ))
                                            .builder(),
                                        )
                                        // The badge acts on the press and keeps
                                        // the click from opening the account
                                        // popup, so a restart is never a
                                        // side effect of a mis-aimed click.
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(|_, _, window, cx| {
                                                cx.stop_propagation();
                                                window.prevent_default();
                                                Self::check_and_apply_update(cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child("↑"),
                                )
                            }),
                    )
                    .when_some(self.row_host(self.active_row), |el, host| {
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
                    // The avatar plus one icon and figure per provider. The
                    // account identity lives in the hover, so the block is
                    // usage at a glance instead of repeated identity.
                    // The figures share what the avatar leaves and clip there:
                    // a long label or a narrow sidebar never stretches the pill.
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
                            .children(self.render_sidebar_quota(cx)),
                    )
                    .tooltip(move |_, cx| {
                        cx.new(|_| crate::panel::meter::MeterTooltip(account_tooltip.clone()))
                            .into()
                    }),
            )
            .into_any_element()
    }

    /// Provider quota icons for the account block: one icon plus figure per
    /// configured credential, red at exhaustion, each with the same hover card
    /// it had in the composer bar. Clicking one opens the account picker.
    fn render_sidebar_quota(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let host = self.row_host(self.active_row);
        let Some(accounts) = crate::account_status::accounts_for_host(cx, host) else {
            return host.map(|_| div().debug_selector(|| "remote-quota-no-report".into())
                .text_size(px(10.)).text_color(Theme::global().TEXT_DIM)
                .child("No usage report").into_any_element()).into_iter().collect();
        };
        let chips = crate::panel::usage::quota_chips(accounts);
        if chips.is_empty() {
            return Vec::new();
        }
        let theme = Theme::global();
        let source = self
            .slots
            .get(self.active)
            .filter(|slot| !slot.closing)
            .map(|slot| slot.panel.entity_id());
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
                    let mut tooltip = crate::panel::usage::quota_card(account, &chip);
                    // The daemon's icon for the login wins over the default.
                    let reported_icon = chip.report_index
                        .and_then(|i| account.usage_reports.get(i))
                        .and_then(|report| report.identity.as_ref())
                        .and_then(|identity| identity.icon.clone());
                    let icon = reported_icon.or_else(|| chip.account.as_deref()
                        .filter(|_| host.is_none())
                        .and_then(|label| self.account_icon(&account.id, label)));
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
                        .child(div().min_w_0().truncate().child(chip.label()))
                        .into_any_element()
                })
                .collect()
        }
    }

    /// Settings row: reveal the account email in the sidebar. Off by default.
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
            .child("Show account email in sidebar")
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
            .child(
                account_button(
                    "settings-account-sign-in",
                    if connected {
                        "Show backend status"
                    } else {
                        "Sign in with email"
                    },
                    false,
                    false,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if connected {
                        if !this.account_menu.is_open() {
                            this.toggle_account_menu(cx);
                        }
                    } else {
                        this.open_account_sign_in(window, cx);
                    }
                })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::JcodeAccount;

    /// The user's layout: one block at the bottom of the sidebar with the
    /// avatar on the left and the provider figures to its right. The account
    /// name is hover text, so the block never repeats identity
    /// over the usage it exists to show.
    #[gpui::test]
    fn the_quota_icons_sit_inside_the_account_block(cx: &mut gpui::TestAppContext) {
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
        let avatar = vcx.debug_bounds("sidebar-account-avatar").unwrap();
        assert!(
            avatar.right() <= chip.left(),
            "the avatar leads, then the provider figures: {avatar:?} {chip:?}"
        );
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
        assert_eq!(account.detail(), "Signed in");
        assert_eq!(account.initial(true), "A");
    }

    #[test]
    fn hidden_email_never_reaches_the_pill() {
        let account = JcodeAccount {
            signed_in: true,
            email: Some("ada@example.com".into()),
        };
        assert_eq!(account.title(false), "Jcode account");
        assert_eq!(account.initial(false), "J");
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
        assert_eq!(account.detail(), "Not signed in");
        assert_eq!(account.initial(true), "J");
    }
}
