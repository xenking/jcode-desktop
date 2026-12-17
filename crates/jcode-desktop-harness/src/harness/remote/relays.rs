//! Relay URLs for the iroh machine, read from the shared Jcode config.
//!
//! `[iroh] relay_urls` lives in `$JCODE_HOME/config.toml`, the same home the
//! SDK reads `iroh/secret.key` from. Jcode's `IrohConfig` validates the list
//! when it deserializes, and this module converts the validated entries to
//! `iroh::RelayUrl` values before they reach the SDK. An absent or empty list
//! keeps iroh's public relays.

use std::path::{Path, PathBuf};

use iroh::RelayUrl;
use jcode_sdk::{ConnectOptions, Error, ErrorKind, JcodeClient, Result};

fn config_error(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidOption, message)
}

/// The Desktop machine's shared Jcode config path.
pub(super) fn config_path() -> Result<PathBuf> {
    crate::platform::jcode_home()
        .map(|home| home.join("config.toml"))
        .ok_or_else(|| {
            config_error("iroh.relay_urls: cannot resolve JCODE_HOME to read config.toml")
        })
}

/// Connect using the relay list in the config at `config_path`.
///
/// `connect` is the SDK boundary. The validated config list is converted to
/// `iroh::RelayUrl` values here and handed to it unchanged, so an empty list
/// reaches the SDK as an empty list and keeps the public relays.
pub(super) fn connect_iroh<F>(
    peer: &str,
    config_path: &Path,
    options: ConnectOptions,
    connect: F,
) -> Result<JcodeClient>
where
    F: FnOnce(&str, ConnectOptions, Vec<RelayUrl>) -> Result<JcodeClient>,
{
    let relays = relay_urls(config_path)?;
    connect(peer, options, relays)
}

/// Read and validate the relay list at `config_path`.
pub(super) fn relay_urls(config_path: &Path) -> Result<Vec<RelayUrl>> {
    let text = match std::fs::read_to_string(config_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(config_error(format!(
                "iroh.relay_urls: cannot read {}: {error}",
                config_path.display()
            )));
        }
    };
    parse_relay_urls(&text)
        .map_err(|error| config_error(format!("{}: {error}", config_path.display())))
}

fn parse_relay_urls(text: &str) -> std::result::Result<Vec<RelayUrl>, String> {
    #[derive(serde::Deserialize, Default)]
    struct IrohSection {
        #[serde(default)]
        iroh: jcode_base::config::IrohConfig,
    }

    let document: IrohSection =
        toml::from_str(text).map_err(|error| format!("invalid [iroh] config: {error}"))?;
    document
        .iroh
        .relay_urls
        .iter()
        .map(|relay| {
            relay.as_str().parse::<RelayUrl>().map_err(|error| {
                format!("iroh.relay_urls: {relay:?} is not a valid relay URL: {error}")
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    fn write_config(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    #[test]
    fn empty_config_reaches_the_sdk_as_an_empty_list() {
        for (name, text) in [
            ("empty list", "[iroh]\nrelay_urls = []\n"),
            ("absent list", "[iroh]\nenabled = true\n"),
        ] {
            let (_dir, path) = write_config(text);
            let attempted = Cell::new(false);
            let received = RefCell::new(None);
            let result = connect_iroh(
                "iroh:test",
                &path,
                ConnectOptions::default(),
                |_, _, relays| {
                    attempted.set(true);
                    *received.borrow_mut() = Some(relays);
                    Err(Error::new(ErrorKind::ConnectFailed, "test stub"))
                },
            );
            assert!(result.is_err(), "{name}");
            assert!(attempted.get(), "{name}");
            assert_eq!(received.into_inner(), Some(Vec::new()), "{name}");
        }
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("config.toml");
        assert!(relay_urls(&missing).unwrap().is_empty());
    }

    #[test]
    fn relay_path_prefix_reaches_the_sdk_intact() {
        let (_dir, path) =
            write_config("[iroh]\nrelay_urls = [\"https://relay.example/prefix\"]\n");
        let attempted = Cell::new(false);
        let received = RefCell::new(None);
        let result = connect_iroh(
            "iroh:test",
            &path,
            ConnectOptions::default(),
            |_, _, relays| {
                attempted.set(true);
                *received.borrow_mut() = Some(relays);
                Err(Error::new(ErrorKind::ConnectFailed, "test stub"))
            },
        );
        assert!(result.is_err());
        assert!(attempted.get());
        let relays = received.into_inner().unwrap();
        assert_eq!(relays.len(), 1);
        assert_eq!(relays[0].as_str(), "https://relay.example/prefix/");
    }

    #[test]
    fn invalid_relay_config_names_the_key_without_connecting() {
        let (_dir, path) = write_config("[iroh]\nrelay_urls = [\"http://relay.example/prefix\"]\n");
        let attempted = Cell::new(false);
        let result = connect_iroh("iroh:test", &path, ConnectOptions::default(), |_, _, _| {
            attempted.set(true);
            Err(Error::new(ErrorKind::ConnectFailed, "must not connect"))
        });
        let error = result.err().expect("invalid relay config connected");
        assert!(
            !attempted.get(),
            "connection attempted despite invalid config"
        );
        assert_eq!(error.kind, ErrorKind::InvalidOption);
        assert!(
            error.message.contains("iroh.relay_urls"),
            "{}",
            error.message
        );
        assert!(error.message.contains("https"), "{}", error.message);
    }
}
