//! Read-only Jcode gateway status, independent of the managed machine transport.
use jcode_base::subscription_catalog;
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum BackendHealth {
    Reachable(String),
    Unreachable,
    Unavailable,
    InvalidBase,
    /// No account backend is configured on this computer, so nothing was tried.
    NotConfigured,
}

pub enum AccountAccess {
    Verified(VerifiedAccount),
    NoKey,
    Rejected,
    Unavailable,
}

pub struct VerifiedAccount {
    email: String,
    features: Vec<Feature>,
    manage_url: Option<String>,
}

impl VerifiedAccount {
    pub fn email(&self, show_email: bool) -> Option<&str> {
        show_email.then_some(self.email.as_str())
    }

    pub fn features(&self) -> &[Feature] {
        &self.features
    }

    /// Where this backend lets the account manage its plan, when it says.
    pub fn manage_url(&self) -> Option<&str> {
        self.manage_url.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    VoiceTranscription,
    MemoryJev,
    BrowserJev,
}

impl Feature {
    pub fn label(self) -> &'static str {
        match self {
            Self::VoiceTranscription => "Voice transcription",
            Self::MemoryJev => "Memory Jev",
            Self::BrowserJev => "Browser Jev",
        }
    }
}

pub struct Snapshot {
    origin: Option<String>,
    health: BackendHealth,
    account: AccountAccess,
}

impl Snapshot {
    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    pub fn health(&self) -> &BackendHealth {
        &self.health
    }

    pub fn account(&self) -> &AccountAccess {
        &self.account
    }
}

#[derive(Deserialize)]
struct HealthReply {
    ok: bool,
    service: String,
}

#[derive(Deserialize)]
struct MeReply {
    email: String,
    #[serde(default)]
    manage_url: Option<String>,
    #[serde(default)]
    capabilities: Capabilities,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Capabilities {
    voice_transcription: bool,
    memory_jev: bool,
    browser_jev: bool,
}

fn map_health(reply: HealthReply) -> BackendHealth {
    if reply.ok && !reply.service.trim().is_empty() {
        BackendHealth::Reachable(reply.service)
    } else {
        BackendHealth::Unavailable
    }
}

fn map_account(reply: MeReply) -> AccountAccess {
    let email = reply.email.trim();
    if email.is_empty() {
        return AccountAccess::Unavailable;
    }
    let capabilities = reply.capabilities;
    let features = [
        (
            capabilities.voice_transcription,
            Feature::VoiceTranscription,
        ),
        (capabilities.memory_jev, Feature::MemoryJev),
        (capabilities.browser_jev, Feature::BrowserJev),
    ]
    .into_iter()
    .filter_map(|(enabled, feature)| enabled.then_some(feature))
    .collect();
    AccountAccess::Verified(VerifiedAccount {
        email: email.to_owned(),
        features,
        manage_url: reply
            .manage_url
            .filter(|url| url.starts_with("https://")),
    })
}

fn backend_url(base: &str) -> Option<Url> {
    let url = Url::parse(base.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

async fn health(client: &Client, base: &str) -> BackendHealth {
    match client.get(format!("{base}/health")).send().await {
        Ok(response) if response.status().is_success() => response
            .json::<HealthReply>()
            .await
            .map_or(BackendHealth::Unavailable, map_health),
        Ok(_) => BackendHealth::Unavailable,
        Err(_) => BackendHealth::Unreachable,
    }
}

async fn account(client: &Client, base: &str, key: Option<&str>) -> AccountAccess {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return AccountAccess::NoKey;
    };
    match client
        .get(format!("{base}/me"))
        .bearer_auth(key)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response
            .json::<MeReply>()
            .await
            .map_or(AccountAccess::Unavailable, map_account),
        Ok(response)
            if matches!(
                response.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) =>
        {
            AccountAccess::Rejected
        }
        _ => AccountAccess::Unavailable,
    }
}

async fn probe(base: &str, key: Option<&str>) -> Snapshot {
    let Some(url) = backend_url(base) else {
        return Snapshot {
            origin: None,
            health: BackendHealth::InvalidBase,
            account: AccountAccess::Unavailable,
        };
    };
    let base = url.as_str().trim_end_matches('/');
    let origin = Some(url.origin().ascii_serialization());
    let Ok(client) = Client::builder()
        .user_agent(format!("jcode-desktop/{}", crate::client_version()))
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return Snapshot {
            origin,
            health: BackendHealth::Unavailable,
            account: AccountAccess::Unavailable,
        };
    };
    let (health, account) = tokio::join!(health(&client, base), account(&client, base, key));
    Snapshot {
        origin,
        health,
        account,
    }
}

