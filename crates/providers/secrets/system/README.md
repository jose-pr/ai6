# ai6-secret-system

[![Version](https://img.shields.io/badge/version-0.1.0--dev-blue.svg)](https://github.com/jose-pr/ai6/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/jose-pr/ai6/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/jose-pr/ai6/blob/main/LICENSE)
[![Docs](https://img.shields.io/badge/docs-latest-blue.svg)](https://jose-pr.github.io/ai6/rust/ai6_secret_system/)
[![CI](https://img.shields.io/github/actions/workflow/status/jose-pr/ai6/test.yml)](https://github.com/jose-pr/ai6/actions/workflows/test.yml)

The `system` secret provider for [AI6](https://github.com/jose-pr/ai6): **a secret is an entry
of the host's own secret store**, so a token a person already keeps there is never copied into a
configuration file. It reads, and it stores (Outer Office's masked box keeps a value here without
the value ever being read back). See the
[API header](https://github.com/jose-pr/ai6/blob/main/crates/providers/secrets/system/AGENTS.md).

## Features

- Windows Credential Manager: a generic credential `<service>/<key>`, the value as UTF-16.
- Linux: the Secret Service through libsecret's `secret-tool`. The value travels on the
  program's standard input and output, never in an argument.
- A `service` namespace per instance, so another program's entries and these never meet.
- No value in any error or `Debug`; every buffer that held one is wiped.

Other platforms are refused when the instance is built. macOS's Keychain is not implemented.

## Installation

Part of the AI6 workspace; built with it, and loaded by a Station through `[station.plugins]`:

```bash
cargo build -p ai6 --features cli -p ai6-secret-system
```

## Quick start

```toml
[secret_provider.local]
provider = "system"
service = "ai6"          # default

[secret.signing]
provider = "local"
key = "signing key"      # the entry's name
env = "SIGNING_KEY"
```

On Linux the program `secret-tool` (package `libsecret` or `libsecret-tools`) and a running,
unlocked Secret Service such as GNOME Keyring or KWallet are needed.

## Development

```bash
cargo test -p ai6-secret-system
cargo clippy -p ai6-secret-system --all-targets -- -D warnings
# The real store of this host (Credential Manager; a Secret Service on Linux):
AI6_TEST_LIVE_SECRETS=1 cargo test -p ai6-secret-system --test live -- --ignored
```

The tests run on an in-memory store and, on Linux, a stand-in `secret-tool`; no account is
needed. The ignored live test keeps and reads one entry in a service of its own and removes it.

## License

MPL-2.0. See [LICENSE](https://github.com/jose-pr/ai6/blob/main/LICENSE).
