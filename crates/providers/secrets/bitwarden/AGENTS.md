# `ai6-secret-bitwarden` — API header

Header-file-style reference for the `ai6-secret-bitwarden` crate: the `bitwarden` secret
provider for AI6, so it can be used without reading its source. It ships inside the package and
is self-contained. Development documentation lives with the source at
<https://github.com/jose-pr/ai6>.

No Cargo features. MSRV: Rust 1.89. Depends on `ai6` (no default features), `serde`,
`serde_json`, `url` and `zeroize`. The library is both an `rlib` and the Guatiao `cdylib` a
Station loads. Provider ID `bitwarden`, kind `ai6_secret`. Unsafe code is forbidden. It runs the
Bitwarden CLI, `bw`, which must be installed where the Station runs.

## API

```rust
pub const PROVIDER_ID: &str = "bitwarden";
pub struct Bitwarden { /* runner, server, state */ }
pub struct BitwardenConfig { /* below */ }        // Default: only `program`, `allow_http`, `timeout_secs` set
pub struct BitwardenFields { pub field: Option<String> }

pub trait Runner: Send + Sync { fn run(&self, call: &Call) -> Result<Outcome, RunError>; }
pub struct Call { pub args: Vec<String>, pub env: Vec<(String, Zeroizing<String>)> }  // Debug shows names only
pub struct Outcome { pub ok: bool, pub stdout: Zeroizing<Vec<u8>>, pub stderr: Zeroizing<Vec<u8>> }
pub struct RunError(pub String);

impl Bitwarden {
    pub fn new(config: BitwardenConfig) -> Result<Self, String>;                       // runs the real bw
    pub fn with_runner(config: BitwardenConfig, runner: Arc<dyn Runner>) -> Result<Self, String>;
}
impl TryFrom<BitwardenConfig> for Bitwarden { /* new; BAD_VALUE on refusal */ }
impl ai6::directorates::q::SecretProvider for Bitwarden { /* read, fields */ }
```

`BitwardenConfig` (`ToValue`, `FromValue`, `Schema`; unknown keys refused), the instance's
`[secret_provider.<name>]`. `session`, `password` and `client_secret` are `Secret<String>`
marked sensitive in the schema, so a Station reads each from the secret reference written there.

| Key | Default | What |
| --- | --- | --- |
| `program` | `bw` | The CLI; found on the `PATH` when not a path |
| `server` | none | The vault's address, `https`; the CLI is pointed at it when it is not already, and the build is refused when the CLI is logged in to another server |
| `allow_http` | false | Accept an `http` server. The operator's weakening |
| `data_dir` | none | The CLI's state directory (`BITWARDENCLI_APPDATA_DIR`); its own directory when unset |
| `session` | none | An unlocked vault's key. Set this or `password` |
| `password` | none | The master password, to `bw unlock` with. Set this or `session` |
| `client_id`, `client_secret` | none | An API key, to `bw login --apikey` when the CLI is not logged in; both or neither, with `password` |
| `timeout_secs` | 60 | Seconds a call to `bw` may take, then it is killed; 0 is refused |

A secret names `key` (the item's name or its ID) and `BitwardenFields`:

| Field | Default | What |
| --- | --- | --- |
| `field` | `password` | `password`, `username`, `notes`, `uri` (the first), `totp` (the seed), or `custom:NAME` |

## Behaviour

- Calls (`bw ... --nointeraction`): `status`, `config server URL`, `login --apikey`, `unlock
  --passwordenv BW_PASSWORD --raw`, `get item KEY`. Arguments hold item names, addresses and
  environment variable names only. `BW_SESSION`, `BW_PASSWORD`, `BW_CLIENTID`,
  `BW_CLIENTSECRET` and `BITWARDENCLI_APPDATA_DIR` are set per call; an inherited `BW_SESSION`,
  `BW_PASSWORD`, `BW_CLIENTID` or `BW_CLIENTSECRET` is removed first.
- An unlock's session is kept in memory. A failed `get item` that is neither "not found" nor
  "more than one result" replaces it once and tries again.
- `read` errors: no such item, or the field is empty or absent, is `GUATIAO_ERR_NOT_FOUND`;
  two items of one name is `GUATIAO_ERR_BAD_VALUE` (name it by its ID); a CLI that cannot be
  started, did not answer in time, or refused is `GUATIAO_ERR_INTERNAL`. The CLI's own words are
  read to tell these apart and never shown. Only the item's wanted field is kept; the rest of
  its JSON is parsed into strings that are wiped as they drop.
- `store`, `lease` and `revoke` are not offered. The vault is read as the CLI last synced it:
  run `bw sync` to see a change made elsewhere.

## Gotchas

- Give the provider a `data_dir` of its own when it logs in: `bw login` replaces whoever the CLI
  was logged in as, and a person's own CLI is that state.
- A name shared by two items is refused rather than guessed.
- After renaming or removing a provider library, clean the plugin directory: a Station loads
  every provider library it finds.