pub async fn load() -> Snapshot {
    let Some(base) = subscription_catalog::configured_api_base()
        .filter(|base| !base.trim().is_empty())
    else {
        return Snapshot {
            origin: None,
            health: BackendHealth::NotConfigured,
            account: AccountAccess::Unavailable,
        };
    };
    let key = subscription_catalog::configured_api_key();
    crate::network::run(async move { probe(&base, key.as_deref()).await })
    .await
    .unwrap_or(Snapshot {
        origin: None,
        health: BackendHealth::Unavailable,
        account: AccountAccess::Unavailable,
    })
}

pub fn screenshot_fixture() -> Snapshot {
    Snapshot {
        origin: Some("https://cloud.example.com".into()),
        health: BackendHealth::Reachable("jcode-cloud".into()),
        account: AccountAccess::Verified(VerifiedAccount {
            email: "ada@example.com".into(),
            manage_url: Some("https://cloud.example.com/account".into()),
            features: vec![
                Feature::VoiceTranscription,
                Feature::MemoryJev,
                Feature::BrowserJev,
            ],
        }),
    }
}

/// Test fixture: the state of a launch with no account backend configured.
pub fn not_configured_fixture() -> Snapshot {
    Snapshot {
        origin: None,
        health: BackendHealth::NotConfigured,
        account: AccountAccess::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    const HEALTH: &str = r#"{"ok":true,"service":"jcode-cloud"}"#;
    const ME: &str = r#"{"account_id":"acct_fixture","email":"ada@example.com","tier":"max","status":"active","capabilities":{"voice_transcription":true,"memory_jev":false,"browser_jev":true},"usage":{"used_usd":0,"budget_usd":1000000}}"#;

    #[test]
    fn maps_only_advertised_capabilities_and_respects_email_privacy() {
        let AccountAccess::Verified(account) = map_account(serde_json::from_str(ME).unwrap())
        else {
            panic!("the backend signed-in account must be recognized");
        };
        assert_eq!(account.email(false), None);
        assert_eq!(account.email(true), Some("ada@example.com"));
        assert_eq!(
            account.features(),
            &[Feature::VoiceTranscription, Feature::BrowserJev]
        );

        let minimal = serde_json::from_str(r#"{"email":"ada@example.com"}"#).unwrap();
        let AccountAccess::Verified(account) = map_account(minimal) else {
            panic!("identity must not require optional capability data");
        };
        assert!(account.features().is_empty());
    }

    #[test]
    fn accepts_only_a_positive_health_reply() {
        assert_eq!(
            map_health(serde_json::from_str(HEALTH).unwrap()),
            BackendHealth::Reachable("jcode-cloud".into())
        );
        let failing = serde_json::from_str(r#"{"ok":false,"service":"jcode-cloud"}"#).unwrap();
        assert_eq!(map_health(failing), BackendHealth::Unavailable);
    }

    #[test]
    fn reports_health_even_when_the_backend_rejects_the_key() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let base = format!("{origin}/v1/");
        let server = std::thread::spawn(move || {
            let mut paths = Vec::new();
            for socket in listener.incoming().take(2) {
                let socket = socket.unwrap();
                socket.set_read_timeout(Some(TIMEOUT)).unwrap();
                let mut request = BufReader::new(socket);
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                let (status, body, authorization) = match line.trim_end() {
                    "GET /v1/health HTTP/1.1" => ("200 OK", HEALTH, None),
                    "GET /v1/me HTTP/1.1" => ("401 Unauthorized", "{}", Some("Bearer test-key")),
                    other => panic!("unexpected request: {other}"),
                };
                paths.push(line.trim_end().to_owned());
                let mut bearer = None;
                loop {
                    line.clear();
                    assert_ne!(request.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("authorization")
                    {
                        bearer = Some(value.trim().to_owned());
                    }
                }
                assert_eq!(bearer.as_deref(), authorization);
                write!(request.get_mut(), "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            assert_ne!(paths[0], paths[1]);
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let snapshot = runtime.block_on(probe(&base, Some("test-key")));
        assert_eq!(snapshot.origin(), Some(origin.as_str()));
        assert_eq!(
            snapshot.health(),
            &BackendHealth::Reachable("jcode-cloud".into())
        );
        assert!(matches!(snapshot.account(), AccountAccess::Rejected));
        server.join().unwrap();
    }
}
