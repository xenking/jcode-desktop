//! Platforms without shared OpenSSH control sockets keep the SDK's isolated
//! transport behavior and security defaults.

use crate::remote_targets::RemoteTarget;

#[derive(Clone, Default)]
pub(in crate::harness) struct RemoteTransports;

impl RemoteTransports {
    pub(in crate::harness) fn connect(
        &self,
        host: &str,
    ) -> jcode_sdk::Result<jcode_sdk::JcodeClient> {
        self.connect_with_progress(host, &mut |_| {})
            .map(|(client, _)| client)
    }

    pub(in crate::harness) fn connect_read_only(
        &self,
        host: &str,
    ) -> jcode_sdk::Result<jcode_sdk::JcodeClient> {
        if crate::managed_cloud::Destination::parse(host.trim()).is_some() {
            return Err(jcode_sdk::Error::new(
                jcode_sdk::ErrorKind::ConnectFailed,
                "No established Jcode Cloud connection for account polling",
            ));
        }
        self.connect(host)
    }

    pub(in crate::harness) fn connect_with_progress(
        &self,
        host: &str,
        progress: &mut dyn FnMut(&str),
    ) -> jcode_sdk::Result<(jcode_sdk::JcodeClient, bool)> {
        let target = RemoteTarget::parse(host).map_err(|message| {
            jcode_sdk::Error::new(jcode_sdk::ErrorKind::InvalidOption, message)
        })?;
        let host = match target {
            RemoteTarget::Cloud(destination) => {
                return crate::managed_cloud::connect_with_sync_status(
                    progress,
                    format!("jcode-desktop-remote/{}", crate::client_version()),
                    |account, key| crate::managed_cloud::request_connect(account, destination, key),
                    |options, _, _| jcode_sdk::JcodeClient::connect_ssh(options),
                )
                .map_err(|message| {
                    jcode_sdk::Error::new(jcode_sdk::ErrorKind::ConnectFailed, message)
                });
            }
            RemoteTarget::Iroh(peer) => return super::connect_iroh(peer),
            RemoteTarget::Paired(_) => {
                return Err(jcode_sdk::Error::new(
                    jcode_sdk::ErrorKind::InvalidOption,
                    "Paired machines are not supported on this platform",
                ));
            }
            RemoteTarget::Ssh(host) => host,
        };
        jcode_sdk::JcodeClient::connect_ssh(jcode_sdk::SshConnectOptions {
            supports_inline_html: crate::supports_inline_html(),
            supports_user_response: true,
            supports_applets: true,
            client_name: format!("jcode-desktop-remote/{}", crate::client_version()),
            connect_timeout: std::time::Duration::from_secs(20),
            request_timeout: Some(std::time::Duration::from_secs(30)),
            ..jcode_sdk::SshConnectOptions::new(host)
        })
        .map(|client| (client, false))
    }
}
