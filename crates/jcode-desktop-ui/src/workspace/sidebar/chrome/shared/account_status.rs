//! What the account meters show: the latest usage of every saved login, and
//! the color a fill level reads as.
//!
//! The sidebar, the composer's model picker and the panel footer all draw
//! quota figures from one snapshot, set by whoever last refreshed the accounts.
use crate::accounts::Account;
use crate::theme::Palette;

/// The accounts the meters draw from.
#[derive(Default)]
pub(crate) struct StatusAccounts(pub Vec<Account>);
impl gpui::Global for StatusAccounts {}

/// Account snapshots from paired machines, keyed by their transport host id.
#[derive(Clone, Default)]
pub(crate) struct RemoteStatusAccounts(pub std::collections::HashMap<String, Vec<Account>>);
impl gpui::Global for RemoteStatusAccounts {}

pub(crate) fn accounts_for_host<'a>(
    cx: &'a gpui::App,
    host: Option<&str>,
) -> Option<&'a [Account]> {
    match host {
        None => cx
            .try_global::<StatusAccounts>()
            .map(|accounts| accounts.0.as_slice()),
        Some(host) => cx
            .try_global::<RemoteStatusAccounts>()?
            .0
            .get(host)
            .map(Vec::as_slice),
    }
}

/// Green until 70% used, amber from 70%, red from 90%: the info widget's
/// ramp (amber at 30% left, red at 10% left), rounded on the used side first.
pub(crate) fn usage_color(used: f32, theme: &Palette) -> gpui::Rgba {
    let used = used.round();
    if used >= 90. {
        theme.ERROR
    } else if used >= 70. {
        theme.WARN
    } else {
        gpui::rgb(0x64c864).into()
    }
}

pub(crate) fn credit_color(meter: &crate::accounts::CreditMeter, theme: &Palette) -> gpui::Rgba {
    usage_color(credit_percent(meter), theme)
}

pub(crate) fn credit_percent(meter: &crate::accounts::CreditMeter) -> f32 {
    (meter.fraction * 100.).clamp(0., 100.)
}

pub(crate) fn billing_cycle_note(reset: &str, estimated: bool) -> String {
    let approx = if estimated { "~" } else { "" };
    let date = reset
        .get(..10)
        .filter(|date| date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-')
        .map(|date| format!(" ({date})"))
        .unwrap_or_default();
    match jcode_base::usage::format_reset_time(reset).as_str() {
        "now" => format!("Billing cycle resets now{date}"),
        left if left == reset => format!("Billing cycle resets {reset}"),
        left => format!("Billing cycle resets in {approx}{left}{date}"),
    }
}

/// A quota reading the way the info widget words it: `N% used` or `M% left`.
pub(crate) fn usage_reading(used: f32, show_used: bool) -> String {
    let used = used.clamp(0., 100.).round() as u8;
    if show_used {
        format!("{used}% used")
    } else {
        format!("{}% left", 100 - used)
    }
}

/// [`usage_reading`] in the direction `display.usage_display` picks (`left` by default).
pub(crate) fn configured_usage_reading(used: f32) -> String {
    usage_reading(
        used,
        jcode_base::config::config().display.usage_display_used(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn remote_hosts_never_fall_back_to_local_accounts(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let local =
                crate::accounts::parse(r#"{"providers":[{"id":"local","status":"available"}]}"#)
                    .unwrap();
            let work =
                crate::accounts::parse(r#"{"providers":[{"id":"work","status":"available"}]}"#)
                    .unwrap();
            cx.set_global(StatusAccounts(local));
            cx.set_global(RemoteStatusAccounts(std::collections::HashMap::from([(
                "paired:work".into(),
                work,
            )])));
            assert_eq!(accounts_for_host(cx, None).unwrap()[0].id, "local");
            assert_eq!(
                accounts_for_host(cx, Some("paired:work")).unwrap()[0].id,
                "work"
            );
            assert!(accounts_for_host(cx, Some("paired:missing")).is_none());
        });
    }

    #[test]
    fn a_ten_percent_reading_says_what_the_info_widget_says() {
        assert_eq!(usage_reading(10., false), "90% left");
        assert_eq!(usage_reading(10., true), "10% used");
        assert_eq!(
            usage_reading(89.6, false),
            "10% left",
            "rounded on the used side"
        );
    }

    #[test]
    fn the_ramp_flips_at_the_info_widgets_rounded_thresholds() {
        let theme = crate::theme::Theme::global();
        assert_eq!(usage_color(69.4, theme), gpui::rgb(0x64c864).into());
        assert_eq!(usage_color(69.6, theme), theme.WARN, "70% used is 30% left");
        assert_eq!(
            usage_color(89.6, theme),
            theme.ERROR,
            "90% used is 10% left"
        );
    }
}
