use jcode_session_types::{SpawnGrant, SpawnGrantEdit, SpawnRights};

pub const GRANT_FIELD_LABELS: [&str; 6] = [
    "Max agents",
    "Depth",
    "Tool calls",
    "Runtime (seconds)",
    "Allowed models",
    "Allowed profiles",
];

pub fn parse_grant(
    [agents, depth, calls, runtime, models, profiles]: [&str; 6],
) -> Result<SpawnGrantEdit, String> {
    fn number<T: std::str::FromStr>(value: &str, label: &str) -> Result<T, String> {
        value
            .trim()
            .parse()
            .map_err(|_| format!("{label} must be a non-negative whole number."))
    }
    fn limit(value: &str, label: &str) -> Result<Option<u64>, String> {
        if value.trim().is_empty() {
            Ok(None)
        } else {
            number(value, label).map(Some)
        }
    }
    fn allowlist(value: &str) -> Vec<String> {
        value
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect()
    }
    Ok(SpawnGrantEdit {
        rights: SpawnRights {
            max_agents: number(agents, GRANT_FIELD_LABELS[0])?,
            depth: number(depth, GRANT_FIELD_LABELS[1])?,
            models: allowlist(models),
            profiles: allowlist(profiles),
        },
        tool_calls: limit(calls, GRANT_FIELD_LABELS[2])?,
        runtime_secs: limit(runtime, GRANT_FIELD_LABELS[3])?,
    })
}

pub fn summary(grant: &SpawnGrant) -> String {
    let mut parts = Vec::new();
    if !grant.modes.is_empty() {
        parts.push(
            grant
                .modes
                .iter()
                .map(|mode| format!("/{}", mode.trim_start_matches('/')))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    if let Some(profile) = &grant.profile {
        parts.push(profile.clone());
    }
    parts.push(authority_summary(grant));
    parts.join(" · ")
}

pub fn authority_summary(grant: &SpawnGrant) -> String {
    let mut parts = vec![match &grant.spawn {
        Some(rights) if rights.depth > 0 && rights.max_agents > 0 => {
            format!("{} agents · depth {}", rights.max_agents, rights.depth)
        }
        _ => "No spawn".into(),
    }];
    if let Some(calls) = grant.limits.tool_calls {
        parts.push(format!("{calls} calls"));
    }
    if let Some(runtime) = grant.limits.runtime_secs {
        parts.push(format!("{runtime}s"));
    }
    parts.join(" · ")
}

pub fn details(grant: &SpawnGrant) -> Vec<String> {
    let mut parts = vec![summary(grant)];
    match grant.tools.as_deref() {
        Some([]) => parts.push("Tools: none".into()),
        Some(tools) => parts.push(format!("Tools: {}", tools.join(", "))),
        None => {}
    }
    if !grant.exclude_tools.is_empty() {
        parts.push(format!(
            "Excluded tools: {}",
            grant.exclude_tools.join(", ")
        ));
    }
    if let Some(rights) = &grant.spawn {
        parts.push(format!("Descendant cap: {}", rights.max_agents));
        if !rights.profiles.is_empty() {
            parts.push(format!("Child profiles: {}", rights.profiles.join(", ")));
        }
        if !rights.models.is_empty() {
            parts.push(format!("Child models: {}", rights.models.join(", ")));
        }
    }
    let limits = grant.limits;
    if let Some(max) = limits.requests {
        parts.push(format!("Request limit: {max}"));
    }
    if let Some(max) = limits.tool_calls {
        parts.push(format!("Tool call limit: {max}"));
    }
    if let Some(max) = limits.runtime_secs {
        parts.push(format!("Runtime limit: {max}s"));
    }
    if let Some(max) = limits.cost_usd_milli {
        parts.push(format!("Cost limit: ${}.{:03}", max / 1000, max % 1000));
    }
    if let Some(max) = limits.context_tokens {
        parts.push(format!("Context limit: {max} tokens"));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_zero_and_distinguishes_blank_limits() {
        let grant = parse_grant(["2", "0", "0", " ", "openai:a, claude:b ", "research"]).unwrap();
        assert_eq!(grant.rights.depth, 0);
        assert_eq!(grant.rights.models, ["openai:a", "claude:b"]);
        assert_eq!(grant.tool_calls, Some(0));
        assert_eq!(grant.runtime_secs, None);
        assert!(parse_grant(["2", "-1", "", "", "", ""]).is_err());
    }

    #[test]
    fn summary_displays_delegated_capacity_and_budget() {
        let grant: SpawnGrant = serde_json::from_value(serde_json::json!({
            "spawn": {"depth": 2, "max_agents": 4},
            "limits": {"tool_calls": 40, "runtime_secs": 600}
        }))
        .unwrap();
        assert_eq!(summary(&grant), "4 agents · depth 2 · 40 calls · 600s");
    }

    #[test]
    fn shows_an_explicit_tool_denial_and_budget_limits() {
        let grant: SpawnGrant = serde_json::from_value(serde_json::json!({
            "modes": ["swarm"], "profile": "scout", "tools": [],
            "limits": {"requests": 5, "cost_usd_milli": 300}
        }))
        .unwrap();
        assert_eq!(
            details(&grant),
            [
                "/swarm · scout · No spawn",
                "Tools: none",
                "Request limit: 5",
                "Cost limit: $0.300",
            ]
        );
    }
}
