# ai6-account-api-key

[![Version](https://img.shields.io/badge/version-0.1.0--dev-blue.svg)](https://github.com/jose-pr/ai6/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/jose-pr/ai6/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/jose-pr/ai6/blob/main/LICENSE)
[![Docs](https://img.shields.io/badge/docs-latest-blue.svg)](https://jose-pr.github.io/ai6/rust/ai6_account_api_key/)
[![CI](https://img.shields.io/github/actions/workflow/status/jose-pr/ai6/test.yml)](https://github.com/jose-pr/ai6/actions/workflows/test.yml)

The `api_key_accounts` account provider for [AI6](https://github.com/jose-pr/ai6): an Anthropic API
key (`anthropic-api-key`), a gateway's bearer token (`anthropic-auth-token`) and an OpenAI API key
(`codex-api-key`). It is the Guatiao `account_provider` kind, so a Station or any other host of that
kind can load it. See the
[API header](https://github.com/jose-pr/ai6/blob/main/crates/providers/accounts/api-key/AGENTS.md).

## Features

- The same kind ids, settings schemas and standards as the Claude Code and Codex account providers
  gave these kinds, so an account made before keeps reading.
- Reads each key's rate limits with one cheap authenticated request to the account's own endpoint,
  and lists the models the key may use by asking Claude Code or Codex once, with no turn.
- A key arrives sealed in the call's credentials and goes only to that endpoint, to the program's
  environment (Claude Code) or to `codex login --with-api-key` on standard input (Codex). It is in
  no answer, error, argument or log line.

## Installation

Part of the AI6 workspace; built with it, and loaded by a Station through `[station.plugins]`:

```bash
cargo build -p ai6-account-api-key
```

## Development

```bash
cargo test -p ai6-account-api-key
cargo clippy -p ai6-account-api-key --all-targets -- -D warnings
```

The tests run a stand-in for `claude` and `codex` and a loopback server for the rate-limit read; no
account is needed.

## License

MPL-2.0. See [LICENSE](https://github.com/jose-pr/ai6/blob/main/LICENSE).
