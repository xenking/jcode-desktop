//! Settings entries for the Jcode account.
use super::account_sign_in::account_button;
use super::jcode_account::{JcodeAccount, set_show_email, show_email};
use super::*;

impl Workspace {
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
    fn sidebar_does_not_show_provider_usage_chips(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"cerebras","status":"available"},{"id":"opencode-go","display_name":"OpenCode Go","status":"available"},{"id":"claude","status":"available"}]}"#,
            ).unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"OpenCode Go (API key)","limits":[],"extra_info":[["Local spend (this machine)","$0.00 today · $0.00 this month · $0.00 all-time"]],"error":null},{"provider_name":"Anthropic (Claude)","limits":[{"name":"7-day window","usage_percent":41.0}],"error":null}]}"#,
            );
            let chips = crate::panel::usage::quota_chips(&accounts);
            let cerebras = chips.iter().find(|chip| chip.logo == "cerebras").unwrap();
            assert_eq!(cerebras.label(), "—");
            assert_eq!(cerebras.detail, ["Usage unavailable"]);
            let opencode = chips.iter().find(|chip| chip.logo == "opencode-go").unwrap();
            assert_eq!(opencode.label(), "$0.00");
            assert!(crate::accounts::logo("opencode-go").is_none());
            let display_name = &accounts.iter().find(|account| account.id == "opencode-go").unwrap().display_name;
            assert_eq!(crate::accounts::lettermark(display_name), "O");
            cx.set_global(crate::account_status::StatusAccounts(accounts));
        });
        let (_workspace, vcx) = cx.add_window_view(|_, cx| {
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx)
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar").is_some());
        assert!(vcx.debug_bounds("sidebar-account").is_none());
        assert!(vcx.debug_bounds("sidebar-quota-cerebras").is_none());
        assert!(vcx.debug_bounds("sidebar-quota-opencode-go").is_none());
        assert!(vcx.debug_bounds("sidebar-quota-claude").is_none());
        assert!(vcx.debug_bounds("panel-limits-tooltip").is_none());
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
