use jcode_sdk::api::RoutingView;
use jcode_sdk::{JcodeClient, ModelRouteInfo, RoutingIntentAction, RoutingRoutePinScope};

use crate::harness::protocol::{RoutePinView, Update};
use crate::harness::session::runtime_info::runtime_info;
use crate::harness::updates::UpdateSender;

pub(super) struct Attachment<'a> {
    client: &'a JcodeClient,
    real_id: &'a str,
    session_id: &'a str,
    updates: &'a UpdateSender,
    id: u64,
}

impl<'a> Attachment<'a> {
    pub(super) fn new(
        client: &'a JcodeClient,
        real_id: &'a str,
        session_id: &'a str,
        updates: &'a UpdateSender,
        id: u64,
    ) -> Self {
        Self {
            client,
            real_id,
            session_id,
            updates,
            id,
        }
    }

    pub(super) fn refresh(&self) {
        let diagnostics = self.client.routing_view().map_err(|error| error.message);
        let pins = self.read(diagnostics.as_ref().ok());
        let _ = self.updates.send(Update::SessionRoutingView {
            session_id: self.session_id.to_owned(),
            result: diagnostics,
        });
        let _ = self.updates.send(Update::RoutePins {
            session_id: self.session_id.to_owned(),
            result: pins,
        });
    }

    pub(super) fn mutate(&self, attachment_id: u64, action: RoutingIntentAction) {
        let result = if self.id == attachment_id {
            self.client
                .route_pin(self.real_id, action)
                .map(drop)
                .map_err(|error| error.message)
        } else {
            Err("The connection changed. Choose the route again.".into())
        };
        if self.id == attachment_id {
            self.refresh();
        }
        let _ = self.updates.send(Update::RoutePinSettled {
            session_id: self.session_id.to_owned(),
            attachment_id,
            result,
        });
    }

    fn read(&self, diagnostics: Option<&RoutingView>) -> Result<RoutePinView, String> {
        let effective = self
            .client
            .route_pin(self.real_id, RoutingIntentAction::RoutePinStatus)
            .map_err(|error| error.message)?;
        let server = if effective
            .as_ref()
            .is_some_and(|pin| pin.scope == RoutingRoutePinScope::Session)
        {
            self.client
                .route_pin(self.real_id, RoutingIntentAction::RoutePinStatusForServer)
                .map_err(|error| error.message)?
        } else {
            effective.clone()
        };
        Ok(RoutePinView {
            attachment_id: self.id,
            effective,
            server,
            routes: self.routes(diagnostics),
        })
    }

    fn routes(&self, diagnostics: Option<&RoutingView>) -> Result<Vec<ModelRouteInfo>, String> {
        runtime_info(self.client, self.real_id)
            .map(|info| exact_routes(info.routes, diagnostics))
            .map_err(|error| error.message)
    }
}

fn exact_routes(
    routes: Vec<ModelRouteInfo>,
    diagnostics: Option<&RoutingView>,
) -> Vec<ModelRouteInfo> {
    routes
        .into_iter()
        .filter(|route| route.available)
        .filter_map(|mut route| {
            if route.account.is_none() {
                route.account =
                    Some(named_profile_account(&route.api_method, diagnostics?)?.to_owned());
            }
            Some(route)
        })
        .collect()
}

fn named_profile_account<'a>(api_method: &str, view: &'a RoutingView) -> Option<&'a str> {
    use jcode_base::provider::ModelRouteApiMethod;
    let ModelRouteApiMethod::OpenAiCompatible {
        profile_id: Some(profile),
    } = ModelRouteApiMethod::parse(api_method)
    else {
        return None;
    };
    let mut candidates = view
        .api_keys
        .iter()
        .filter(|provider| provider.provider == profile)
        .flat_map(|provider| &provider.keys)
        .map(|key| key.account.as_str())
        .filter(|account| {
            account
                .split_once(':')
                .map_or(*account, |(provider, _)| provider)
                == profile
        });
    let only = candidates.next()?;
    candidates.all(|account| account == only).then_some(only)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_session_types::routing::{RoutingApiKeyView, RoutingKeyView};

    #[test]
    fn named_profile_routes_use_only_unique_server_account_metadata() {
        let key = |account: &str, active| RoutingKeyView {
            account: account.into(),
            label: None,
            source: "stored".into(),
            active,
            routed: true,
            windows: vec![],
        };
        let mut view = RoutingView {
            api_keys: vec![RoutingApiKeyView {
                provider: "work".into(),
                keys: vec![key("work:org", true)],
            }],
            ..Default::default()
        };
        assert_eq!(
            named_profile_account("openai-compatible:work", &view),
            Some("work:org")
        );
        assert_eq!(named_profile_account("openai-compatible:home", &view), None);
        assert_eq!(named_profile_account("claude-oauth", &view), None);
        view.api_keys[0].keys.push(key("work:other-org", false));
        assert_eq!(named_profile_account("openai-compatible:work", &view), None);
    }
}
