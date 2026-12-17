use crate::accounts::Credits;

pub(super) fn short_window_name(name: &str) -> String {
    let lower = name.to_lowercase();
    if lower.starts_with("5-hour") || lower.starts_with("5 hour") {
        "5h".into()
    } else if lower.starts_with("7-day") || lower.starts_with("7 day") || lower.contains("week") {
        "7d".into()
    } else {
        name.split_whitespace().next().unwrap_or(name).to_owned()
    }
}

fn compact_amount(value: f64) -> String {
    if value >= 1000.0 {
        let rounded = (value / 100.0).round() / 10.0;
        format!("{rounded}k")
    } else {
        format!("{value:.0}")
    }
}

pub(super) fn compact_credit(credits: &Credits) -> Option<String> {
    // One computation with the accounts meter: the monthly cap's remaining
    // room, never a prepaid balance that sits beside the cap.
    let left = credits.cap_remaining()?;
    let limit = credits.limit?;
    let prefix = match credits.unit? {
        jcode_base::usage::CreditUnit::Usd => "$",
        jcode_base::usage::CreditUnit::Credits => "",
    };
    Some(format!(
        "{prefix}{}/{prefix}{}",
        compact_amount(left),
        compact_amount(limit)
    ))
}

#[test]
fn credit_amounts_use_compact_thousands() {
    assert_eq!(compact_amount(29533.56), "29.5k");
    assert_eq!(compact_amount(50000.0), "50k");
    assert_eq!(compact_amount(450.0), "450");
}

#[test]
fn compact_credit_shows_cap_remaining_not_a_zero_prepaid_balance() {
    let credits = Credits {
        known: true,
        summary: "0 credits left \u{b7} 125.5 of 2500 credits used".into(),
        used_fraction: Some(125.5 / 2500.),
        balance: Some(0.0),
        used: Some(125.5),
        limit: Some(2500.),
        unit: Some(jcode_base::usage::CreditUnit::Credits),
        resets_at: Some("2026-12-01T00:00:00Z".into()),
        resets_estimated: false,
    };
    assert_eq!(
        credits.monthly_meter().unwrap().reading,
        "2,374 of 2,500 credits left"
    );
    assert_eq!(compact_credit(&credits).as_deref(), Some("2.4k/2.5k"));
}

#[test]
fn compact_credit_uses_the_monthly_cap_when_balance_differs() {
    let credits = Credits {
        known: true,
        summary: "50000 credits left \u{b7} 5952.86 of 50000 credits used".into(),
        used_fraction: Some(5952.86 / 50000.),
        balance: Some(50000.0),
        used: Some(5952.86),
        limit: Some(50000.),
        unit: Some(jcode_base::usage::CreditUnit::Credits),
        resets_at: None,
        resets_estimated: false,
    };
    assert_eq!(compact_credit(&credits).as_deref(), Some("44k/50k"));
}
