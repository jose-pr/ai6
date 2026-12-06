# `ai6-account-api-key` — API header

Header-file-style reference for the `ai6-account-api-key` crate: the `api_key_accounts` account provider for
AI6, so it can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/jose-pr/ai6>.

It keeps one kind, `anthropic-auth-token` (a gateway's bearer token), which no API vendor's provider keeps. The
Anthropic and OpenAI keys are `coqui-acp-anthropic`'s (`anthropic_accounts`) and `coqui-acp-openai`'s
(`openai_accounts`) kinds, linked into the Station; this crate holds none of their code.

No Cargo features. MSRV: Rust 1.89. Depends on `ai6` (no default features), `coqui-acp-api`, `coqui-acp-claude` and
`coqui-acp-harness`. The library is both an `rlib` and the Guatiao `cdylib` a host loads.
Provider ID `api_key_accounts`, kind `account_provider` (`coqui_acp_api::AccountProvider`). No `unsafe`.

## API

```rust
pub const PROVIDER_ID: &str = "api_key_accounts";
pub const KINDS: [&str; 1] = ["anthropic-auth-token"];
pub fn offer() -> AccountOffer;                       // the one kind, usage for it, no login, no `local`
pub struct ApiKeyAccounts { /* settings, usage revisions */ }
impl ApiKeyAccounts { pub fn new(settings: ApiKeySettings) -> Self; }
impl From<ApiKeySettings> for ApiKeyAccounts { /* new */ }
impl coqui_acp_api::AccountProvider for ApiKeyAccounts { /* below */ }
pub struct ApiKeySettings { pub claude: ClaudeSide, pub usage_timeout_ms: u64 }
pub struct ClaudeSide { pub executable: String, pub usage_endpoint: Option<String>, pub session: coqui_acp_claude::SessionSettings }
```

`ApiKeySettings` (`ToValue`, `FromValue`, `Schema`; an unknown top-level key is refused), the instance's
configuration; every key has a default:

| Key | Default | What |
| --- | --- | --- |
| `claude.executable` | `claude` | The Claude Code program that lists models |
| `claude.usage_endpoint` | Anthropic's API | Where a token with no `base_url` is read |
| `claude.*` session limits | the harness's | The `SessionSettings` (`max_line_bytes`, ...) |
| `usage_timeout_ms` | 10000 | The longest a rate-limits read may take |

## Behaviour

- **Kind.** `anthropic-auth-token` (credential `auth_token`, setting `base_url`), the entry
  `coqui_acp_claude::accounts::catalog()` gives, so the id, settings schema and standard provided are what the kind always
  had and an account made earlier reads the same. Any other kind (an Anthropic or OpenAI key, the harness's own logins,
  `harness-login`, an unknown id) is `GUATIAO_ERR_BAD_VALUE` from every call.
- `provides`: the standards the kind lists. `offers` and `describe`: the same on every call.
- `usage`: one authenticated read of the account's endpoint (`/v1/models?limit=1`), the rate-limit headers as buckets;
  no program is started. `revision` grows when what is read changes.
- `models`: Claude Code is started once through the host's spawner with the token applied (`apply` of the harness crate:
  an environment variable), and its model list is read with no turn. A program that cannot be asked is a listing that
  says why (`not installed`, `failed`), never an error.
- `renew`, `watch`: `GUATIAO_ERR_UNSUPPORTED` with a reason (a token does not expire in a way that can be renewed and is
  kept in no file a program renews); `login` and `signed_in`: `GUATIAO_ERR_UNSUPPORTED`. The kind says `renews` false
  and lists no sign-in method.
- Every call destroys the spawner, keeper and prompter it was handed before it answers, a refusal included.
- **The token.** It arrives in the grant's sealed credentials (`Secret<Credentials>`), is read for the call, and is in no
  answer, error, `Debug`, log line or argument: it goes only to the account's endpoint and to Claude Code's environment.

## Gotchas

- The tests need the stand-in `examples/fake_harness.rs` and the built library, which `cargo test -p
  ai6-account-api-key` builds into `target/<profile>/`; run it, not a single test binary built by hand.
- After renaming or removing a provider library, clean the plugin directory: a Station loads every provider library it
  finds. A Station that loaded this library with `codex` settings, as an earlier build took, refuses them now.
- The Claude Code built-in provider does not list this kind (coqui-acp `c13a92a`): it refuses every call for it with
  `GUATIAO_ERR_BAD_VALUE`, so this provider is the only one that serves it. Its `accounts::catalog()`, `apply` and
  `read_limits` still know the kind, which AI6 uses to apply a token to a Run.
