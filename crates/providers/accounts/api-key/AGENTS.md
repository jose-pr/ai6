# `ai6-account-api-key` — API header

Header-file-style reference for the `ai6-account-api-key` crate: the `api_key_accounts` account provider for
AI6, so it can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/jose-pr/ai6>.

No Cargo features. MSRV: Rust 1.89. Depends on `ai6` (no default features), `coqui-acp-api`, `coqui-acp-claude`,
`coqui-acp-codex` and `coqui-acp-harness`. The library is both an `rlib` and the Guatiao `cdylib` a host loads.
Provider ID `api_key_accounts`, kind `account_provider` (`coqui_acp_api::AccountProvider`). No `unsafe`.

## API

```rust
pub const PROVIDER_ID: &str = "api_key_accounts";
pub const KINDS: [&str; 3] = ["anthropic-api-key", "anthropic-auth-token", "codex-api-key"];
pub fn offer() -> AccountOffer;                       // the three kinds, usage for each, no login, no `local`
pub struct ApiKeyAccounts { /* settings, usage revisions */ }
impl ApiKeyAccounts { pub fn new(settings: ApiKeySettings) -> Self; }
impl From<ApiKeySettings> for ApiKeyAccounts { /* new */ }
impl coqui_acp_api::AccountProvider for ApiKeyAccounts { /* below */ }
pub struct ApiKeySettings { pub claude: ClaudeSide, pub codex: CodexSide, pub command_timeout_ms: u64, pub usage_timeout_ms: u64 }
pub struct ClaudeSide { pub executable: String, pub usage_endpoint: Option<String>, pub session: coqui_acp_claude::SessionSettings }
pub struct CodexSide  { pub executable: String, pub usage_endpoint: Option<String>, pub session: coqui_acp_codex::SessionSettings }
```

`ApiKeySettings` (`ToValue`, `FromValue`, `Schema`; an unknown top-level key is refused), the instance's
configuration; every key has a default:

| Key | Default | What |
| --- | --- | --- |
| `claude.executable` | `claude` | The Claude Code program that lists models |
| `claude.usage_endpoint` | Anthropic's API | Where a key with no `base_url` is read |
| `codex.executable` | `codex` | The Codex program that saves the key and lists models |
| `codex.usage_endpoint` | OpenAI's API | Where a key with no `openai_base_url` is read |
| `claude.*`, `codex.*` session limits | the harness's | The `SessionSettings` of each harness (`max_line_bytes`, ...) |
| `command_timeout_ms` | 60000 | The longest `codex login --with-api-key` may take |
| `usage_timeout_ms` | 10000 | The longest a rate-limits read may take |

## Behaviour

- **Kinds.** `anthropic-api-key` (credential `api_key`, setting `base_url`), `anthropic-auth-token` (credential
  `auth_token`, setting `base_url`) and `codex-api-key` (credential `api_key`, setting `openai_base_url`). Each entry
  is the one `coqui_acp_claude::accounts::catalog()` and `coqui_acp_codex::accounts::catalog()` give, so the ids,
  settings schemas and standards provided are what these kinds always had and an account made earlier reads the same.
  Any other kind (the harness's own logins, `harness-login`, an unknown id) is `GUATIAO_ERR_BAD_VALUE` from every call.
- `provides`: the standards the kind lists. `offers` and `describe`: the same on every call.
- `usage`: one authenticated read of the account's endpoint (`/v1/models?limit=1` for Anthropic, `/models` for
  OpenAI), the rate-limit headers as buckets; no program is started. `revision` grows when what is read changes.
- `models`: Claude Code or Codex is started once through the host's spawner with the key applied (`apply`,
  `apply_with` of the harness crates: an environment variable for Claude Code, `codex login --with-api-key` on standard
  input for Codex), and its model list is read with no turn. A program that cannot be asked is a listing that says why
  (`not installed`, `failed`), never an error.
- `renew`, `watch`: `GUATIAO_ERR_UNSUPPORTED` with a reason (a key does not expire in a way that can be renewed and is
  kept in no file a program renews); `login` and `signed_in`: `GUATIAO_ERR_UNSUPPORTED`. The kinds say `renews` false
  and list no sign-in method.
- Every call destroys the spawner, keeper and prompter it was handed before it answers, a refusal included.
- **The key.** It arrives in the grant's sealed credentials (`Secret<Credentials>`), is read for the call, and is in no
  answer, error, `Debug`, log line or argument: it goes only to the account's endpoint, to Claude Code's environment, and
  to Codex's standard input (which saves it in its own `auth.json`).

## Gotchas

- The tests need the stand-in `examples/fake_harness.rs` and the built library, which `cargo test -p
  ai6-account-api-key` builds into `target/<profile>/`; run it, not a single test binary built by hand.
- After renaming or removing a provider library, clean the plugin directory: a Station loads every provider library it
  finds.
- The Claude Code and Codex built-in providers no longer list these kinds (coqui-acp `c13a92a`): they refuse every call
  for them with `GUATIAO_ERR_BAD_VALUE`, so this provider is the only one that serves them. Their `accounts::catalog()`,
  `apply` and `read_limits` still know the kinds, which AI6 uses to apply a key to a Run.
