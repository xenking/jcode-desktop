//! GPUI-free rules for the model picker's Sources column: which route speaks
//! for a provider/account group, whether the group is the active one, whether
//! its routes mix accounts, and how the column's own filter matches. The
//! picker supplies the catalog lookups, so these rules know no catalog types.

/// The filter as the column compares it: trimmed, ASCII lowercase.
#[must_use]
pub fn normalize_query(query: &str) -> String {
    query.trim().to_ascii_lowercase()
}

/// Whether the `All` row survives a normalized filter.
#[must_use]
pub fn offers_all(query: &str) -> bool {
    query.is_empty() || "all".contains(query)
}

/// Whether a normalized filter matches any of a group's lowercase fields.
/// An empty filter matches every group.
#[must_use]
pub fn matches_query(query: &str, fields: &[&str]) -> bool {
    query.is_empty() || fields.iter().any(|field| field.contains(query))
}

/// The route a group's row reads its account, icon and quota from. Usage
/// ticks reorder a group's members, so the first-ranked member would change
/// under the reader. This picks the route being served, else a route on the
/// serving account, else the lowest spec, none of which usage moves.
#[must_use]
pub fn sample_index<'a>(
    members: &[String],
    current: Option<&str>,
    serving_account: Option<&str>,
    account_of: impl Fn(&str) -> Option<&'a str>,
) -> Option<usize> {
    members
        .iter()
        .position(|spec| current == Some(spec.as_str()))
        .or_else(|| {
            let serving = serving_account?;
            members
                .iter()
                .position(|spec| account_of(spec) == Some(serving))
        })
        .or_else(|| {
            members
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| a.cmp(b))
                .map(|(index, _)| index)
        })
}

/// Whether a group serves the current account or holds the current route.
#[must_use]
pub fn group_is_active<'a>(
    members: &[String],
    current: Option<&str>,
    serving_account: Option<&str>,
    account_of: impl Fn(&str) -> Option<&'a str>,
) -> bool {
    members.iter().any(|spec| {
        let account = account_of(spec);
        account.is_some() && account == serving_account
    }) || current.is_some_and(|current| members.iter().any(|spec| spec == current))
}

/// Whether any route of a group sits on another account than `sample`. A
/// group is a provider and API method, so routes billed to different API keys
/// share one, and its row then names no single account.
#[must_use]
pub fn accounts_differ<K: PartialEq>(
    members: &[String],
    sample: &str,
    account_of: impl Fn(&str) -> K,
) -> bool {
    let sample = account_of(sample);
    members.iter().any(|spec| account_of(spec) != sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(list: &[&str]) -> Vec<String> {
        list.iter().map(|spec| (*spec).to_owned()).collect()
    }

    fn account_of<'a>(table: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<&'a str> {
        move |spec| {
            table
                .iter()
                .find(|(route, _)| *route == spec)
                .map(|(_, account)| *account)
        }
    }

    #[test]
    fn the_serving_route_speaks_for_its_group_even_when_usage_reorders_it() {
        let table = [("b", "openai:work"), ("a", "openai:home")];
        let members = specs(&["b", "a"]);
        assert_eq!(
            sample_index(&members, Some("b"), Some("openai:home"), account_of(&table)),
            Some(0)
        );
    }

    #[test]
    fn without_a_serving_route_the_serving_account_speaks_then_the_lowest_spec() {
        let table = [
            ("b", "openai:work"),
            ("a", "openai:home"),
            ("c", "openai:work"),
        ];
        let members = specs(&["c", "b", "a"]);
        assert_eq!(
            sample_index(&members, None, Some("openai:work"), account_of(&table)),
            Some(0)
        );
        assert_eq!(
            sample_index(&members, None, None, account_of(&table)),
            Some(2)
        );
        assert_eq!(
            sample_index(&members, None, Some("nobody"), account_of(&table)),
            Some(2)
        );
        assert_eq!(sample_index(&[], None, None, account_of(&table)), None);
    }

    #[test]
    fn a_group_is_active_when_it_serves_the_account_or_holds_the_current_route() {
        let table = [("a", "openai:home"), ("b", "openai:work")];
        let members = specs(&["a", "b"]);
        let active =
            |current, serving| group_is_active(&members, current, serving, account_of(&table));
        assert!(active(None, Some("openai:work")));
        assert!(active(Some("a"), None));
        assert!(!active(Some("z"), Some("other")));
        assert!(!active(None, None));
    }

    #[test]
    fn routes_on_different_accounts_are_mixed() {
        let table = [("a", "openai:home"), ("b", "openai:work")];
        assert!(accounts_differ(
            &specs(&["a", "b"]),
            "a",
            account_of(&table)
        ));
        assert!(!accounts_differ(&specs(&["a"]), "a", account_of(&table)));
        // A route that names no account differs from one that does.
        assert!(accounts_differ(
            &specs(&["a", "x"]),
            "a",
            account_of(&table)
        ));
    }

    #[test]
    fn the_filter_ignores_case_and_outer_space_and_keeps_all_for_prefixes_of_all() {
        assert_eq!(normalize_query("  AnThro "), "anthro");
        assert!(offers_all(""));
        assert!(offers_all("al"));
        assert!(!offers_all("claude"));
        assert!(matches_query("", &["anything"]));
        assert!(matches_query("opus", &["claude", "claude-opus"]));
        assert!(!matches_query("gpt", &["claude"]));
    }
}
