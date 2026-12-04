use jcode_session_types::SpawnGrant;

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
    parts.push(match &grant.spawn {
        Some(rights) if rights.depth > 0 && rights.max_agents > 0 => {
            format!("Spawn depth {}", rights.depth)
        }
        _ => "No spawn".into(),
    });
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
