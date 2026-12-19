# Jcode Desktop (xenking fork)

This is my personal fork of the upstream Jcode Desktop app. I follow upstream and keep only what I use.

## What this fork changes

- [Machine workspaces](docs/FORK_LEDGER.md) group sessions by their paired machine in one window.
- The [dictation backend picker](docs/voice-backends.md) includes Soniox and a SuperWhisper bridge.
- Native ask and [applet cards](docs/applet-api.md) support interaction directly in the chat.
- In-app updates use the [xenking release channel](docs/FORK_UPDATES.md).
- [User and developer guide](docs/desktop-guide.md)
- [Product vision](PRODUCT.md)

## Build from source

Clone [xenking/jcode](https://github.com/xenking/jcode) and this repository as siblings named `jcode` and `jcode-desktop`. From `jcode-desktop`, run:

```sh
# On macOS, select Xcode with the Metal toolchain installed.
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
justrust build -p jcode-desktop
```

## Remote machines over iroh (experimental)

Default builds of Desktop include the iroh machine. A build made with
`--no-default-features` needs `--features iroh`. Use an iroh-enabled
`jcode serve` on the remote machine. It does not need Tailscale or SSH.

On the Desktop machine, run `jcode iroh identity` using the same `JCODE_HOME`
as Desktop. Add its public Endpoint ID to the server's allowlist with
`jcode iroh allow CLIENT_ENDPOINT_ID "Desktop"`. Set `enabled = true` under
`[iroh]` in the server's `config.toml` and start or restart the server. Do not
copy the client's `iroh/secret.key` to the server.

In **Machines**, enter `iroh:<server-endpoint-id>` or `iroh:<server-ticket>`
in the host field and click **Connect**. The server logs a ticket when its
iroh listener starts.

To use your own relay instead of iroh's public relays, set `[iroh] relay_urls`
in the Desktop machine's `$JCODE_HOME/config.toml`, the same `JCODE_HOME` as
`jcode iroh identity` and `iroh/secret.key`, for example
`relay_urls = ["https://relay.example/iroh-relay"]`. A non-empty list replaces
the public relays and keeps each URL's path prefix, while an empty or absent
list keeps the public relays. A relay generally admits only allowlisted
Endpoint IDs, so a machine whose Endpoint ID is not on the relay's allowlist
cannot use it. See
[`docs/IROH_TRANSPORT.md`](https://github.com/xenking/jcode/blob/master/docs/IROH_TRANSPORT.md)
in Jcode for the config, allowlist and relay details.

[MIT License](LICENSE). Copyright (c) 2026 Jeremy Huang.
