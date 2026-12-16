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
    let (used, limit) = credits.used.zip(credits.limit)?;
    if !credits.known || !used.is_finite() || !limit.is_finite() || limit <= 0.0 {
        return None;
    }
    let left = credits
        .balance
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or((limit - used).max(0.0));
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
