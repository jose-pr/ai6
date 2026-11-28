# `ai6-secret-system` — API header

Header-file-style reference for the `ai6-secret-system` crate: the `system` secret provider
for AI6, so it can be used without reading its source. It ships inside the package and is
self-contained. Development documentation lives with the source at
<https://github.com/jose-pr/ai6>.

No Cargo features. MSRV: Rust 1.89. Depends on `ai6` (no default features) and `zeroize`, and
on `windows-sys` on Windows. The library is both an `rlib` and the Guatiao `cdylib` a Station
loads. Provider ID `system`, kind `ai6_secret`. `unsafe` is denied except in the Windows
module's calls to Credential Manager.

## API

```rust
pub const PROVIDER_ID: &str = "system";
pub struct SystemSecrets { /* service, store */ }
pub struct SystemConfig { pub service: String, pub program: Option<String>, pub timeout_secs: u64 }
pub trait Store: Send + Sync {
    fn get(&self, service: &str, key: &str) -> Result<Option<Zeroizing<String>>, StoreError>;
    fn put(&self, service: &str, key: &str, value: &str) -> Result<(), StoreError>;
}
pub struct StoreError(pub String);          // names the operation and an OS code, never a value

impl SystemSecrets {
    pub fn new(config: SystemConfig) -> Result<Self, String>;                 // the platform's store
    pub fn with_store(service: &str, store: Arc<dyn Store>) -> Result<Self, String>;
}
impl TryFrom<SystemConfig> for SystemSecrets { /* new; BAD_VALUE on refusal */ }
impl ai6::directorates::q::SecretProvider for SystemSecrets { /* read, fields, store */ }
```

`SystemConfig` (`ToValue`, `FromValue`, `Schema`; unknown keys refused), the instance's
`[secret_provider.<name>]`:

| Key | Default | What |
| --- | --- | --- |
| `service` | `ai6` | Namespace of this instance's entries; must not be empty |
| `program` | `secret-tool` | Linux only: the Secret Service client. Refused on Windows |
| `timeout_secs` | 30 | Linux: seconds a call to the program may take, then it is killed; 0 is refused |

## Behaviour

- A secret is `key`, the entry's name: text with no control character. It has no further
  fields; a field in a request is `GUATIAO_ERR_BAD_VALUE`.
- `read`: the entry's value; an entry that is absent is `GUATIAO_ERR_NOT_FOUND`, one that is
  empty `GUATIAO_ERR_BAD_VALUE`, a store that cannot be reached or refuses `GUATIAO_ERR_INTERNAL`.
  No revision is kept, so a `store` naming `expect` is refused (`GUATIAO_ERR_BAD_VALUE`). `lease`
  and `revoke` are not offered; AI6 reads instead.
- `store`: keeps or replaces the entry. An empty value is refused.
- Windows: a generic credential named `<service>/<key>`, persisted for the local machine, the
  value as UTF-16 little-endian; Credential Manager holds at most 1280 characters of it.
- Linux: `secret-tool lookup service S account K`, and `secret-tool store --label L service S
  account K` with the value on standard input. Exit 1 with nothing on either stream is "no such
  entry"; anything on standard error is a failure (a bus that cannot be reached, a locked
  keyring), never a missing entry. The program's own words are never kept or shown.
- Any other platform: `new` fails. macOS's Keychain is not implemented.

## Gotchas

- Tests must not use the real store without `AI6_TEST_LIVE_SECRETS`; `with_store` takes a fake.
- A key containing a `/` is a different Windows entry than the same text in another service,
  since the target name is `<service>/<key>`.
- After renaming or removing a provider library, clean the plugin directory: a Station loads
  every provider library it finds.
