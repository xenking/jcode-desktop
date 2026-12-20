//! The context picker reads cached MCP catalogs without starting servers.
//! A live refresh or a skill preview requires an explicit user action.
use anyhow::{Context, Result, ensure};
use jcode_base::mcp::{
    McpClient, McpConfig, McpSchemaCache, McpSkill, McpToolDef, fingerprint_config,
};
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tool {
    pub name: String,
    pub description: String,
}

fn tool_rows(tools: &[McpToolDef]) -> Arc<[Tool]> {
    tools
        .iter()
        .map(|tool| Tool {
            name: tool.name.clone(),
            description: tool.description.clone().unwrap_or_default(),
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Server {
    pub name: String,
    pub enabled: bool,
    pub transport: String,
    pub tools: Arc<[Tool]>,
    pub skills: Arc<[McpSkill]>,
    pub preview: Option<(String, Arc<str>)>,
    pub refreshed: bool,
    pub notice: Option<String>,
    fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Operation {
    SetEnabled(bool),
    Refresh,
    Lookup(String),
    Preview(String),
}

pub(crate) fn load(project: Option<&Path>) -> Vec<Server> {
    servers(&McpConfig::load_for_dir(project), &McpSchemaCache::load())
}

fn servers(config: &McpConfig, cache: &McpSchemaCache) -> Vec<Server> {
    let mut servers: Vec<_> = config
        .servers
        .iter()
        .map(|(name, cfg)| Server {
            name: name.clone(),
            enabled: cfg.is_enabled(),
            transport: cfg
                .remote_transport()
                .map_or("Local", |kind| kind.label())
                .to_owned(),
            tools: tool_rows(cache.tools_for(name, cfg).unwrap_or_default()),
            fingerprint: fingerprint_config(cfg),
            ..Server::default()
        })
        .collect();
    servers.sort_by_key(|server| server.name.to_lowercase());
    servers
}

pub(super) fn overview(servers: &[Server]) -> String {
    servers
        .iter()
        .map(|server| format!("{}  ·  {}", server.name, server.summary()))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Server {
    pub(crate) fn fixture(name: &str, enabled: bool, tools: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            enabled,
            transport: "Local".into(),
            tools: tools
                .iter()
                .map(|tool| Tool {
                    name: (*tool).into(),
                    description: format!("Look up documents with {tool}."),
                })
                .collect(),
            ..Self::default()
        }
    }

    pub(super) fn summary(&self) -> String {
        let status = if self.enabled { "Enabled" } else { "Disabled" };
        let mut info = format!("{status} · {}", self.transport);
        if self.refreshed || !self.tools.is_empty() {
            info.push_str(&format!(" · {} tools", self.tools.len()));
        }
        if !self.skills.is_empty() {
            info.push_str(&format!(" · {} skills", self.skills.len()));
        }
        info
    }

    pub(super) fn perform(mut self, project: Option<&Path>, operation: Operation) -> Self {
        self.notice = None;
        if let Err(err) = self.run(project, operation) {
            // Underlying connection errors may contain environment or URL details.
            self.notice = Some(err.to_string());
        }
        self
    }

    fn run(&mut self, project: Option<&Path>, operation: Operation) -> Result<()> {
        ensure!(!self.fingerprint.is_empty(), "Offline preview");
        if let Operation::SetEnabled(enabled) = operation {
            McpConfig::set_server_enabled(project, &self.name, &self.fingerprint, enabled)
                .context("Cannot change startup settings. Reopen the picker and retry.")?;
            self.enabled = enabled;
            self.preview = None;
            self.notice = Some("Saved for new sessions in this project.".into());
            return Ok(());
        }
        let current = McpConfig::load_for_dir(project);
        let cfg = current
            .servers
            .get(&self.name)
            .context("Server no longer configured")?;
        ensure!(
            cfg.is_enabled() && self.enabled && fingerprint_config(cfg) == self.fingerprint,
            "Server settings changed. Reopen the picker."
        );
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("Cannot start MCP client")?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(20), async {
                    let mut client = McpClient::connect_in_dir(self.name.clone(), cfg, project)
                        .await
                        .context("Connection failed. Check server settings and authentication.")?;
                    if operation == Operation::Refresh {
                        McpSchemaCache::sync_server(&self.name, cfg, &client.tools());
                    }
                    let result = self.read(&client, operation).await;
                    client.shutdown().await;
                    result
                })
                .await
                .context("Server timed out. Retry refresh.")?
            })
    }

    async fn read(&mut self, client: &McpClient, operation: Operation) -> Result<()> {
        let handle = client.handle();
        match operation {
            Operation::Refresh => {
                self.tools = tool_rows(&client.tools());
                self.preview = None;
                self.skills = Arc::default();
                self.refreshed = true;
                self.skills = handle
                    .list_skills()
                    .await
                    .context("Tools refreshed. Skills could not be listed.")?
                    .into();
            }
            Operation::Lookup(uri) => {
                let skill = handle
                    .get_skill(&uri)
                    .await
                    .context("Cannot find this skill on this server.")?;
                let mut skills = self.skills.to_vec();
                skills.retain(|entry| entry.uri() != uri);
                skills.push(skill);
                self.skills = skills.into();
                self.preview = None;
            }
            Operation::Preview(uri) => {
                let skill = self
                    .skills
                    .iter()
                    .find(|s| s.uri() == uri && s.server() == self.name)
                    .context("Skill unavailable. Refresh the list.")?;
                let text = handle
                    .read_skill(skill)
                    .await
                    .context("Could not verify this skill. Refresh the list and try again.")?;
                ensure!(
                    text.len() <= 64 * 1024 && !text.contains('\0'),
                    "Choose a text skill up to 64 KiB, the draft context limit."
                );
                self.preview = Some((uri, text.into()));
            }
            Operation::SetEnabled(_) => unreachable!("handled without connecting"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(json: &str) -> McpConfig {
        serde_json::from_str(json).expect("config parses")
    }

    #[test]
    fn servers_list_by_name_with_their_cached_tools_or_their_kind() {
        let config = config(
            r#"{"mcpServers":{
                "Zed":{"command":"zed-mcp"},
                "alpha":{"command":"alpha-mcp"},
                "remote":{"type":"http","url":"https://example.invalid/mcp"},
                "off":{"command":"off-mcp","disabled":true}
            }}"#,
        );
        let alpha = &config.servers["alpha"];
        let cache: McpSchemaCache = serde_json::from_value(serde_json::json!({
            "version": 2,
            "servers": {"alpha": {
                "fingerprint": jcode_base::mcp::fingerprint_config(alpha),
                "tools": [{"name": "search", "inputSchema": {}}, {"name": "fetch", "inputSchema": {}}]
            }}
        }))
        .expect("cache parses");
        let listed: Vec<_> = servers(&config, &cache)
            .into_iter()
            .map(|server| (server.name.clone(), server.summary()))
            .collect();
        assert_eq!(
            listed,
            [
                ("alpha".into(), "Enabled · Local · 2 tools".into()),
                ("off".into(), "Disabled · Local".into()),
                ("remote".into(), "Enabled · http".into()),
                ("Zed".into(), "Enabled · Local".into()),
            ]
        );
    }

    #[test]
    fn tools_cached_for_a_reconfigured_server_are_not_claimed() {
        let config = config(r#"{"servers":{"alpha":{"command":"alpha-mcp","args":["--new"]}}}"#);
        let cache: McpSchemaCache = serde_json::from_value(serde_json::json!({
            "version": 2,
            "servers": {"alpha": {"fingerprint": "an-older-config", "tools": [{"name": "search", "inputSchema": {}}]}}
        }))
        .expect("cache parses");
        assert_eq!(servers(&config, &cache)[0].summary(), "Enabled · Local");
    }
}
