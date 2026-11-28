# ai6-secret-bitwarden

[![Version](https://img.shields.io/badge/version-0.1.0--dev-blue.svg)](https://github.com/jose-pr/ai6/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/jose-pr/ai6/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/jose-pr/ai6/blob/main/LICENSE)
[![Docs](https://img.shields.io/badge/docs-latest-blue.svg)](https://jose-pr.github.io/ai6/rust/ai6_secret_bitwarden/)
[![CI](https://img.shields.io/github/actions/workflow/status/jose-pr/ai6/test.yml)](https://github.com/jose-pr/ai6/actions/workflows/test.yml)

The `bitwarden` secret provider for [AI6](https://github.com/jose-pr/ai6): **a secret is a field
of one item of a Bitwarden or Vaultwarden vault**, read through the `bw` command line, which
decrypts on this host: the server only ever holds the encrypted vault. See the
[API header](https://github.com/jose-pr/ai6/blob/main/crates/providers/secrets/bitwarden/AGENTS.md).

## Features

- One item's `password`, `username`, `notes`, `uri`, `totp` seed or custom field per secret.
- Logs the CLI in with an API key and unlocks it with the master password, or takes an
  unlocked vault's session key; keeps the session and replaces it once if it lapses.
- Credentials are secret references the Station reads when it builds the instance, and travel to
  `bw` in its environment, never in an argument; a `BW_*` variable of the Station's own is not
  passed on.
- `https` servers only unless the operator sets `allow_http`.
- No value in any error or `Debug`; every buffer that held one is wiped.

## Installation

Part of the AI6 workspace; built with it, and loaded by a Station through `[station.plugins]`. It
needs the [Bitwarden CLI](https://bitwarden.com/help/cli/) (`bw`) on the Station's host:

```bash
cargo build -p ai6 --features cli -p ai6-secret-bitwarden
```

## Quick start

```toml
[secret_provider.vault]
provider = "bitwarden"
server = "https://vault.example"
data_dir = "/var/lib/ai6/bw"                      # a CLI state of its own
client_id = "user.00000000-0000-0000-0000-000000000000"
client_secret = { provider = "file", key = "bw-client-secret" }
password = { provider = "file", key = "bw-master" }

[secret.forge]
provider = "vault"
key = "forge token"                               # the item's name, or its ID
field = "password"                                # the default
env = "GH_TOKEN"
```

## Development

```bash
cargo test -p ai6-secret-bitwarden
cargo clippy -p ai6-secret-bitwarden --all-targets -- -D warnings
```

The tests run on a stand-in `bw` that keeps a small vault; no account is needed. The ignored live
test (`tests/live.rs`) needs a Vaultwarden account made for it and the `AI6_TEST_BW_*` settings the
file lists, plus `AI6_TEST_LIVE_SECRETS=1`.

## License

MPL-2.0. See [LICENSE](https://github.com/jose-pr/ai6/blob/main/LICENSE).
