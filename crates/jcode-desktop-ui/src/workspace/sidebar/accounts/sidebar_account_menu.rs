use super::*;
use jcode_desktop_harness::account_backend::{self, AccountAccess, BackendHealth, Snapshot};

#[derive(Default)]
pub(super) struct State {
    open: bool,
    snapshot: Option<Snapshot>,
    task: Option<gpui::Task<()>>,
}

impl State {
    pub(super) fn startup() -> Self {
        if jcode_account::fixture_enabled() {
            Self {
                open: true,
                snapshot: Some(account_backend::screenshot_fixture()),
                task: None,
            }
        } else {
            Self::default()
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    #[cfg(test)]
    pub(super) fn show_for_tests(&mut self, snapshot: Snapshot) {
        self.open = true;
        self.snapshot = Some(snapshot);
    }
}

impl Workspace {
    pub(super) fn toggle_account_menu(&mut self, cx: &mut Context<Self>) {
        if jcode_account::fixture_enabled() {
            return;
        }
        if self.account_menu.is_open() {
            self.close_account_menu(cx);
            return;
        }

        self.account_menu.open = true;
        if !cfg!(test) {
            let load = cx.background_executor().spawn(account_backend::load());
            self.account_menu.task = Some(cx.spawn(async move |this, cx| {
                let snapshot = load.await;
                let _ = this.update(cx, |this, cx| {
                    this.account_menu.snapshot = Some(snapshot);
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub(super) fn close_account_menu(&mut self, cx: &mut Context<Self>) {
        if !jcode_account::fixture_enabled() {
            self.account_menu = Default::default();
            cx.notify();
        }
    }

    pub(super) fn render_account_menu(&self) -> gpui::AnyElement {
        let theme = Theme::global();
        let mut body = div()
            .id("account-menu")
            .debug_selector(|| "account-menu".into())
            .w_full()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.PANEL_BG)
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(11.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.TEXT)
                    .child("Jcode account"),
            );

        let Some(snapshot) = &self.account_menu.snapshot else {
            return body
                .child(div().text_color(theme.TEXT_DIM).child("Checking backend…"))
                .into_any_element();
        };
        let (service, status, ink) = match snapshot.health() {
            BackendHealth::Reachable(service) => (service.as_str(), "Reachable", theme.TEXT),
            BackendHealth::Unreachable => ("Backend", "Unreachable", theme.ERROR),
            BackendHealth::Unavailable => ("Backend", "Health check unavailable", theme.TEXT_DIM),
            BackendHealth::InvalidBase => ("Backend", "Invalid backend URL", theme.ERROR),
            BackendHealth::NotConfigured => ("Account", "Not configured", theme.TEXT_DIM),
        };
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .truncate()
                                .text_color(theme.TEXT)
                                .child(service.to_owned()),
                        )
                        .child(div().flex_none().text_color(ink).child(status)),
                )
                .children(snapshot.origin().map(|origin| {
                    let origin = origin.to_owned();
                    div()
                        .id("account-backend-origin")
                        .truncate()
                        .font_family(theme.FONT_MONO)
                        .text_color(theme.TEXT_DIM)
                        .tooltip(sidebar_atoms::tab_tooltip(origin.clone()).builder())
                        .child(origin)
                })),
        );

        let (account, features, manage_url) = match snapshot.account() {
            AccountAccess::Verified(account) => (
                account
                    .email(jcode_account::show_email())
                    .unwrap_or("Signed in"),
                account.features(),
                account.manage_url(),
            ),
            AccountAccess::NoKey => ("Not signed in", &[][..], None),
            AccountAccess::Rejected => ("Account key rejected", &[][..], None),
            AccountAccess::Unavailable => ("Account not verified", &[][..], None),
        };
        body.child(
            div()
                .text_color(theme.TEXT_DIM)
                .truncate()
                .child(account.to_owned()),
        )
        .when(matches!(snapshot.health(), BackendHealth::NotConfigured), |body| {
            body.child(
                div()
                    .debug_selector(|| "account-backend-not-configured".into())
                    .text_color(theme.TEXT_DIM)
                    .child("Set JCODE_API_BASE to a Jcode backend to use account features."),
            )
        })
        .children(manage_url.map(|url| {
            let url = url.to_owned();
            div()
                .id("account-manage")
                .debug_selector(|| "account-manage".into())
                .self_start()
                .px_2()
                .py(px(2.0))
                .rounded_full()
                .bg(theme.INLINE_CODE_BG)
                .text_color(theme.ACCENT)
                .cursor_pointer()
                .hover(|el| el.bg(theme.PANEL_BORDER))
                .child("Manage account")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                })
        }))
        .when(!features.is_empty(), |body| {
            body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(features.iter().map(|feature| {
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded_full()
                            .bg(theme.INLINE_CODE_BG)
                            .text_color(theme.TEXT_DIM)
                            .child(feature.label())
                    })),
            )
        })
        .into_any_element()
    }
}
