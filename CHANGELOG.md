# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed

- The Station's and the gateway's log lines are `tracing` events, and `ai6 serve` and `universal-exports` print them with a `tracing-subscriber` formatter on standard error: a timestamp, the level, the module and the message, the message text as before without its `ai6: ` or `warning: ` prefix. `RUST_LOG` sets the filter; with none, this workspace's events at `info` and above print, as the lines did before. The provider libraries (`ai6-agent-claude`, `ai6-agent-codex`, and the other loaded plugins) still write to standard error themselves, since a loaded library does not share the host's subscriber.

### Added

- The relay for secret prompts. A Run's prompts have one claimant at a time, kept with everything else of them in the Registry (`secret-prompt/RUN/...`), so any gateway serves any request. `GET /v1/user/runs/RUN/secret-prompts` shows who holds them and, to the claimant only, the waiting prompts; `POST .../claim` takes a device chain (its person must be the signed-in caller, who needs `secret.provide` or `secret.reveal` on the Run's Operation; over another's claim it needs `secret.provide` and is audited `secret.takeover`), `POST .../release` ends it (the claimant, or `access.manage`), and `POST .../REQUEST/answer` takes the claimant device's signature over `ai6-prompt-answer-v1` (Run, request and the SHA-256 of the answer, each length-prefixed), checking the person's actions again for the prompt's kind. `GET /v1/user/secret-prompts` lists Runs an Agent waits on. `ai6ctl run secret-prompts list|claim|release`. The Station's `PromptRelay` posts a prompt and returns the signed answer. New settings: the `station` record's `[secret_prompts]` (`poll` 1, `presence` 60, `longest_wait` 180, `message_bytes` 80 KiB, `pending_per_run` 8) and `message_bytes` in `unex`'s `[secret_prompts]`; a longer `presence` or `longest_wait`, or a larger `message_bytes` or `pending_per_run`, is reported as a weakening.
- Locked keys: `[operation.X] locked = ["clearance", "max_concurrent", "budget.mission_cost_usd", ...]` makes X's value for each listed key a ceiling for every Operation under it. A child may set it tighter, never looser; a looser value (inherited or set, and `inherit = false` is no escape) refuses the whole roster, as a cycle does, naming the key and both Operations. The lockable keys are `clearance`, `max_concurrent`, `private`, `budget.run_tokens`, `budget.mission_tokens`, `budget.mission_cost_usd` and `budget.operation_cost_usd_per_day`; any other key is refused. Nothing is locked unless listed.
- Subtree caps: `[operation.X.subtree] max_concurrent` bounds the Missions running at once in X and every Operation under it, and `cost_usd_per_day` the whole subtree's spend in one UTC day. Both are off unless set and are not inherited. The running count is read from the Registry's leases inside the claim itself (`BriefStore::claim_with_lease_within`, `SubtreeGuard`), so Stations sharing a Registry cannot both take the last place; a brief a cap leaves queued waits with a reason naming the capping Operation and its count. A spent subtree places no new Mission that day and stops a Run that reports usage.
- Outer Office's web page dials an agent added by hand: it proves its key to the agent itself over the pinned `@boriken/coqui-peer-noise` module the build stages beside the app, speaks ACP over an `acp/1` stream of the link, pins the agent's key by PIN pairing and connects only to the pinned key. The page's key is one per signed-in person in the browser, shown on the hand-added card with a **Forget this browser's agent key** action (entries stay; each agent must pair again), and the card says which `--origin` the agent's `pair-accept` must list.
- Pool accounts of a kind an account provider defines. An account names `provider`, `kind` and that kind's `settings`: a Station reports each account provider's kinds with their settings schema, standards, endpoints, notices and sign-in methods (`ProviderEntry::account_kinds`, read from `offers()`), Universal Exports checks a pool record against them (`account-kind:` and `settings-of:kind` formats: an unknown setting is refused naming the provider and the key, and a handler that takes none of the standards a kind provides is refused naming both lists), and Outer Office draws the form. A setting its schema marks `x-sensitive` is a credential and holds `{ secret = "<name>" }`; the harness is given only the credential its slot takes, with the account's settings, and a kind's plan usage is read by its provider with every credential the account holds. `provider` may be left out for the kinds AI6 maps to one provider (`anthropic-api-key`, `openai-api-key`, `anthropic-auth-token`, `litellm`, `openwebui`). An account's `base_url` is its setting, and plain `http` beyond this machine is reported (`pool.<id>.account.<name>.base_url`); a kind's `notices` are logged when a Run starts and shown on the pool board.
- `allow_inline_credentials` on a pool, off by default: a credential written in an account's record (or an inline `{ provider, key }` reference) is refused without it (a reference of any other form is never read for an account), and with it each account holding one is reported (`pool.<id>.account.<name>.inline_credential`, with the pool's own setting) and shown as `<redacted>` wherever the record is shown. Such a value is stored unsealed in the configuration store, backups included.
- The trust chain for secret prompts, on the sealing certificates a Station already holds. A Station makes a P-256 prompt key, `sealing.prompt` (readable by its user alone, tightened at start like its other keys), which `ai6 secret-trust station-keys` prints as `prompt-key` and `certify-station --prompt-key p256:KEY` certifies: the certificate gains an optional `prompt` and the purpose `secret-prompts`, signed over only when present, so every certificate issued before verifies byte for byte as it did. Upgrade every Station before using `--prompt-key`: an earlier Station refuses a certificate that names one. The root may certify the gateway's key for the new purpose `secret-frontends` (`ai6 secret-trust certify --purpose secret-frontends`); `POST /v1/user/secret-prompts/device` (after `GET` for a single-use nonce) then certifies the P-256 key of a device that proves it holds it, for a person who holds `secret.provide` or `secret.reveal` on some Operation, audited `secret.device`. `[unex.secret_prompts]` (new) holds `device_certificate_lifetime` (28800 s; longer is reported as looser, 0 is refused) and `nonce_wait` (60 s). `secret.provide` and `secret.reveal` are new actions on an Operation, seeded on `controller` alone and withheld from an Operation's own roles by the default cap (`NOT_DELEGABLE` grows to seven). New in `ai6::directorates::q::sealing`: `PromptKey`, `PromptPublicKey`, `DeviceChain`, `verify_prompt_station`, `verify_device` and `Certificate::issue_prompt_station`; `StationIdentity` can hold the prompt key; `VaultError::Signing`. `crates/ai6/tests/fixtures/secret_prompt_chain.json` holds the chain's vectors for other implementations.
- The link of a Station to Universal Exports. `[publisher] gateway_link` (`auto` by default, `on`, `off`) lets a Station hold one link to the gateway, proved by a Noise key it enrols over HTTP (`POST /v1/station/link`, as `/v1/station/*` is proved) and the gateway checks against that enrolment, refusing any other key. Runs' registrations, lifecycle events and terminal output go on a `diptel/1` stream, numbered as the HTTP routes number them; controls and terminal input go to the Station as A2A tasks on `a2a/1` in place of the long polls. A Station that cannot hold the link, or loses it, publishes over HTTP and loses nothing; `on` says when it cannot. New: `ai6::wire::link`, `[publisher] link_proof_wait`, `link_heartbeat`, `link_heartbeat_misses`, `[unex.gateway] station_links`, `station_unproven_links`, `station_proof_wait` and `station_recheck`, and `link` in `/internal/publisher`. The Station's `[publisher]` Cargo feature now needs `cabuya`, `coqui-transport-web` and `coqui-a2a`.
- The Station link may be enrolled at one gateway and dialled at another, which several Universal Exports processes serving one site need. The key a Station enrols (`POST /v1/station/link`) is kept in the Registry (`ai6::StationLinkStore`, one `station-links` factor document per Station: the key, the serial of the certificate that proved the enrolment or none for the shared token, a revision, the epoch of the newest link and the time; no new table). A key that changes is audited (`station.link.enrol`, the actor `station:ID serial N` or `shared-token`) before it is written; the same key again writes and audits nothing; the shared token cannot replace what a certificate enrolled (`403`). Each gateway keeps one in-process copy of the enrolments, refreshed every `[unex.gateway] station_recheck` (on SQL by the rows newer than the last read), and every link reads that copy. A link ends within `station_recheck`, on every gateway, when its key is enrolled again, when a newer link of the Station is proved anywhere, when the certificate that enrolled it is revoked, when the shared token that enrolled it is no longer accepted, or when an operator removes the enrolment, and every link ends when the copy is older than the new `[unex.gateway] station_link_staleness`. Still per process: Run registrations, viewer connections and the agent-input queue.
- `ai6ctl stations unlink ID` (`DELETE /v1/user/stations/ID/link`, `config.manage` on the Station, audited as `station.link.remove`) removes a Station's enrolled link key; the Station enrols again by its next request. New settings: `[unex.gateway] station_link_staleness` (3 seconds, at least `station_recheck`; longer is reported as a weakening, 0 is refused), `station_link_heartbeat` (15 seconds) and `station_link_heartbeat_misses` (3), which end a Station link that went quiet.
- A gateway records its link key in the Registry at start and reports a `gateway-link-key` degradation when another host's gateway on the same Registry recorded a different one: replicas behind one origin keep the same `browser_link_identity`, Moneypenny pages `.key` and `agent_link_identity`, each an owner-only copy.
- A Station with `[publisher] gateway_link = "on"` that cannot hold the link reports it in its check-in as a `degraded` entry of kind `gateway-link`, besides standard error and `/internal/publisher`: once a dial has failed, or the link has been down longer than `link_proof_wait` plus `link_heartbeat` times `link_heartbeat_misses`, never at start or while it dials again after one link ended. `auto` still shows it in `/internal/publisher` only.
- `universal-exports` takes every access but its owner's off its own key files at start, as `ai6 serve` does for the Station's: the own-agent link key (`[unex] agent_link_identity`), Liaison's identity (`[unex.liaison] identity`), the browser and Station link key (`[unex] browser_link_identity`) and Moneypenny's pages `.key`. It says `made these private files readable by their owner alone: ...` when it changed any, and reports one it cannot restrict as a warning and a `key-file` degradation while it keeps running. The TLS key (`[unex.tls]`), the secret requester's signing key and what the file secret providers read are left as the operator set them, deliberately. New: `ai6::private_file::{keep_private, Kept}` (`station::private_files::Kept` is the same type) and `universal_exports::KeyFiles`.
- Making a file private no longer follows a link or trusts the path: on Unix the file is opened with `O_NOFOLLOW` and `O_NONBLOCK`, must be a regular file this user owns (another user's file is reported as a weakening and left as it is), and loses its group and other bits on the open file; on Windows the access list is set on a handle opened as the link itself, and a link, a junction or a directory is refused.
- Input typed into a Run reaches only the Station that registered the Run. One queue served every Station, so a Station could take input typed into another's Run, over the link and over `GET /v1/station/inputs/next`. A Station now names itself in the poll (a certified one is its certificate's; one that holds the shared token sends `station=`), and a caller that names none is handed only input of Runs no Station is known to hold.

### Changed

- `AccountKind` keeps the harness's four own kinds (`claude-oauth-token`, `codex-access-token`, `config-dir`, `harness-login`) and gains `Provided`, described by `Account::provided()` (`ProvidedAccount`: provider, kind, settings, the secret of each credential) and built by `Account::from_provider`; `AnthropicApiKey`, `AnthropicAuthToken` and `OpenAiApiKey` are no variants, and `Account::kind_id` spells the kind of either. `AccountLogin::login` is given the account's grant, so a login saved to a home follows the standard the account provides. A pool whose handler is not `claude` or `codex` refuses an account of a kind a provider defines; the Station's key-kind fixtures use the harness's own kinds for mock handlers.
- The address an account sends its credential to is the account's `base_url` setting: `ANTHROPIC_BASE_URL` and `OPENAI_BASE_URL` of a Run's environment are no longer read as an account's endpoint, and a kind whose endpoint has no default and that names none is neither read nor handed over (`no endpoint`). Claude Code is given it as `ANTHROPIC_BASE_URL` and Codex reads it as `openai_base_url` from its Mission home's `config.toml`; an endpoint of the Agent's environment never redirects an account's key, and such an account takes no `env`.
- A Codex Agent's route that holds an OpenAI API key (`OPENAI_API_KEY` or `CODEX_API_KEY`) gets a `CODEX_HOME` of its own holding only that key, with the route's `OPENAI_BASE_URL` as its `openai_base_url`, and is refused when the home cannot be made. Codex reads no key from its environment, so such a route ran on the Station user's own `~/.codex` login and sent its requests to OpenAI.
- Names follow the Rust standards: no `_with` family and no `with_` setter remains. A setter is named for its setting (`ServeConfig::plugin_paths`, `Theater::runner`, `Gateway::roster`), and `with_` is kept only for a constructor that takes one extra resource (`Watchdog::with_config`, `Gateway::with_registry`, `Bitwarden::with_runner`, `SystemSecrets::with_store`, `ContainerTheaters::with_engine`, `SecretLeaseRequest::with_ttl`). A type whose getter has the setting's name takes its settings on a builder, finished by `build()`: `AssistantSettings`, `AssistantNarrowing`, `WatchdogConfig`, `LoadoutCatalog`, `OverlayRecord`, `Vault`, `Trust`, `Signer`, `NewRun`, `SqlOptions`, `StationSettings`, `FileRegistry`, `CablePrincipal`, `CableEndpoint`, `CableRelay`, `PluginPolicy`, `SafeHouseHygiene`, `StationConfig` and `MissionControl` each have `builder(..)` (or `try_builder(..)` where `new` is fallible) and a `<Type>Builder`.
- The `_with` pairs became one entry point each: `Plugins::scan_with` is `PluginPolicy::scan`; `Plugins::handler_with`, `source_with`, `tracker_with` and `theater_provider_with` are `handler_from_settings`, `source_from_settings`, `tracker_from_settings` and `theater_provider_from_settings`; the four `open_with` are `SqlOptions::{open_registry, open_config, open_sql_registry, open_sql_config}`; `web_fetch_gate_with` is `WebFetchGate::new(allow, deny).resolver(r).decide(input)`; `ProjectManifest::digest_with` is `digest_as`, `UnexRecord::running_with` is `to_running` and `programs::starts_with` is `lies_under`.
- Other renames: `Gateway::with_access(config, registry, access)` is `Gateway::with_registry(config, registry).access_providers(access)`, `Gateway::with_liaison` and `with_assistant` are `liaison_config` and `assistant_config`, `LibraryPin::publisher(file, key)` is `signed_by` (`publisher` is its setter), `SecretValue::with_exposed` and `SecretLease::with_secret` are `expose`, `Cable::with_recipient_state` and `with_recipient_taken` are `updated_recipient_state` and `updated_recipient_taken`, and `RunOverlays::with_routing` is `routed_context`.

### Fixed

- Secret prompts' relay, after review: a prompt is shown and answered only when it comes from the Station that holds the Run (its name and a certificate for it); an answer carries the claim's generation (in its record and in the signed message, which now has the generation in it) and the Station delivers it only while the claim is the same one, on the same device, before and after taking it; a gateway or Station that cannot check a certificate (no root, unreadable revocations) answers `503` and ends no claim, and `sealed_revisions` skips and logs a record it cannot parse instead of failing the scan; a newer certificate of a device seen on another Run no longer ends a Station's claim; a claimant's reads are written at most every `[unex.secret_prompts] seen_every` (default 15 s, a pace); every end of a claim is audited (`secret.lapse`, `secret.rights_lost`, `secret.release`) and the person who held it is told why at their next read; pending prompts count only live ones of the claim, and two posts racing for the last place leave one; an answer whose signature does not hold is replaced by the real one; a person with no rights is told the same of a Run that exists or not.
- A Station certificate signed by a pinned root that also carried an issuer certificate raised the serial floor of whatever subject that issuer named, though nobody had verified it: such a certificate is refused, and a host remembers only an issuer its check verified.
- Secret prompts' device trust: a device certificate may not outlive the gateway certificate it names, nor exceed `device_lifetime_max` (new in `sealing.trust`, `ai6 secret-trust pin --device-lifetime-max`; default 28800 s plus the clock skew, a larger value is reported as a weakening, 0 is refused); a device key is revoked for every serial with `ai6 secret-trust revoke --subject device:sha256:HEX --serial 0`, and the gateway certifies a revoked key no more; the device's proof now binds the gateway key and the device key; the floor remembers a certificate's prompt key; `ai6 secret-trust certify` refuses `secret-frontends` for `m` and beside M's purposes; the device routes answer no API key of any kind; a wait too long to add to the clock is refused in `[unex.secret_prompts]` and `[unex.gateway] browser_proof_wait`.
- Device-enrolment nonces (`GET`/`POST /v1/user/secret-prompts/device`) are kept in the Registry as sealed records, so a nonce one gateway gave is taken by another sharing it (HA gateways), several may be outstanding for a person (`[unex.secret_prompts] nonces_per_person`, new, default 8, more is looser, 0 is refused), each is used exactly once across all gateways, and the ones that ended are removed. `POST` now names its nonce (`DeviceRequest::nonce`).
- Device-enrolment nonces: a person is counted by their own nonces only (an ID with a `/` no longer counts against the person before it), the Registry lists them by prefix (new `SealedStore::sealed_names_with_prefix`) instead of reading every sealed value, and a nonce record that cannot be read is removed rather than turning every `GET` into a 503. `ai6 secret-trust revoke --subject device:sha256:HEX` refuses an uppercase identity, and `certify-station` refuses to drop a prompt key the Registry's current certificate names unless `--drop-prompt-key` is passed.

### Removed

- `AccountKindForm` and the closed list of account kinds in the pool form: `kind` is a choice among the harness's own kinds and the kinds the reported account providers offer.
- The readers that took one format only: `Roster::load`, `Theaters::load`, `Covers::load` and `Covers::parse_toml`, `ai6::load_policy`, `ai6::load_access` and `AccessPolicy::from_toml` (a configuration provider reads those records in any format, and tests read a directory through `FileProvider`), and `access_from_toml` (now `access_from_text`, which takes the format). `PinSet::from_toml` is `PinSet::read`, which takes the file's path and reads the format its extension names.
- The comment-keeping edit of a TOML family file when a record is removed on the host (`FileProvider::remove_on_host`): the file is written again in its own format, as every other format already was, so its comments are not kept. The text scanner it rested on was the one place AI6 parsed TOML by hand.
- The schema steps and the code that ran them (`steps.rs`, `ai6_schema_steps` for new databases). The schema files make every column and table; a table that lacks a column its schema file gives it, such as one from before the Session-to-Run rename, is refused naming the table and column, and nothing is moved or altered. A database that has an `ai6_schema_steps` table keeps it, unread.
- `LoadoutCatalog`'s `FromStr`, `CableConfig::parse_toml` and the TOML-only form of `provider_settings::settings_from_text`: `LoadoutCatalog::{parse,from_text}`, `CableConfig::from_text` and `settings_from_text` take the `Format` the text is written in, and `LoadoutCatalog::load` reads the format the file's extension names.
- `ai6 config migrate`, the read-time migration of an Operation's `workspace.base`, `branch`, `isolate`, `checkpoint_remote` and `checkpoint_secs` into `workspace.settings`, and `ConfigSnapshot::migrated` are removed: nothing stored is read in an earlier shape before version 1. A pool that spells Codex's key kind `openai-api-key` is refused as an unknown kind, not as a step to run.

- The read-time rename of a stored Run record's `session_id`, `attempt` and `provider_session_id` keys (`migrate_renamed_fields`): a Run record in the old shape is refused like any other unknown key.

### Added

- `ai6ctl agent dial URL --peer ID` and `ai6ctl agent pair URL`: a person's own agent reached over a proven peer link, as ACP lines on standard input and output, and the PIN pairing that pins its key, on `coqui-acp-bridge`'s relay and pairing. The agent must prove the pinned key (or one of `--trust-store`) before any line reaches standard output; the PIN is read from standard input or a file and is neither written nor printed. It is what the desktop Outer Office starts as a child.
- Outer Office offers the agents a browser provider offers and the hand-added agents whose key is pinned beside Pool and the relays when a conversation starts, and runs the conversation on one: the page opens it (`initialize`, `session/new` with AI6's MCP as an `http` entry under a token for that conversation when the agent takes one), puts her context and the page at the head of the first prompt, draws its answers, shows its tool requests as the relay's permission cards (decided by the mode, with the time left), and sets its model and thought level. The strip, the mode chooser and the lost-link bar are the relay's, and say the connection ends with the tab; the conversation token is withdrawn when the conversation ends or the page closes. The desktop app dials hand-added agents through a child `ai6ctl agent dial` (found in `AI6CTL`, beside the app, or on `PATH`) with its identity and paired keys in `outer-office/agent-links` under the local application data; the web page still cannot dial.
- `ai6 --pins PATH` and the default `plugins` file of the configuration directory take any format (`cfg`, `toml`, `json`, `yaml`, `yml`) by the extension, `ai6 plugins pin -o toml|json|yaml` prints the entries in the format asked, and a Station that starts a runner on its own host hands it `plugins.json`.
- `ai6ctl access rules export` writes the rule list in the format `-o` names, else the one the file's extension names, and `access rules import` reads any of `cfg`, `toml`, `json`, `yaml` and `yml`; `ai6ctl` no longer depends on the `toml` crate.
- Live reports: `publish_page` with `kind: "live"` takes `surface`, an A2UI v1.0 surface of the `show` catalog whose `@path` bindings (and template paths and `formatString` expressions) read the page's declared `feeds` at `/feeds/NAME`. Outer Office opens one natively with the shared A2UI renderer and writes each feed's answer into the surface's data model every `[assistant.pages] live_refresh` seconds (new, 30), with no script and no model turn. Each feed is read by the same code as a dashboard's, as the viewer, so a viewer who may not read what a feed reads gets that read's refusal and none of its data. New routes: `GET /v1/user/pages/{id}/surface`, `GET /v1/user/pages/{id}/feeds/{name}` and `POST /v1/user/pages/{id}/feeds/allow`. A browser is told a live report opens in Outer Office and is served none of it, and it has no public link. `ai6::wire::assistant_events::PageKind` gains `Live`.
- A Report's text, a charge's turn and a Mission's final report may carry an A2UI v1.0 view as a fenced `a2ui` block in AI6's catalog (`dev.coqui.ai6/views/1.0`), which Outer Office draws where the block is written, beside the words around it, in the Report page, the attached chat of a charge's Run and the Mission's outcome and verification panel. The text stays the record and no field is added, so a record without a block is stored and served as before. `POST /v1/reports` refuses a block `show` would refuse with `400` and the reason; the app checks again before drawing, and a block that is not JSON, is outside the catalog or calls a function is dropped with a notice and the words stay (`docs/reports.md`, `docs/charges.md`).
- Outer Office finds the agents a browser provider offers through `document.acp` (**Ask for my agents** on a click; no product is named), speaks ACP to one itself (`initialize`, `session/new` with AI6's MCP as one `http` entry only when the agent says `mcpCapabilities.http`, otherwise offered with that reason), and lets a person add an agent by hand over a peer link whose key must be pinned or paired before it connects. `[oo.agents] origins` (default none) lists the origins the web page may dial, `unverified` (default off) allows an agent that cannot prove who it is, and both are reported as loosened. The page says a provider's connection ends with the tab and names WebMCP when the browser has it. Finding agents on a network (DNS-SD) is not in this build.
- `POST /v1/user/assistant/mcp-tokens` gives an agent the person's page speaks to a token for one of the person's conversations (`{id, token, expires_at, url}`; another's conversation is `404`), never the sign-in bearer; it lasts `[assistant.own_agent] page_token_ttl` (300 s), a conversation holds `page_tokens` (4), `DELETE /v1/user/assistant/mcp-tokens/{id}` withdraws one, and both are audited. Under it the agent is an own agent: tools limited to the person's rights, changes only proposals.
- Outer Office: a new Moneypenny conversation can be started on Pool or on a connected own agent, whose conversation shows a permission-mode chooser (Manual, Plan, Auto, Full access), the agent's model and effort pickers, a non-dismissible warning strip above the composer, Allow once and Refuse cards with the time left, a "Proposed by your agent, outside AI6" line on its proposals, and, when the link is lost, a disabled composer with Reconnect instructions, Download and New conversation from this one.
- The gateway says what Outer Office used to infer for a conversation on a person's own agent: a permission request's card carries `expires_at` (Unix seconds, the deadline the gateway enforces, `[assistant.own_agent] permission_timeout` after the request), and `ready` carries `link` (`connected` or `lost`, `ai6::wire::assistant_events::LinkStatus`), which a `link` frame updates when the link drops or returns. Outer Office counts the card down from `expires_at` (a card with none shows no time left) and disables the composer from `link`, not from the last entry. A Pool conversation's frames carry neither.
- Moneypenny's Claude Code harness starts with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` (unless the Agent's environment names it), so on a loopback-only network it dials nothing but the model and her MCP endpoint; `docs/assistant.md` lists what still leaves each harness, measured on Linux with Claude Code 2.1.335 and Codex 0.173.0.

- A pin record (`[[library]]` of `plugins.toml`) takes `reach`, the provider kinds a script library's code may see and call through its host. It is empty by default, so a JavaScript library reaches no other provider (a secret provider least of all); only the owner's pin widens it, never the library's manifest. JavaScript libraries of different reach are served by one copy of the source file each. Python is not a boundary: guatiao's Python source runs one interpreter per process, so every Python library is served at the union of the Python libraries' reaches, and a Station that serves libraries of different reach reports each library the union widens and the kinds it adds as a weakening. Reach covers only what a library looks up through its host: objects AI6 passes it as arguments, and calls into a provider it can see that has a wider reach, are outside it. `ai6 plugins pin --import` and the gateway's approval of a library show a record's reach, so narrowing it is a change, and a pin that reaches any other provider is reported as a weakening.
- A Station lists `account_provider` libraries among its providers (`Plugins::account_providers`, `account_provider`) and, when it loads `api_key_accounts`, reads an Anthropic key's or bearer token's rate limits through it instead of in the process.
- A Claude Code or Codex Run that continues an earlier one starts from the Mission's Run ledger through its handler: the handler writes the harness's own transcript from it and resumes it, with a note of what did not carry, instead of the quoted replay. `AgentStart` carries the ledger (`StartLedger`); the `acp` handler replays it, Antigravity refuses it. With `[ledger] compact_first` (on) a Run seeded with only part of the history is asked to compact as its first turn before it takes its brief. An Operation's charge's standing Run is recorded in a ledger of its own (its secrets replaced) and a fresh one is given it; a Station's or M's charge keeps none. Only a Run beside its harness in a home that may take a transcript is seeded that way: a Codex Run in remote-hands mode, one in a `config-dir` account its Mission's earlier Runs did not use, and one on a remote Theater get the quoted replay, and a Codex Run in remote-hands mode is not resumed either. The ledger records a tool call by its title, not its input or output. `[ledger] bytes_per_token` (4) sizes the history for a compaction, which `[harness] compaction = "fresh"` turns off; one that fails leaves the Run told to compact itself.
- Moneypenny conversations can run over a person's confirmed own-agent link (`runner: {"kind": "own_agent", "link_id"}`), speaking ACP with her MCP tools, model and effort options, manual/plan/auto/full-access permission modes, cancellation, resume/load reconnect recovery, mandatory `moneypenny.own_agent.mcp` tool auditing, and `GET /v1/user/assistant/conversations/{id}/transcript` Markdown downloads.
  A link carries one conversation at a time; the agent's "allow once" option is the only one a click or a mode sends (its "allow always" only when nothing else allows, said so on the card), and plan mode allows `read`, `search` and `think` only; its tool token lasts `[assistant.own_agent] token_ttl` and is new for each connection; what it files or publishes through that token waits as a proposal; and `[assistant.own_agent]` gains `pending_permissions`, `log_rows_per_minute`, `token_ttl` and `card_input_bytes`.
- A conversation on an agent link lets go of it when its last socket closes and after `[assistant.own_agent] idle_release` (600 s) with no turn, and its next message opens the session again. A stricter mode falls back only to an agent mode at least as strict (the app shows the agent's own mode otherwise), the per-minute log cap counts only what the agent caused, the cap on waiting permission cards holds under a burst, the draft of a page whose proposal is cancelled, expires or is dropped is discarded, and a transcript reads no more of the Registry's log than the conversation keeps.
- Moneypenny's MCP endpoint offers `cable_discover`, `cable_read` and `propose_cable` on a conversation running over a person's own agent, which no Station serves Cables to; a pool conversation does not list them. They use the Registry's relay as `moneypenny for <person>`, ask the person's `cable.send` or `cable.read` grants at every call, and a send is a proposal sent only when the person confirms and still holds `cable.send`.

- A Station replaces its `identity.pem` before it ends without becoming a new Station: within `[peers] rotate_margin` (30 days) of the end it makes a successor, announces it to the Stations that accepted it over `ai6-station/1` (either side of a connection may announce), has each promote it by a handshake that proves its key, and switches once they all have it; a peer's old certificate is refused after `[peers] retire_after` (7 days; longer is a weakening). `[peers] rotate_check` and `require_approval` complete the settings, and the trust store's rotation events and the Station's own are audited as `station.peer.successor.announced`, `station.peer.successor.promoted`, `station.identity.successor.made` and `station.identity.switched`. `ai6 peer join` and `ai6 peer ping` remember where a peer answers (`peers/addresses.json`) so the Station can dial it; `ai6::station::pairing::visit` and `PeerService::rotate_once` are the new calls. `PeerService::store` returns the store by value. A switch keeps secret sealing working: before it, the old identity signs a link to the new one (`identity.succession.json`) and the sealing key is re-published signed by the new identity with those links (`StationSealingKey::succession`), and a pin on an earlier fingerprint accepts a key signed by an identity reached through unbroken links and refuses any other. `[peers] switch_without_peers` (off, a weakening) lets a switch go ahead while a peer with no known address has not been handed the successor.

### Changed

- An API key is its vendor's account: `anthropic-api-key` is kept by `coqui-acp-anthropic`'s `anthropic_accounts` and `openai-api-key` by `coqui-acp-openai`'s `openai_accounts`, both linked into the Station, and Claude Code and Codex take them as accounts of `anthropic-api` and `openai-api`. The Station reads an `anthropic-api-key` account's rate limits through its vendor's provider, which also lists the key's models from `GET /v1/models` with no Claude Code process. `ai6-account-api-key` (`api_key_accounts`) keeps only `anthropic-auth-token`, a gateway's bearer token; its `codex` settings and `command_timeout_ms` are gone, and an instance that sets them is refused. coqui-acp is at 07f9e09.
- The OpenAI API key kind is `openai-api-key` again, the id its provider gives it (`AccountKind::OpenAiApiKey`, no longer `CodexApiKey`). A pool that spells it `codex-api-key` is refused, and the message names `openai-api-key`; no alias is read.
- Outer Office reads `ai6.cfg` through one reader, `lib/settings/config_format.dart`, held to what the Rust reader makes of a list of documents (`test/fixtures/config_format_vectors.json`, written by a test of `ai6::bootstrap::format` that fails when the file is stale). It now refuses what the Rust one does, an empty JSON document, a repeated key in JSON and a number that is not finite, and reads a YAML plain scalar as that one does: `yes`, `n` and `off` are booleans, `1_000` and `0b11` are integers, and `<<` merges a table.
- Outer Office shows a record as `cfg` (TOML unless its first line names another format), TOML, JSON or YAML, in the **As configuration** view of a record and in the review of a change. Compartments, the roster settings and Moneypenny's settings are filed under their own tables there.
- The messages and docs that named `agents.toml`, `operations.toml`, `theaters.toml`, `plugins.toml` or `cables.toml` where any format works name the family's file instead (an Operation's own `.ai6/agents` file refused for roles, fragments or `[assistant]`; a review refused for an Operation's own `agents` file; the help of `ai6 theater` and `ai6 assistant`).
- The Station's Cable tools (`discover_agents`, `send_cable`, `reply_to_cable`, `propose_mission`, the Report tools and `kb_*`), the outbox payloads it writes and reads, the Registry's Cable quota file and Mission tombstones, an overlay manifest's `requires`, `routing`, `env_files`, harness hints and runtime pins, and the comparison of settings against their defaults read and write typed values; what they answer, write and send is unchanged (fixed-text tests record it). `OutboxEntry.payload` stays the request as its writer shaped it, because Universal Exports writes it too.
- `ai6ctl` sends and reads the Mission, Agent, green ink, held brief, issue, Sleeper, quarantine, charge, page and trial commands through the types in `ai6::wire`, which Universal Exports serves too. The Sleeper verbs `authorize`, `revoke`, `disable` and `enable` and `held-briefs release` send no body (they sent `{}`), `trials register` sends the suite's `seconds` ceiling as the gateway defaults it, `issues link --relation` is checked before anything is sent, and a trial file with a field the suite does not have is refused by the command. `ai6ctl reports source` prints the counted, confirmed and rated numbers it printed empty, `reports file` sends the filing as `ai6::wire::reports::FileReport`, and `POST /v1/reports` refuses a body with an unknown field or no scope with 422 as the other typed bodies do (it answered 400).
- The access policy's `[limits] ancestors` is read as a whole number that fits a `u32` or `"none"` when the policy is read: a value of any other kind (a word, a negative or fractional number, a list, a boolean, a number past `u32`) is refused then, not when the policy is compiled. A `null` still means the field is absent. `AncestorLimit` is the field's type.
- `RecordForm.schema` is a guatiao `SchemaDoc` and `RecordForm.form` a `SerdeValue`; the JSON the gateway serves and `record_forms.json` are unchanged.
- Moneypenny builds the page routes a write tool opens, and the links of its charges, sleepers and unassessed-report lists, from typed route fields; `ai6ctl`'s settle, withdraw, rework, say and quarantine-lift requests send `ai6::wire::notes` bodies, the types the gateway reads. The routes and the requests are unchanged.
- The Codex handler reads the app-server members it uses into a typed message, asks the app server for its models and threads and for a compaction with typed requests, and starts a thread from a typed policy; what it reads and sends is unchanged. A terminal's echo of a written line is recognised by its text, not by the JSON it parses to.
- The Claude Code handler reads the stream-json members it uses into a typed line, and writes its `--settings`, `--mcp-config` and `initialize` request from typed documents with the keys, values and order it always wrote. A settings document that already has a `--settings` and is not one it can carry whole (a key it writes in another shape) is refused instead of added to. A terminal's echo of a written line is recognised by its text, not by the JSON it parses to.
- The configuration provider's records are `StoredRecord`, guatiao's value with its keys in the order they were written, not `serde_json::Value`: `ConfigProvider::put`, `put_if`, `put_all` and `check_all` take them, `ConfigDefinitions::records` holds them, `parse_document`, `document_records`, `document_tables` and `record_weakenings` take and give them, and `AccessPolicy::from_record`/`to_record`, `OperationAccess::from_record`/`to_record` and `CompartmentSettings::from_record` replace the JSON forms. A provider's configuration (`ProviderConfig`) is guatiao's object (`ChosenSettings`), and the credential masking of a `unex` record walks it as that value. What is stored, the text a family's digest hashes and the gateway's wire are the same.
- Moneypenny's remaining proposal tools derive their input schemas from typed arguments and name malformed members. Open request bodies keep their fields for the gateway to validate.
- Moneypenny's `show` and `ui_catalog` tools derive their input schemas from typed arguments. A malformed `show` argument names the affected member.
- Moneypenny's `navigate` tool derives its input schema from typed arguments and names malformed route or label arguments.

- The `[providers.<id>]` tables of the `station` record and of a runner's settings, an Agent's and a route's `handler_settings`, an Operation's `workspace.settings` and the Theater a Theater provider made (`MadeTheater.settings`) are guatiao's value (`ChosenSettings`), not a JSON map, with the same files and API bodies as before. A `[providers.<id>]` that is not a table is refused when the `station` record is read, not at its validation, and a number a value cannot hold in one is refused there too, not at start. `Plugins::with_provider_configs` takes `ChosenSettings`, `Plugins::handler_with` takes an Agent's `ChosenSettings`, and `plugins::provider_configs` and `provider_settings::{settings_value, settings_of}` are gone; `check_agent_settings` takes the keys.
- A provider's settings in a Theater's transport or template, a Source instance and the Theater, Source and secret provider forms are guatiao's value (`ChosenSettings`), not a JSON map, with the same files and API bodies as before. A Theater whose `ssh` transport settings do not read into the transport's own settings type is refused when its record is read, naming the member, instead of when a Run needs the Theater; a provider's settings that are not a table are refused with "a table of settings".
- Green ink forms and answers use `ApprovalForm` and `ApprovalAnswers` across the Station, Registry, Universal Exports and `ai6ctl`. Stored records and API responses keep their existing JSON. A stored approval with a form that is a number, string or array is now refused when read.
- Moneypenny's page tools derive their MCP schemas from typed arguments. Dashboard feeds validate their fixed arguments with the selected read tool.

- Moneypenny's Report tools use the same typed arguments for the MCP listing and dispatch, including Report revisions, search topics and compartments.

- Moneypenny's first group of read tools derives its MCP input schemas and checks calls against the same argument types. Invalid arguments name the member that failed.
- Moneypenny's remaining read tools and her `propose_*` tools for access, accounts, charges, class authorisations, held briefs, issues, Missions, the roster, Station settings and shared files derive their MCP input schemas from typed arguments and read calls with them. Invalid arguments name the member that failed; the listing is unchanged.

- The shared crates move to new revisions: Guatiao `8f0941ad`, `coqui-acp` `6f5ae541`, `agentic-host` `0ee4a448`, Bohío `f3a5ab31`, `coqui-access` `e22320f2` and `coqui-aos` `e922bbc4`. A Claude account's models are the account's own list from Anthropic, and Codex refuses to resume a thread with a host-given environment it does not report, which a Run's start reports as a refusal. The remote-hands MCP server lists and answers its tools through `coqui-acp-api`'s typed MCP structs.
- The shared crates move on: Guatiao `b672601a`, `coqui-acp` `4ff8e293`, `agentic-host` `6127d737`, Bohío `af1684c1`, `coqui-access` `eaf88e4f` and `coqui-aos` `7d0eff90`. AI6 leaves `resume_unconfirmed_environment` off, so Codex still refuses to resume a thread into a host-given environment it does not report.
- The shared crates move onto one `coqui-transport` and `cabuya` chain: `coqui-transport` `d56563aa`, `cabuya` `cda14761`, `coqui-transport-web` `efe8eb2d`, `coqui-acp` `678bc8fa`, `agentic-peer` and `coqui-acp-bridge` `cbbb4fa9`, `coqui-a2a` `fcbc9bf1`, `agentic-host` `c4353a41` and Bohío `b9046f47`. The link transports wake their reader and keep their heartbeat.
- MCP and JSON-RPC are typed on the wire AI6 writes and reads: Moneypenny's MCP endpoint, the Station's listing of a configured MCP server's tools, the green-ink gate's client and the runner's authentication use `coqui-acp-api`'s envelope and tool types, with the same messages as before. A Moneypenny tool that takes no arguments (`ui_catalog`, `pages`) now refuses one it was given, naming it, and any tool refuses arguments that are not an object; a request's parameters of the wrong type are refused naming the member; a response from the client is taken without an answer. A server's tool listing now has to be what MCP defines (a tool without `inputSchema` is an error naming it), and `mcp_tools_bytes` counts each tool as it is listed back.
- `StartLedger` (a Run's ledger seed on `AgentStart`) carries a `coqui-acp-history` `Document`, not the history's header and lines as text; `StartLedger::from_text` reads one from the history file format.
- Reports, memories and guides are typed end to end: the Report view, the knowledge view, a guide's front matter, a Report's Markdown document front matter, the gateway's documents and the report import replies are structs with the same JSON as before. A Report or guide document whose front matter holds a field of the wrong type, or a field a Report does not take, is now refused with a message instead of read as it stood.
- Station check-ins use typed fields across the Registry and gateway. Existing check-ins
  retain unknown peer fields, and an unreadable field leaves the other fields visible.

- Browser links have a budget of their own before they prove a paired key (`browser_unproven_links`, `browser_unproven_per_address`), one deadline for the whole proof (`browser_proof_wait`) and a limit per sign-in (`browser_links_per_sign_in`); proven links count against `browser_links` alone. The app uses the plain routes whenever the link cannot be opened. Pairing a key moved to `POST /v1/auth/link-keys`, needs the session cookie of a cookie sign-in, and is audited; a sign-in past `browser_keys_per_sign_in` drops its oldest key, audited, rather than refusing. The link's message size is the largest any protocol needs (`browser_message_bytes` is gone). A Station keeps at most `replay_events_per_run` and `replay_bytes_per_run` of one Run's events for replay. `docs/configuration.md` states the WebTransport risk.
- Browsers with X25519 share one Noise link to Universal Exports for Run terminals,
  Run attachments, and Moneypenny. The link normally runs over WebSocket, with
  WebTransport available by deployment opt-in. The browser's paired key ends with
  its sign-in, and browsers without X25519 continue to use the plain routes.
  Stations replay recent acknowledged output after a gateway restart, and the
  terminal resumes from its last displayed sequence.

- Moneypenny's `show` views use A2UI v1.0 (`messages` against catalog `dev.coqui.ai6/views/1.0`, `unevaluatedProperties: false`, `@`-prefixed wire keys, and no `createSurface.theme`), replacing the custom version 1 block schema with no shim. Universal Exports validates views with Draft 2020-12 JSON Schema (`jsonschema`) and an in-memory retriever that refuses external URIs, serves the full catalog through the read-only `ui_catalog` MCP tool, and enforces `ViewLimits`, SVG allow-listing, app-only routes, `propose_*` tool checks, and `guatiao_intake` schema checks for `Ai6Form`. Outer Office renders views natively through `a2ui_flutter`'s `A2uiSurface` and AI6's custom `CatalogImplementation` under `material_ui` (never `basic_catalog.dart`), with pure `rendererOnly` helper functions and `OoFormView` for `Ai6Form`.

- What a Station sends Universal Exports is declared once, in `ai6_diptel::station`, and the Station and the gateway use the same type: the plain-data keys of the check-in (`CheckIn`, with `PublishedSource`), a Run's registration answer (`RunRegistered`), lifecycle reports (`LifecycleReport`) and control reports (`ControlReport`); a Run's registration (`RunRegistration`, with the Mission's `LaunchManifest`) is `ai6::wire`'s. Each derives guatiao's value and schema, and the JSON is what older peers already read. The gateway's board, Mission and Station shapes moved to `ai6::wire` and carry their schema; `LaunchManifest.mode` is an `ExecutionMode` and its `station_id` is always present.
- Outer Office's models of the board, Mission and Station routes are generated from those schemas (`clients/outer-office/lib/wire/*.g.dart`) by `cargo run -p ai6 --features cli --example settings_reference`, and its `--check` fails when one differs; `--models` takes only them.
- Outer Office reads nested Mission and Station board data through the generated models, and `ai6ctl` reads the same Rust response types that Universal Exports serves. The Station and gateway also share the typed check-in fields for catalogs, queue entries, model reports (`ai6::wire::ModelFound`) and status reports, with the existing JSON keys and values.
- How a Mission's brief ended (`MissionOutcome`, a tagged enum by `state`), what a brief carries (`BriefData`: its Source, follow-up, Sleeper, review policy, exposure, deliverables, retakes and trial marker), and whom a claim is for (`LeaseMeta`) are typed in the Registry, the Station and the gateway, not maps of JSON values. The stored rows, the Mission product another Operation reads and the file and SQL formats keep their keys and values, byte for byte; keys of a brief dropped in by hand that AI6 does not read are kept in `BriefData::extras`. A stored outcome whose `state` is unknown, or whose keys have the wrong shape, and a stored brief whose data names a key with the wrong shape are now refused as invalid data, where they were read as having no outcome or no data. A brief's `session_ids` outcome key (before `run_ids`) is no longer read when backfilling Reports. `Reentry::Queued` and `Reentry::Unchanged` carry their brief boxed, `BriefStore::finish` and `refile_lost` take a `&MissionOutcome`, `claim_with_lease` and `hand_over` take a `LeaseMeta`, and `mission_status` and `mission_product` return `MissionStatus` and `MissionProduct`. The `Brief.data` key constants `BRIEF_REVIEW_KEY`, `BRIEF_DELIVERABLES_KEY`, `BRIEF_EXPOSURE_KEY`, `PANEL_DATA_KEY` and `REVIEW_DATA_KEY` are removed: the keys are the fields of `BriefData`.
- Outer Office draws Agent role, access role, rule and account dialogs from the gateway's record
  schemas.

- Station snapshots read Cable settings, library pins, access policies, loadouts, and TLS policies from the same record values across JSON, YAML, and TOML. Access and loadout byte limits count the compact JSON representation of the assembled records.

- An Operation's `sources` are typed records (`SourceInstance`): a document in TOML, YAML, JSON or `.cfg` gives the same Sources, a Source with a wrong Station key (`interval_secs = 0`, an unknown `reopen`) is refused with the Operation instead of when it is first polled, and Operations are layered over their ancestors as Guatiao values, not JSON. A YAML source may leave a setting null.
- A Source provider reports, through `Source::facts` (`SourceFacts`), its web page, intake labels, hosts and credential variables, so the Station names no tracker: `source_pages` and `is_ready_label` take what the providers say. A GitLab instance now counts its intake label (`ai6:ready`) as one an Agent never sets. The variables withheld from a Run and masked are those of the Source instances configured in the roster, as their providers report them, no longer a fixed list of GitHub, GitLab and Jira names.
- A Station publishes each served Operation's Source instances' web page, project and intake labels in its check-in (`source_facts`, `PublishedSource`), read from the Source providers it loads and never carrying a credential name or value. The gateway, which loads no Source provider, reads them back (`published_source_facts`, wired through `Gateway::with_source_facts` in `universal-exports`), so `green-ink/sources`, document links and intake labels name each instance again: from the newest check-in of a Station that serves the Operation, or, for an instance no check-in names, from its own `labels` setting. `SourceFactsFn` now takes the Operation ID, the instance name, the provider ID and the settings, and answers `None` when it knows nothing.
- A Station's check-in is one declaration (`StationInfo`) for the publisher and for placement. Theaters are read from one value reader whatever the file's format. A settings file's hook and MCP commands are read from YAML and from a skill's front matter with the same reader as JSON and TOML; the body of a skill is no longer scanned.

- Outer Office web users can edit their app settings under Account → Preferences and apply them by reloading. The settings follow their account, and quick theme and wallpaper choices on a shared browser are scoped to the signed-in person.
- Stations and Universal Exports log configured choices at information level and warn when a setting cannot be applied or a Theater probe finds an ambient credential. A plugin loaded despite a mismatched pin still produces a warning.
- A Mission's timeline now explains why automatic placement chose remote hands or why a detached Run started without Cables under the Theater's optional policy.
- Outer Office shows configured values beside their defaults, risk status as badges, and fallbacks as warnings in Station settings and Theaters. Moneypenny's conversation shows its effective exposure, and her roster view keeps the current differences visible across edits.

- Outer Office's Ctrl+K command palette finds available pages, settings and loaded records. Type `>` for actions such as starting a Mission, previewing placement or switching themes.

- Outer Office groups its rail into Work, Operations and people, Quartermaster, Machines and Administration. Configuration records live with their entities or under System settings. Existing Roster links open the corresponding destination.

- Moneypenny previews library approvals as the person and shows the proposed changes and any weakenings. One Confirm applies the approval if the reported library and the Station's plugin record still match the preview.

- Station pairing options (`invitation`, `device`, `pin`, `pin_ttl`, `device_ttl`, `pin_attempts`, `max_connections` and `handshake_timeout`) moved from bootstrap `[station.peers]` in `ai6.cfg` into the `station` record's `[peers]` table, edited live through Universal Exports with weakening confirmation (`station` in `TRUST_ROOT`) and reported at start, on change and at check-in (`peers_weakened`); `pin_ttl` and `device_ttl` take seconds or `"none"`/`null` instead of `0`. Only `[station.peers] listen` stays a bootstrap key. `handshake_timeout` takes effect on the next connection; changing pairing modes, lifetimes, `pin_attempts` or `max_connections` restarts the Station's peer listener loop itself without restarting `ai6 serve`.

### Fixed

- The own-agent link key and the page key of Universal Exports are written readable by their owner alone on Windows too, through `ai6::private_file`, which gains `open_link_key` (the `link-key` feature).
- The Station's `api-token` (and a field runner's `token`) is written, and rotated, with no access but its owner's on Windows too, and `ai6 serve` tightens an existing one at start with the other private files.
- `ai6 config public` keeps `[oo.agents] origins`, a list of origins, so a web page needs no hand-written copy of it; an entry that could carry a credential keeps the whole list out.
- The Station's private keys and tokens are readable by their owner alone on Windows as they already were on Unix. `identity.pem` (the certificate and private key), `identity.next.pem`, the Station-gateway link key (`gateway-link-identity`), the gateway's own link keys, the publisher signing key, the token files `ai6ctl keys create --output` and `ai6ctl login --output` write, and the harness login files (and the `.login.json` beside a login home) were made with the access list of their directory, which on a Windows host can name a group such as the one Codex's sandbox runs as. They are now made with an access list of their own that allows the current user only, and with mode `0600` given at creation on Unix; a rename keeps it, since the file renamed is made private first. At start a Station takes every access but its owner's off a private file in its state and identity directories that has more (an earlier release's file, a restored backup), says once which files, and reports a file it could not tighten as a weakening at check-in under `secrets_weakened`. New: `ai6::private_file` (`create_new`, `replace`, `open_or_create`, `restrict`, `is_owner_only`, `tighten`), `ai6::station::private_files` and `StationConfig::with_key_file_weakenings`. The own-agent link key of Moneypenny is not yet among them.
- Editing a pool record that sets what Moneypenny's runs on its accounts reach (`assistant_network`, `assistant_allowed_hosts`) answers the weakening it adds in `weakened`, and the `roster.update` audit row names it beside the person who made the edit.
- A key that proves itself on the own-agent link and presents no code now has `[assistant.own_agent] code_timeout` (5 s, counted from its proof) instead of the whole `hello_timeout`, and is counted as a refusal from its address like a refused code, so a client can no longer hold the places for keys without a link for free. IPv6 addresses are counted by their /48 for the per-address limits of the link, and the default of `unlinked` (connections not yet linked, in all) is 64 instead of 8, well above the 2 allowed from one address.
- A page token stops working when its person loses `assistant.own_agent`: each call made with one asks the action again and is refused with `401` without it, as a link's connection is closed.
- A pending agent link that waited past `[registry.limits.agent_links] pending_ttl` can no longer be confirmed: `POST /v1/user/assistant/agent-links/{id}/confirm` answers `409` for it, and both Registries leave it pending (the next bind removes it).
- A page token no longer lets an agent publish or delete a page by itself: `publish_page` waits as a draft for the person's Confirm and `unpublish_page` proposes the deletion, as for a link token (the gate was `link:` only and now covers `page:` through `serves_own_agent`).
- `[oo.agents] ai6ctl_from_path` (default false): the Outer Office desktop app finds `ai6ctl` only in the file `AI6CTL` names or beside the app, and looks on `PATH` only when this is on, which Outer Office lists among "Loosened by your deployment". The folder holding the app's agent keys is made private with `/bin/chmod`, and a failure to do so is reported instead of ignored.

- Outer Office on the web finds `document.acp` only by the `acp:ready` event the registry announces, as its comment says, and no longer takes whatever sits on the `document.acp` property, which a page's markup can shadow.

- Outer Office keeps a remembered ACP session by signed-in person and conversation, and the agents added by hand by signed-in person, and clears both when the person signs out: a second person on the same profile no longer resumes the first one's session or sees their agents. The tables older builds kept for everyone are never read, and are dropped at sign-out.

- Outer Office carries the gateway's permission rules to a conversation on a provider's or a hand-added agent: an agent that offers no "allow once" gets a card that says "Allow permanently" with the note that it is permanent in the agent, and Auto and Full access say so in the conversation when they take it; only the open session's requests are answered, and only while a prompt is in flight; the mode chosen goes to the agent with `session/set_mode`, never as a laxer one; and the strip says the modes rely on the agent asking.

- A Run that replaces another on the same Station (a route at its limit moved to another handler or account kind, a retry the Station started itself) starts from the Mission's Run ledger like one that replaces a Run another Station kept: it was given only the short note that it continues an earlier Run. The Station also writes the Mission's pending ledger lines before it reads the ledger, which the next Run could otherwise read without the earlier Run's prompt when the scheduler started it before the replaced Run's event pump had closed.
- A Station on Linux or macOS opens its PostgreSQL connection whatever its `headquarters_lease`: the TCP keepalive time and probe interval, a fraction of the lease, were cut to whole seconds and a lease under 60 s made one of them 0, which the operating system refuses (`Invalid argument (os error 22)`), so the Station never reached its Registry. Both are now whole seconds of one at least.
- The field runner reports invalid handler settings when a launch supplies a non-object
  configuration. A null or omitted configuration still selects the provider defaults.
- The ACP facade and field runner return invalid-parameters errors for malformed prompt
  bodies, such as a string in place of the list of content blocks.

- A gateway token (`anthropic-auth-token`) account's rate limits are read from the address its Runs send requests to (`ANTHROPIC_BASE_URL`, or the account's `base_url`), never from Anthropic's own; a token that names no address is not read and says `no endpoint`. A Codex key is read from its `openai_base_url` the same way.
- A script library may not declare `account_provider` (the kind is handed an account's credential): it is refused under every profile that checks, with the reason; only a native library serves it.
- A source that cannot be scoped to its libraries' reach fails the whole script serve instead of opening them with every provider in reach, and a copy of a source file made for another reach is written read-only into the verified directory, named by its digest and the reach, so two source files of one name no longer share it.
- The layout components of a Moneypenny view are bounded by `[assistant.views] layouts` (48), which Outer Office checks too, in place of a count of three times the blocks; the retriever serving the A2UI schemas reads their URIs from their `$id`s, and the `ui_catalog` description lists the components of the catalog it serves.
- A refusal of `show` repeats at most `[assistant.gateway] result_chars` characters of what Moneypenny sent (a schema error, an identifier, a text), and says so when it cuts.
- `show` no longer says "Shown" for views Outer Office refuses: a data-model update inside a list, one that makes the root something other than an object, an update path with a bad `~` escape, JSON nested deeper than 50, a schedule or graph `link` that is a function call, and an identifier with a C1 control character or past `identifier_bytes` (new `[assistant.views]` limit, 256, sent to the app, which used 256 and C0 controls only) are refused with the reason. The renderer's `regex` pattern analysis is not repeated in the gateway.
- Moneypenny's views are held as types after the JSON Schema check, not as JSON the checks look into: components, dynamic values (a literal, a `@path` or a `@call`), messages and data-model updates. The wire format is unchanged. A value read from the data model that is not what its field takes is refused, as the app refuses it.
- A Moneypenny view's form can no longer be one the person was not shown: a component no path from the root reaches is refused (as Outer Office refuses it), a component with two parents is refused, a definition that a later message replaces is dropped from the view that is kept, and submitting a form takes the one form of that view.
- A deep chain of components in a Moneypenny `show` view can no longer overflow the gateway's stack: the view's size, messages and components (`[assistant.views]` `view_bytes`, `messages`, `components`) are checked before anything walks it, the component graph is walked without recursion, and a chain more than `depth` (16) levels below the root is refused with its reason, in the gateway and in Outer Office (`ValidationConfig(maxDepth:)`).
- `ai6` declares the `time` feature (`formatting`) it formats the ledger's timestamps with, so it builds without `universal-exports` in the same build.
- On Windows, Stations restore access to existing verified plugin files when securing their directory and recreate an inaccessible lock so old copies can be cleared.

- On Unix, discarding a Git safe-house clone changes directory permissions through handles that reject symbolic links, keeping files outside the clone untouched.

- A page hand-off is tied to the browser that asked for it (a short-lived `ai6_pages_hand` cookie, on the API's own origin), so an address sent to another person no longer signs their browser in as the sender; and a request for a page's frame that another site makes with `<img>`, `<script>` or `fetch` no longer writes an "opened" audit record or mints a view token.



- A browser that sends no `Sec-Fetch-Dest` or `Sec-Fetch-Site` (Safari before 16.4, Firefox before 90) can open a page again: the plain page its request is given has a button, a same-origin form post checked by `Origin`, instead of a link that came back to the same page. A cross-site request still opens nothing.
- The prompt shown when a link is for another person than the one signed in to pages names each person's ID beside the name (`Alice (person:alice)`), since display names are not unique.


- The Confirm card for Moneypenny's replacement of a shared or public page links a preview of the draft (`/p/{id}/draft/`, with no network), which only the page's person can open, and whose files sit under a view token as a published page's do.
- A request for a private page's frame that names no `Sec-Fetch-Dest` no longer opens it, writes an "opened" audit record or mints a view token: it gets a plain page with a link. A frame (`iframe`) opens it only from the pages' own origin (`Sec-Fetch-Site: same-origin`), not from another site.
- A page hand-off minted with no browser (a request with no `Origin`) no longer signs a browser in as its maker over a person already signed in to pages: a browser holding another person's page cookie is asked "You are signed in to pages as X; this link is for Y. Continue as Y?" and the hand-off is used only by the button (a same-origin form post, no script). A browser with no page cookie takes it as before.

- Moneypenny's SVG check refuses a backslash in an attribute value, which CSS reads as an escape (`fill="\75 rl(https://…)"`) that the textual `url(` check did not see.

- Outer Office's Ctrl+K palette no longer takes the shortcut from a focused terminal or text field.

- A link Outer Office does not know shows a fixed banner, "Outer Office does not know this link", and no longer repeats the link's own words.

- What Moneypenny read from an exposed Run's writing now marks what she makes from it beyond her Reports: a page she publishes (`marks` on its card and a line in its bar) and a page she offers with `navigate` (`marks` on its card), and Outer Office's "Open Moneypenny's links at once" waits for a click on a card that carries marks.

- The views Moneypenny builds with `show` carry the conversation's exposure marks (`marks` on the entry), like her pages and links, and the view card says it was built after she read what an exposed Run wrote.

- Pages under `network = "own"` and `"none"` keep more in: their sandbox has no `allow-popups`, their CSP adds `form-action 'self'`, and `none` also fetches nothing (`connect-src 'none'`), where it was identical to `own`. The docs now say what a CSP cannot block (WebRTC, a page navigating its own frame).

- Moneypenny's `publish_page` with `replace` no longer changes a page that is shared or has a public link on her own: the replacement is held as a draft and proposed (`POST /v1/user/pages/{id}/replacement` when confirmed), and the shares and the public link keep showing the old version until the person confirms it.

- A page's file names can no longer leave the page's directory on a Windows gateway: the gateway and the Station refuse a name with `:` (such as `D:Users/Public/evil.html` or `C:../x`), a Windows device name (`CON`, `NUL`, `COM1` and the rest, with or without an extension) or a trailing dot or space, and a stored page's files are joined by path components that must stay under it.

- A shared dashboard's feed no longer reads as its viewer for a page its author could not have read: a publish or a replace is refused when the page's person may not run a feed's read with its input, and a viewer other than the page's person must allow the page's feeds once (an **Allow** on the page's frame, audited as `moneypenny.page.feeds_allowed`, asked again after a replace) before any feed answers. Pages' default `[assistant.pages] network` is now `own` (its own files and feeds, no outside request) instead of `open`; `open` is an operator's choice and is reported as a weakening.

- A dashboard feed must name where it reads (an `operation_id`) and its author must hold the tool's read action there, so a read that filters by its caller (`missions`, `audit`, `board`, `reports` with no scope) can no longer pass the publish check by answering an empty list to a person who holds nothing. The Allow prompt names each feed's tool and input, and a viewer can withdraw an allowance (**Stop reading my data**, audited as `moneypenny.page.feeds_withdrawn`).

- A dashboard feed's author is checked again at every feed read, not only at publish and replace: an author who has lost the feed's read action answers `403` to every viewer.

- An `access` dashboard feed is refused when its input carries `subject`, `action` or `resource`: the tool then reads the access of someone else on another resource, which the author check on `operation_id` did not cover.

- On Unix, sealing file writes and `ai6 secret-trust` outputs use unique temporary files and set ownership on open files. Sealing writes replace destination symlinks atomically or refuse them, and the marks lock refuses symlinks.
- Hardened remote Station pairing and Station certificate renewal: Universal Exports caps pending pairing relays per Station and per person (`[unex.pairing]`) and refuses unknown or stale Stations; `approve` binds the inspected `peer_id` across gateway, Station, `ai6ctl` (`--peer-id`) and Outer Office; Station pairing audits record non-secret outcomes and throttle per remote approver; `[peers]` bounds `invitation_uses` (default `1`) and `invitation_ttl` (default `86400`); `ai6ctl stations pair submit` reads the PIN from stdin/hidden prompt instead of argv; Outer Office clears invitations and shown PINs on Refresh and expiry; `GET /v1/station/credential` deduplicates repeated verification audits per Station and serial; `ai6 secret-trust rotate-station` supports renewing already expired certificates, refuses earlier `not_after` without `--force`, preserves the previous certificate in `sealing.cert.prev` / `cert.prev`, updates the Registry with compare-and-swap, writes `.intent` audits before mutations; and `ai6 secret-trust revoke --publish` refuses a Station's currently active serial without `--force`.

- `ai6 secret-trust` and Station sealing helpers now match the sealing directory's owner (`uid`/`gid`) when run as `root` on Unix (and refuse a different non-root user), so `sealing.marks`, `sealing.marks.lock` and other sealing files are not left root-owned; Station errors reading or writing files in its sealing directory now name the file and the `chown` fix instead of blaming the Registry.

### Added

- Outer Office adds the **Your agents** page (`own-agent`), opened from Moneypenny's menu (no rail entry), explaining in plain words what AI6 still enforces and cannot enforce for a person's own relay (`ai6 theater dial`). Holders of `assistant.own_agent` can generate a one-time pairing code with a live expiry countdown, copy the piped `printf '%s' ... | ai6 theater dial --url ... --peer ... --code - -- ...` command (without putting the secret on a command line), and confirm pending links after verifying the peer ID; anyone signed in can list and disconnect their own links behind confirmation, polled at `[refresh] slow` (hidden on a 403 for the list). The gateway's `Page::ALL` and `assistant_routes.json` include `own-agent`.
- `ai6-account-api-key`, an account provider (`api_key_accounts`, Guatiao kind `account_provider`) for the API-key kinds Claude Code's and Codex's account providers stop offering past coqui-acp `c13a92a`: `anthropic-api-key`, `anthropic-auth-token` and `codex-api-key`. It lists them with the same ids, settings schemas and standards, so accounts made earlier read the same; reads a key's rate limits and lists its models; refuses `renew`, `watch`, `login` and `signed_in` as unsupported; and takes the key sealed, never in an answer, error, log line or argument. The built-in providers refuse these kinds from coqui-acp `c13a92a`, which AI6 now pins, so it is the only one that serves them.

- An Operation can keep its settled Missions for a time (`[operation.ID.retention] settled_missions = "30d"`, unset by default: nothing is purged unless asked). The Headquarters Station purges the done and failed Missions older than that through the Registry delete (spend kept, tombstone written), at most `max_per_pass` (default 100, `"none"` lifts it) per Operation and pass, oldest first, with one `retention.purge` audit record per pass naming each Operation's count and a `retention.done` timeline event per Operation. `ai6ctl missions purge --operation OP [--dry-run]` and `POST .../missions/purge` list what a pass would remove; running it by hand needs `mission.delete` and `--yes`.

- The Registry deletes a settled Mission or Run with everything kept by it, except its spend and the handles and entries that named it (a tombstone keeps source intake, Sleepers and reviews from filing it again) (`PurgeStore::delete_mission` and `delete_run`): one transaction in SQL, the Registry lock for files. Only a done or failed Mission with no live Run goes, and a caller that names the revision it read is refused when the record has moved on. The Operation's Mission counter, the audit log and the timeline stay, so a handle is never given again. A Station drops a deleted Mission from its book and check-in at its next check-in, with no restart.

- Missions and Runs can be deleted through AI6, authorized and audited. `DELETE /v1/user/operations/{operation_id}/missions/{mission_id}`, `POST .../missions/delete` (several) and `DELETE /v1/user/runs/{run_id}` need the new actions `mission.delete` and `run.delete`, which are seeded only on the `controller` role and withheld from an Operation's own roles by the default cap. Only a done or failed Mission with no live Run, or an ended Run, goes; the audit is written before the Registry is touched and the audit log is never deleted. `ai6ctl missions delete` (one Mission, or `--operation OP --state failed [--no-runs]` listing what it would delete until `--yes`) and `ai6ctl runs delete`, a Delete action with a confirmation on Outer Office's Mission and Run pages, and Moneypenny's `propose_mission_delete` and `propose_run_delete` (nothing happens before Confirm) use them. A Mission's route names its `revision`, which a delete may name to be refused when it moved on, and `ai6ctl missions search` reports each Mission's `runs`.

- A Station loads providers written in Python, JavaScript, Lua, Rhai and WebAssembly through guatiao sources, from the same plugin paths as native libraries. A library whose `module`, entry file or paths name code outside what the pin covers, that holds a link or bytecode, or that is over a size, file or depth limit (raising a limit is reported as a weakening) is refused; a manifest that names `child` is refused. A source file and a script library (its `NAME.guatiao` manifest and the files under its `paths`) are pinned by a digest or a publisher signature, copied under `strict`, refused when unpinned with the library message, and approved from the Station's list of found libraries as a library is; `ai6 plugins pin`, `sign` and `check` take them. `crates/ai6/kinds.json` describes every AI6 kind for providers in other languages, and the new `ai6-api` crate declares the Source, Tracker and safe-house kinds so a Rust provider need not link `ai6`.

- Universal Exports serves the link to a person's own agent. A person who holds the new action `assistant.own_agent` on `config:assistant` (every seeded role does) asks for a one-time code at `POST /v1/user/assistant/agent-links`, lists their links at `GET` and revokes one at `DELETE /v1/user/assistant/agent-links/{id}`. The relay the code is given to (`ai6 theater dial`) dials the WebSocket `GET /v1/assistant/agent-link`, a link whose peers prove their keys in-band, so it works through a reverse proxy that ends TLS; the first stream of an unknown key carries the code, which binds the key to the person once. The Registry keeps only the key's public ID, label and person (SQL step `017.agent_links`, `[registry.limits.agent_links]`); the code is held as a digest in memory and used once. Each connect asks again whether the person still holds the action, a revoke closes the link and withdraws its tool tokens at once, and every step is audited as `moneypenny.own_agent.*` without the code. `[assistant.own_agent]` sets `code_ttl` (300 s), `links_per_person` (4), `frame_bytes` (1 MiB), `hello_timeout`, `permission_timeout`, `idle_ping` and `unlinked`; a raised bound is reported as a weakening. Moneypenny has no conversation on the link yet.

- The agent link is hardened for a gateway on the internet. A code lives in the Registry as a digest and is spent in the write that stores the link, so every gateway on one Registry serves it; a new link is pending, and given no tools, until the person confirms it (`POST /v1/user/assistant/agent-links/{id}/confirm`, or Moneypenny's `propose_agent_link_accept`), and the relay prints its peer ID to check; `ai6 theater dial` reads the code from standard input (`--code -`) or `--code-file` and refuses it in the argument list. A socket costs no thread until it sends, an address is limited in sockets and in connections of keys without a link, wrong codes are counted against the address and audited once per window, a link holds one connection and a person a bounded number, and a revoke is audited after it takes effect. A person lists and revokes their own links after losing `assistant.own_agent`, and an account manager lists and revokes anyone's. Moneypenny reads links with `agent_links` and proposes revoking one. `[unex] agent_link_identity` names a key several gateways share, and `[registry.limits.agent_links] revoked_keep` removes revoked links after 90 days. An address held off for wrong codes no longer holds off a linked relay (the hold and its count apply to a key without a link, after its proof), a wrong code is refused on a read, the sockets proving a key have a ceiling in all (`[assistant.own_agent] sockets`), a link its person never confirms lapses after `pending_ttl` (a day), the accept card shows the link's label and peer ID to compare with the relay's, a pending link's connection holds no tools, and the gateway says at start when its per-address limits cannot tell clients apart behind a proxy.

- The gateway end of the agent link is tested against the real relay (`ai6 theater dial` around the scripted ACP agent): the code binds a pending link, the person confirms it, the agent answers `initialize`, `session/new` and `session/prompt` through the gateway's attachment, and after the socket is cut the relay dials again with its key and no code. A conversation attaches to a confirmed link's live `acp/1` stream; a pending link's stays unread.

- Operators can register trial suites and queue suite cases or past Mission replays on a named model route. Trials have turn and token budgets, use throwaway container workspaces, and record grades and costs separately on the scorecard. M can propose a role preference from graded cases in the same suite.

- Operators can register trial suites and queue suite cases or past Mission replays on a named model route. Trials have turn and token budgets, use throwaway container workspaces, and record grades and costs separately on the scorecard. M can propose a role preference from graded cases in the same suite. A trial denies web tools whatever its Agent allows, stops on wall time and on tool turns when no usage is reported, is given up (never resumed) by a restarting Station, and is refused on a template whose `run_args` mount or pass variables unless the Operation names a `trial_theater`.

- Universal Exports stores each person's Outer Office preferences in the Registry. Signed-in people can read and save their own settings at `/v1/user/oo-preferences`. Account administrators can name another person explicitly, and saves are audited.  Moneypenny reads a person's own with `oo_preferences` and proposes replacing them with `propose_oo_preferences`: the card shows each changed field before and after, and the person's Confirm saves them as that person.

- `ai6 secret-trust rotate-station` verifies a higher-serial Station certificate with Universal Exports before publishing or installing it. Stations adopt the replacement live and the Registry audits verification, activation and signed revocation. The Station guide includes the serial-1 renewal procedure.

- Operators can enroll and pair peer Stations from Universal Exports (`/v1/user/stations/pairing/*` under the new `station.enroll` action on `station:<id>`, audited without logging credentials and relayed over `/v1/station/pairing/{next,{id}/result}` to `--station` or the active Headquarters Station), `ai6ctl stations pair` (`invite`, `pin`, `pending`, `submit`, `approve`, `deny`), Outer Office's Station **Pairing** tab (`#/stations?station_id=ID&tab=pairing`), and Moneypenny (`station_pairing` and `propose_station_pairing`; `invite`, `pin`, `submit` and device-code routes stay exempt as credentials). `/v1/stations` and Outer Office also surface `peers_weakened`.
- Green ink coalesces open decisions across Runs of the same Mission and pauses that Mission's route until the person rules or the request expires. A standing sleeper shows the request ID when its window waits. An Operation can opt into step coalescing or turn off the route pause in `green_ink`. The Station reports either change as a weakening.
- Outer Office can search the Registry by Mission handle, ticket, Operation, Agent, state and words in briefs or outcomes. Mission and Run links can open historical records outside the board's window.
- `ai6ctl missions backfill --operation ID` recovers historical Mission Reports and links from the Registry. It requires `mission.control` on that Operation, audits each invocation and reports what it filled and what it could not recover.
- Moneypenny can propose listing a configured MCP server's tools. The proposal names the server and Station and explains that Confirm starts the server's configured command there to list its tools.
- `ai6 secret-trust check NAME [--scope SCOPE]` (`Vault::check_value`) opens a named sealed value on the Station's host with the Station's own sealing key and trust, records a `secret.check` audit entry, and prints only the value's scope, revision, key ID and SHA-256 (never the value), refusing values the Station is not a recipient of.

- Outer Office opens a Mission as a page of its own, at `#/missions?operation_id=ID&mission_id=ID`, headed by its handle with the UID as a copy chip and its state, with a banner that decides green ink in place while the Mission waits on it. Its tabs are Brief, Live Run, Runs, Verification, Review, Linked issues and Timeline, at `tab=brief`, `live`, `runs`, `verification`, `review`, `issues` or `timeline`. The Runs tab has one card per Run, newest first and every earlier Run kept after a retry: its route, Station and Theater, starts, checkpoint branch, verdict, deliverables and probe evidence, how it ended (a `done` reads "done (verified)" only after a confirming verdict, else "done (not verified)", never "succeeded"), what it produced ("no changes made", "N files changed", or "no result recorded" when its safe house reported nothing) and its Agent's last message as a document. The Run record's result gains `changes`, the number of changes its safe house reported at the end, and the Mission read lists it with `state` for each Run; `GET /v1/user/operations/{op}/missions/{mission}/runs/{run}/document` serves a Run's report as a document (`mission.read`). The gateway's route table takes the Missions `tab` words.

- Outer Office has a page for a person at `#/profile` (the signed-in person's own) and `#/profile?person_id=SUBJECT` (another's, opened by a name in Access, Accounts). Its tabs are Overview (groups, when access ends), Permissions (what the person may do in each Operation and Station, and a tester that asks the access policy, which takes `access.read`), API keys (with the second factor on one's own; another person's keys with `account.manage`), Compartments and covers, Moneypenny memory and pages, Preferences (appearance, connection and the `[oo]` settings) and Audit trail, at `tab=overview`, `permissions`, `keys`, `compartments`, `memory`, `preferences` or `audit`; another person's page shows only the tabs the viewer's own access reads. The 440 by 440 operator dialog is gone: the account chip opens a small panel with the name, groups, appearance, **Open my account** and **Sign out**. The gateway's route table takes the `profile` page and its tab words.

- Outer Office opens an Agent as a page of its own, at `#/agents?agent=CODENAME`, beside a list of the Agents on a wide window and in place of it on a narrow one; a row of the Agents table has an **Open** button for it. Its tabs are Standing (clearance, grant, retirement, record and holds per Operation, with lower, restore and lift hold), Routes and quota (each route its record gives with the hold on it and the limit and quota windows of its pool's accounts), Scorecard, Loadout and MCP, Missions and reviews, and Configuration, at `tab=standing`, `routes`, `scorecard`, `loadout`, `missions` or `configuration`; a tab shows only to a person who may read what it holds. Moneypenny is pinned first on the Agents page and her page shows her routes from the roster with the limits of the pool accounts no Operation draws from (`GET /v1/user/assistant/pools`, which needs `config.read` on her own configuration; a refusal is told on the tab). The gateway's route table takes the same tab words, and a link to an Agent now opens its page rather than the Agents table filtered to it.

- Two Stations pair without anyone copying a fingerprint. With `[station.peers] listen` (or `ai6 serve --peer-listen`) a Station listens for other Stations on one TLS port: `ai6-station/1` stays strict (only a certificate it accepted completes the handshake; the rest wait in `ai6 peer waiting`) and the pairing ALPN admits a certificate nobody trusts yet and ends with both sides pinning each other. `ai6 peer invite` makes a link (`ai6-join:sha256:ID/SECRET@HOST:PORT`, `--uses`, `--valid-for`, `--label`) and `ai6 peer join LINK` joins with it, pinning the inviter before it sends the secret; a link without a secret joins by the device flow, which prints a code that `ai6 peer pending CODE`, `approve CODE` or `deny CODE` decide at the listening Station; `ai6 peer pin` and `join --pin` pair by a PIN, off unless `[station.peers] pin = true`. `ai6 peer ping ID ADDRESS` checks that both accepted. Invitation and device flow are on by default, each mode can be turned off, and a PIN, a PIN that lasts or may be tried more than once, and a code that never expires are reported at start. The Station API gains `/internal/pairing`.

- A Station proves itself to Universal Exports with its Station certificate, and the gateway tells Stations apart: every request under `/v1/station/` is authenticated in one place, which reads the `ai6-station-proof` header (the certificate `ai6 secret-trust certify-station` made, and a signature of the request's method, target and time with a nonce), checks it against `AI6_EXPORTS_SECRET_TRUST` (pinned roots, revocations, clock skew) and keeps each nonce so a proof is used once. A route then knows its Station: a `station` in a request's query or body that is not the certificate's is refused with `403` on controls, the assistant desk, attach and page routes. A revoked Station certificate stops working within `revocation_refresh`. A Station whose sealing trust pins a root and whose certificate holds sends the proof in place of the shared token; with no certificate that holds it sends the token after all and says so once.



- A loadout's `mcp` servers and `sandbox` profile are applied to the Mission Runs of its Agent, in each harness's own terms. Claude Code gets the servers as `--mcp-config` entries (allowed as `mcp__<name>`, a server's `deny` as `--disallowedTools`) and the profile as its sandbox settings and Edit rules; Codex gets `mcp_servers.<name>` overrides (`disabled_tools` for `deny`) and a permission profile with only `read_write` writable and no network; an ACP agent gets the servers in `session/new`. A handler answers the new `AgentHandler::loadout_support` per part, with `None` or a reason: ACP cannot deny a tool or ask for a sandbox, Codex keeps no host list, Antigravity CLI's stdio servers and `--sandbox` are not measured, and none of it applies to a Run working through a Theater's tools from the Station. A Run whose loadout needs a part its handler declares unsupported is refused with the reason (the Mission waits), by the Station and again by the handler at its own start; `[loadout.<agent>] accept` (`mcp_deny_unenforced`, `sandbox_write_unenforced`, `sandbox_network_unenforced`) lets a part go unenforced as a weakening, logged and recorded on the timeline as `loadout_weakened`. Only Runs that run commands (`field`, `00`) get them. Enforcement of the sandbox profile and of `deny` is the harness's own, and AI6 has checked what it hands over only against stand-in harnesses; the real Claude Code, Codex and Antigravity CLI sandboxes and MCP handling are not yet measured.
- An MCP server's tools can be listed on request: `POST /v1/user/mcp/{name}/tools` (`config.read` on `config:mcp`, audited as `mcp.tools`), `ai6ctl mcp tools NAME [--station ID]`. A Station starts the `[mcp.<name>]` command with a private environment and the issuing loadouts' secrets leased for the listing alone, calls MCP `tools/list`, stops it, and answers with names, descriptions and input schemas, or the server's own reason; leased values are masked in the answer. `[harness] mcp_tools_timeout` (20 seconds, `none` unbounded) and `mcp_tools_bytes` (4 MiB) bound it. The Station takes requests by `GET /v1/station/mcp-tools/next` and answers at `POST /v1/station/mcp-tools/{id}/result`.

- A Station reports its overlay store at check-in (`overlays`: name, digest, skills, `bin/`, Python), `GET /v1/user/overlays` lists it by Station (`config.read` on `config:overlay`), and `ai6ctl overlays list|show NAME` and `ai6ctl mcp list|show NAME` read the records beside it.
- Outer Office has a **Quartermaster** group in its rail (one `OoRailGroup` entry) holding **Loadouts**, **Overlays**, **MCP Servers** and the Account Pools page, which moved out of People and policy. Each page lists its records with Add, Edit and Remove through the roster's record editor (a form from `record_forms.json`, no second one), at `#/loadouts`, `#/overlays` and `#/mcp_servers`, each taking `key`. A loadout shows its sandbox, MCP servers, overlays and secret names; an overlay its source or path, pin, the loadouts and Operations that issue it and, from each Station's check-in (`GET /v1/user/overlays`), the digest, skills and what it holds; an MCP server its command, the loadouts that issue it and a **List tools** button (`POST /v1/user/mcp/{name}/tools`) that draws the tools a Station lists, as plain text, or the reason it could not. The pages read through a small interface (`lib/quartermaster/quartermaster_api.dart`) and the web build does all of it. Moneypenny's `navigate` takes the three new pages.
- An overlay's hooks run through Claude Code. An overlay that declares hooks was refused; it is now issued to a Run through Claude Code on the Station's host, and its `session-start`, `session-end`, `prompt`, `turn-end`, `pre-tool` and `post-tool` hooks run through a new `ai6 overlay-hook` command in the Run's `--settings`, in the Run's directory and environment (not `CLAUDE_CONFIG_DIR` or `CODEX_HOME`). They are off until the overlay's record names the digest they may run at (`hooks` in `[overlay.<name>]`). A `pre-tool` deny or ask and a `prompt` block apply, beside the green ink gate whose refusal always stands; an overlay's `allow`, rewritten `input` and `env` output are never applied and are reported as `hook-not-applied`. An event Claude Code lacks (`cd`, `pre-compact`, `pre-env`) is reported per overlay as `hook-unsupported`, and a guard (`on_failure = "refuse"`) on one, or on a `session-start`, refuses the Run. A Run through any other handler is still refused when an overlay declares hooks.

- Outer Office opens an Operation as a page of its own, at `#/operations?operation_id=ID`, named by its name with the ID as a copy chip. Its tabs are Overview (work, waiting briefs, links to its Sleepers and green ink), Missions, Reports, Agents and roles, Charge, Access, Memory, Timeline and audit, and Configuration (each key it resolves with, a parent's marked "from" that parent), at `tab=overview`, `missions`, `reports`, `agents`, `charge`, `access`, `memory`, `timeline` or `configuration`; a tab shows only to a person who may read what it holds. The gateway's route table takes the same tab words.

- Outer Office opens a Station as a page of its own, at `#/stations?station_id=ID`, beside the Stations on a wide window and in place of them on a narrow one. Its header shows online, degraded or dark, Headquarters, and configuration status; its tabs are Overview, Theaters (with each Theater's posture), Charge, Runtime settings, Overrides (which records are global, which this Station overrides, what an override changes, edit and revert for this Station), Runs and placement, and Audit, each at `tab=overview`, `theaters`, `charge`, `settings`, `overrides`, `placement` or `audit`. A refusal a Station no longer reports is listed from the audit log as historical. The gateway's route table (Moneypenny's `navigate`) takes the same tab words.

- Outer Office has a frame for an entity's hub page: a header (breadcrumb, name, an ID chip that copies it, status chips, actions), tabs addressed by `tab=` in the route, and a list beside the hub on a wide page. A pick of a tab, or of another Station or Operation, on a page that is a hub is a new history entry, so Back returns to the tab or entity before; a filter of any other page still replaces the entry. The tab words of each hub are listed in `test/fixtures/assistant_routes.json` (`hub_tabs`), which the app's and the gateway's route tests both read.
- Moneypenny's MCP endpoint serves her guides as prompts (`prompts/list`, `prompts/get`) and Markdown resources (`resources/list`, `resources/read` at `ai6-guide://TOPIC`), read only and on every conversation; a name that is not listed is refused.

- Moneypenny proposes a change for every change a person may make through the gateway, with the person's Confirm as the consent: `propose_green_ink` (approve, answer, reject, rework, say, rearm, revoke; the Confirm is the signature, made as the person), `propose_mission_decision`, `propose_sleeper`, `propose_agent_change`, `propose_pool_change`, `propose_charge_change`, `propose_report_change`, `propose_compartment_change`, `propose_key_revoke`, `propose_library_approval`, `propose_resources_apply` and `propose_class_authorization_revoke`, and `propose_access_change` sets the chief list. A proposal that names no action (`propose_key_revoke`) leaves the check to the route when it is confirmed. What carries a secret or a credential stays outside the chat, each with its reason in the coverage table. Each shows what confirming does, read as the person when it is proposed: a green ink decision names the Agent, step, target, Mission and lifetime and is not signed once the request changed, an apply is a dry run capped by `[assistant.gateway] apply_records`, and a marking says when it declassifies; a route that answers and applies nothing settles as held.

- Moneypenny has a read tool for every readable function of the gateway: `mission_search`, `mission_products`, `mission_reports`, `mission_reviews`, `mission_ledger`, `mission_control_status`, `document`, `agents`, `issue_proposal`, `report_clearances`, `report_source`, `report_versions`, `accounts`, `overlays`, `account_pins`, `keys`, `sign_in_policy`, `providers`, `libraries`, `models`, `resources`, `roster_effective`, `record_form`, `principals` and `run_context`; `pools`, `charges`, `compartments` and `green_ink` take an optional Operation, `scope`, `id` and `view`. A test reads the router's source and fails, naming the route, when one has neither a tool, a proposal nor a reasoned exclusion.

- A message sent to a charge's Agent before the charge has taken a turn is stored as a queued Cable and delivered at its first wake: it was refused when the Agent was not posted to the Operation its Cables go in. A charge's listing shows `pending_messages` (with `pending_messages_more` past the Cable page) and the Charges page says how many wait.

- A prompt attached to a charge is answered. Each is numbered by its order on the socket, the Station answers `accepted` (`ai6ctl charge attach` prints `delivered prompt N`) or an error with the number, a detach waits for the answers up to `[attach] detach_wait` (default 30 seconds, `none` until answered), and `ai6ctl` exits non-zero for a prompt refused or never answered. The prompt is kept on the charge's record until its turn ends, so a Station that stops first leaves it for the charge's next wake.

- A charge's record carries `next_wake`, when its next timer wake is due, written at each turn end and look and shown by `GET /v1/user/charges` (`next_wake`). A charge holding its lease whose wake is more than `wake_missed_after` (default 600 seconds, `none` never) overdue degrades the Station (`charge-wake`) and tells M's charge as a `stuck` event of condition `charge-wake-missed`.

- A turn that ends on a limit or a block carries the provider's words (status and message, bucket, reset time, wait) into the logbook after the word `limit` or `blocked`, as a failed turn already did.

- Notices to a charge that could not be delivered are queued: the Report of a Source item records when and why its charge was not told (`untold`, `untold_reason`), and the Headquarters poll tick tells it again every `[sources] retry_untold_every` (default 60 seconds; `none` retells only when the item changes), once.

- `POST /v1/user/charges/{scope}/restart`, `ai6ctl charges restart SCOPE` and a **Restart** button on the Charges page end a charge's standing Run and start its next turn in a fresh one given the logbook, after any turn under way.

- A charge takes operator `orders`, standing text it reads at every wake after its events (bounded by `orders_chars`, 8,000 characters by default), applied at the next wake after an edit.

- A charge follows its Agent's route at every wake: it reads the live roster, and when its Agent's model, effort, handler or route list no longer names the route its Run is on, or that route has no room (or its last turn ended on a rate limit), the turn starts a fresh Run with the logbook on the next route listed. With no route open the turn is not taken and its `turn-refused` entry names each route's state. A person's prompt to a charge also reads the live roster.

- cargo builds offline from the `deps` mirror by default. The bootstrap's `app` group now runs `crates.py offline`, which writes the source replacement into the `config.toml` of the `CARGO_HOME` that `env.sh` and `env.ps1` export, so every cargo of a shell that sourced them needs no network and no flags. `AI6_OFFLINE` (environment or `.env`) is `auto` (default: offline when the mirror covers `Cargo.lock`, otherwise one line saying what is missing and to rerun the bootstrap, and cargo uses the network), `on` (that miss is an error) or `off` (build online, and a replacement written earlier is removed); a `config.toml` the tool did not write is never replaced. `bootstrap --groups offline` redoes the step alone, and `--check` reports it. The app's guide now starts with `flutter pub get --offline --enforce-lockfile`, after which `flutter build` and `flutter test` skip their own `pub get`.

- A gitignored `.env` at the repository root holds a machine's SDK paths and switches (`AI6_SDK_HOME`, `AI6_SDK_DEPS`, `AI6_SDK_DEPS_URL`, `AI6_SDK_FLUTTER_URL`, `AI6_SDK_CRATES_URL`, `AI6_OFFLINE`), and `tools/sdk/bootstrap.sh`, `bootstrap.ps1`, `crates.py` and `check_lock.py` read it by the same rules: `KEY=VALUE` lines, `${NAME}` taken from the environment, nothing evaluated, the environment winning over the file, and an unknown key ignored with a warning that names it and never prints its value. `.env.example` is the committed template, and `crates.py` takes its `DEPS_DIR` from `AI6_SDK_DEPS` when none is given.

- A pool sets Moneypenny's network for runs on its accounts: `assistant_network` (`denied`, `limited` or `open`) and `assistant_allowed_hosts` on a pool record, edited under `pool.manage`. Unset, the `[assistant]` record's network applies; set, it is the base the group and person tables narrow. `limited` with hosts and `open` are reported as weakenings, `pool.<id>.assistant_network`, when the Station declares the pool and each time her harness starts.

- `AgentHandler::assistant_network` says whether a harness can be kept to an assistant's MCP servers and no other network. Claude Code, Codex and the Antigravity CLI handler answer yes; the default, which an `acp` agent keeps, answers no with a reason, and the Station does not start Moneypenny on such a handler unless her network is `open`, naming the handler and the reason. The new method moves the handler kind's floor hash, so every handler library is rebuilt.

- A Run that continues an earlier one (a lost Run's next run, a move to another route, a person's move) starts from the Mission's ledger as well as the hand-off note: its initial context holds the ledger's current context, replayed with every line quoted, then a note of what did not carry and, when the window left turns out, a request to compact first. The Registry holds the ledger, so another Station seeds it the same way. `[ledger] seed_new_runs` off leaves the note alone; the timeline records what was done.

- A ledger can start a Run in another handler: `ai6::directorates::section_00::ledger_seed` turns a Mission's ledger into what a handler starts from, fitted to the window (`[ledger] seed_bytes`). The `claude` and `codex` handlers get the harness's own transcript or rollout, written by `coqui-acp-claude` and `coqui-acp-codex` (now built with their `history` feature), with the earlier tool calls in it where the target has an equivalent and as notes where it has none; the `acp` handler gets the history replayed as quoted context; Antigravity refuses, naming why. Each says what did not carry.

- The Station keeps each Mission's Run ledger in the Registry while its Runs run: every prompt it sent and every event it read, in the standard history format, one ledger across the Mission's Runs with each line naming its Run. It is written in batches (`[ledger] batch_lines`, `batch_wait`), so a Station killed mid-turn leaves the ledger up to its last batch, and a Station that takes the Mission up again continues it. The values of the secrets issued to the Run are replaced and counted in the header (`[ledger] redact_issued_secrets`, on; off is reported as a weakening at start). `[registry.limits.ledgers]` bounds it (`ledger_bytes` drops the oldest whole turns, `ledgers`, `line_bytes`), on the file Registry, SQLite and PostgreSQL. `GET /v1/user/operations/{operation_id}/missions/{mission_id}/ledger` (with `run.context`, audited `run.ledger.read`) and `ai6ctl ledger context` / `export` read it.
- A Run gets only its own Operation's credentials. `[secret.<name>]` takes `operations`, the Operations whose Runs may be leased it (each covers its descendants); a secret that lists none stays every Operation's and the startup log names it as a weakening. The lease itself is scoped to the Run's Operation and refuses another's secret without its value (`SecretError::OutsideOperation`), and `[loadout.<agent>.operation.<id>] env` adds variables to that Operation's Runs alone, so a Run's environment is never the union of every Operation's.

- What the Station keeps of a Run's words has the credentials the Run was given masked: a charge's logbook entries, a Mission's reason in its Run record and brief outcome, and its final report show `[redacted]` for each leased value, pool account variable and token-named Agent `env` entry, and for anything shaped like a credential. `[secrets] redact_retained = false` keeps them as said and the startup log names it.

- A Station running as root refuses to start a harness: the `pipe` terminal takes `run_as`, a non-root Unix user the program runs as (an unknown name or uid 0 refuses the provider), the `pty` terminal cannot drop privileges, and `allow_root = true` on either is the operator's weakening, named in the startup log.

- A quarantine can be understood and lifted from a workstation: `POST /v1/user/quarantine/{agent}/release` lifts the record of every Operation (`agent.configure` on `config:agent`), both release routes now require a `reason` (1 to 512 characters) that is audited with the lifter as `agent.quarantine.release` and answer `{"missions": N}`, `GET /v1/user/quarantine` lists every record with the Missions it holds, `ai6ctl quarantine list|lift` drive them, `ai6 quarantine release` takes `--reason`, and an Operation's Agents view shows `quarantined` (reason, by, at).

- A quarantine reroutes by default: a Mission of a quarantined Agent that has a role moves to the next qualified Agent (`rerouted` on the timeline, with the reason), a brief pinned to a quarantined Agent with a role is placed on the next one as at mint, and one with no role to choose by fails naming the quarantine and its reason. The Operation's `quarantine` policy takes `reroute` (default true); with `false`, or with nobody to move to, the Mission stays quarantined with `Agent A quarantined: <reason>` on it, the Station is degraded (`quarantine-held`), and the `health` event of M's and the Operation's charge lists the lanes held (`lanes`).

- A standing sleeper whose pin is edited retargets: its queued, unclaimed run takes the new Agent or role, a claimed run keeps its own and the timeline says the pin takes effect at the next run (`revised`), and a standing Mission that failed or was cancelled is minted again at the next window (`re-minted`). A sleeper's own standing title is never a duplicate of itself.

- `ai6 sleeper authorize` refuses a sleeper pinned to an Agent that cannot take it (`sleeper nightly pins Agent 007, which does not hold role intake (it holds: review)`), `ai6 sleeper list` shows the problem, and a window for an unplaceable pin is skipped with that reason instead of queued. A brief that failed placement is readable through the Mission API by its handle, with its reason and `placement: true`.

- A Mission whose pinned Agent no longer holds its role is re-posted to the next qualified Agent as at mint, or blocked re-postable with the reason (`no Agent holds role R (was A): re-post when one does`) when none qualifies, and picked up again when one does; it is no longer failed. `Agent::has_role` is the one role test, `Roster::pin_problems` names the sleepers whose pinned Agent cannot take them, a roster apply answers `warnings` for each pin it newly leaves unplaceable (the records are still stored), and a Station that applies such a revision logs the same lines.

- A handler says what a Run on an account can start with as three different answers per part: known, unknown with a reason, or not supported. `AgentHandler::start_options` replaces `models` and answers models, efforts, modes, other options and the harness's own sessions, each an `Answer` (`known`, `unknown` or `not_supported`); a model lists the efforts it takes. `acp` passes on what the agent said (`NotSupported` when it does not advertise the question), Claude Code gives its models with their efforts, the five `--effort` values and the harness-neutral modes, Codex its models, efforts and `thread/list` threads (or unknown, naming its version), and Antigravity stays unknown with the reason that its describe is not measured. The Station reports them at check-in under `models[].options` (where `listing` was), `GET /v1/user/models` serves them, and `ai6ctl models` prints a block per account or route with a line per part. The handler kind changed, so every handler library must be rebuilt.

- A Windows Station reports a load average. Windows keeps none (sysinfo answered zeros, so the Stations view showed `load unknown`), so the Station now estimates one as psutil does: it samples the processor queue, adds the busy CPUs so the figure compares with a Linux host's load, and folds each sample into an average with a one-minute window. It is unknown until a full sample exists. One sampler thread serves the process, paced by `load_sample_every` in the `station` record (default 5 seconds, `0` leaves the load unknown, applied without a restart).

- An Agent's `issue_comment` is refused when its words (whitespace collapsed, footer excluded) equal a comment this Mission or another already queued or posted on the same issue within `[issues] duplicate_window_secs` (default 30 days; `0` allows repeats). A retry with the same key still returns its first answer.

- A tracker item whose Mission failed is taken again while it is still labeled for work: each Source instance has `retakes` (default 1, `0` turns it off, no hard cap), counted on the Mission's brief, and the retake is audited as a reopen with the reason "its Mission failed". Before, the item stayed labeled and owned while nothing ran.

- The check-in carries ages: each `source_polls` entry has `cursor_updated` and `cursor_age_secs` (the Registry now keeps when a Source's cursor was stored), and `charges` lists each charge a Station runs with `last_turn_ended` and `age_secs`. They are data; no limit flags them.

- A Station that does not hold the Headquarters lease no longer reports its Sources as silent: it clears its poll board each round, and a Station that takes the lease again starts from a fresh one, so a `source-poll` degradation does not outlive the role.

- A Source's health says where its poll failed: each `source_polls` entry of a Station's check-in carries a `state` (`never_ran`, `running`, `ok`, `failed`) and, for a failed poll, the `step` (`build`, `cursor`, `fetch`, `deliver`, `cursor-store`) and its `error`, and the `source-poll` degradation names the step. A poll that cannot take an item now fails at `deliver` and keeps its cursor instead of moving past the item.

- Sleepers are listed, authorized, revoked and run now from the gateway, `ai6ctl`, Outer Office and Moneypenny. `GET /v1/user/operations/{operation_id}/sleepers` lists each with its trigger (schedule or event), whether it is stopped or authorized, its next window and its last window with the Mission and outcome; `POST .../sleepers/{name}/authorize`, `/revoke` and `/fire` (`mission.control`, audited) approve it as the roster defines it now, withdraw the approval and run it now outside its schedule (`ai6 sleeper fire`, `ai6ctl sleeper fire [--supersede]`). A one-shot Sleeper makes a Mission for a `manual-` window and its next scheduled window still fires; a standing Sleeper with a Run in flight is refused naming it unless `supersede` has the holding Station end that Run first. Outer Office has a Sleepers page, a Mission's Sleeper origin links to it, and Moneypenny has a `sleepers` tool and the `sleepers` page route. `ai6ctl sleeper` now takes its verb first (`ai6ctl sleeper disable G nightly-deps`), as the guide always said.

- An `acp` agent may work on a remote Theater (remote hands): the Station answers its `fs/*` and `terminal/*` requests from the Theater through `coqui-acp-env`'s link, each call put to green ink, and gives it no Theater tools. The Run starts only for an Agent whose `handler_settings` set `client_tools = true` (default `false`, reported as a weakening), since an agent that does its own file and shell work would act on the Station's machine, and an agent naming itself as one of AI6's own harnesses is refused whatever the record says. Before, such a Run was always refused.

- A pull request's review comments reach the Mission's Run. The Headquarters Station looks for the open pull request whose head is a live Mission's branch, links it to the Mission as `related` (by `m`), and the `github` Source's replies now include the review comments on it, which go the way an issue's replies go: only from someone allowed to answer, fenced as untrusted, delivered to a running Run (a resume for one that ended its turn) and marking the Run exposed as `review`. Comments of the Operation's `cover_identity` and, by default, of the token's own login are skipped; `review_comments = false` turns review comments and the branch lookup off, `ignore_own_review_comments = false` lets the token's own count. A Mission that has ended hears no more.
- A Sleeper may wait for an event instead of a schedule: `on = "source:PROVIDER:EVENT"` (`source:github:check_failed`). A Source item whose provider reports that event (`SourceItem.event`) fires the Sleeper, once per revision of the item, and is not a Report of its own; the brief names the item and the event and quotes none of the item's words. The trigger is part of the fingerprint, so editing it withdraws the authorization; an event that comes while the Sleeper is unauthorized, stopped or in flight is on the timeline as skipped and is not kept. No bundled provider reports an event yet.

- A charge may name a `triage` Agent, a cheap one that takes every wake first in a Run of its own, with read-only tools over the charge's area (`board`, `mission_detail`, `charge_detail`, and for a Station's charge `station_report`) and one decision per wake: `settle_wake` ends it with a logbook line, `escalate` wakes the charge's own Agent with the same events and triage's reason. Any tool that acts is refused, a wake that carries more than a timer reaches the charge's own Agent unless `triage_settles_events` allows otherwise, and a triage that cannot run or does not decide escalates. The two Agents' hours are separate settings (`max_turns_per_hour`, `triage_turns_per_hour`), and each logbook entry of a turn names the Agent that took it. Without `triage` a charge works as before.

- Two secret providers load beside the Station: `system` (`ai6-secret-system`: Windows Credential Manager, or the Secret Service on Linux through `secret-tool`; it reads and stores) and `bitwarden` (`ai6-secret-bitwarden`: one field of an item of a Bitwarden or Vaultwarden vault, through the `bw` CLI). Each has typed settings; a credential is a secret reference read when the instance is built and reaches the store in its environment or on standard input, never in an argument. `bitwarden` is `https` only unless `allow_http` is set.
- M certifies Stations: a Station's sealing key is trusted for secrets only through a certificate the root signs, or M's key certified for `station-sealing` (`ai6 secret-trust station-keys` on the Station, then `ai6 secret-trust certify-station`, with `--headquarters` for a Station M's key may be sealed to). A scope key is wrapped, a gateway request sealed and M's key sealed (`seal-key`) only to the key a valid certificate names; a grant to a Station with none is refused, saying so, and a pin is an extra check rather than the only one. A Station picks its certificate up from its sealing directory (`sealing.cert`) or the Registry and publishes it. `uncertified_stations` in `sealing.trust` is the reported weakening that takes published keys as before.
- The gateway pins a root too (`AI6_EXPORTS_SECRET_TRUST`, a `sealing.trust` file): it plans a request only from a scope-key record whose signature by M verifies, never asks the Station a revoke is about, and reports a request done only for an answer a certified Station signed (and, for a grant or a revoke, that M's record shows); any other answer leaves it `pending` with `unverified` saying why. A listing shows no Stations for a record M did not sign, and says why (`refused`).
- A secret request names the Registry state it was asked against (the value's revision or the scope key's ID), and a Station keeps the requests it acted on in `sealing.marks` until their window ends, so a request put back after it was served is not served again by any Station. A Station refuses a request valid longer than `request_lifetime_max` (default 600 seconds; the gateway's default lifetime is now 300), allows `clock_skew` (default 120 seconds) on request and certificate times, and leaves a request dated ahead of its clock for later instead of failing it.
- M signs in its own epoch, kept signed beside its key (sealed in the Registry with it, or `sealing.epoch` beside a signer file) and raised each time a Station takes the key up; the Headquarters lease's term, which any Station can write, is no longer used.
- What a Station's sealing trust gives up (unsigned, no root, uncertified Stations, M's key in the Registry, no certificate of its own) is named at each check-in (`secrets_weakened`) and journaled once at start (`secret.trust.weakened`), as well as on standard error. The trust and marks files are each written whole through a temporary file of their own, and a write to the marks takes a lock and merges what another process on the host wrote.
- On Windows, `ai6 secret-trust keygen` and a Station's `sealing.key` and `sealing.sign` are made with an access list of their own that grants full control to the current user alone and does not inherit the directory's (a key file made before is restricted when the Station opens it); before, they took the directory's list. Unix keeps mode `0600`.
- Outer Office's Secret values panel shows a scope whose key record M did not sign as refused, with the reason (its Stations are not listed and no request goes to it), and a request whose answer no certified Station signed as unverified and still waiting, instead of ignoring both.
- A root can revoke a certificate before it expires: `ai6 secret-trust revoke --root KEY --subject m|gateway|station:ID --serial N [--publish|--out FILE]` signs a revocation that is kept in the Registry (`secret-revoked/SUBJECT/N`). Stations and the gateway read them (every `revocation_refresh` seconds, default 5), take only those a pinned root signed, and refuse the certificate: M's records and requests, a Station's answers, and wrapping, sealing or granting to it. What they read is kept in `sealing.revoked`, so deleting the record does not unrevoke it. `ignore_revocations` in `sealing.trust` (`pin --ignore-revocations`) is the reported weakening. Nothing changes for a Registry with no revocation records; a Station or gateway not upgraded ignores them.

- An Agent may list `models = [...]` beside its `handler`: each is a route of that handler, so a Run takes the model whose account has the most quota left (`balance`), and a quota window that names models counts only for the routes of those. Agents of equal priority are placed by the quota left on the account of their next Run, then in turn (the one used longest ago first); `[placement] spread = false` in the `station` record keeps codename order. `[ops] base` in a Station's `station` record roots its Operations' relative `path`, `config` and `workspace.source`, so one Operation record serves Stations with different file systems. `ai6ctl class-authorizations grant OPERATION CLASS... --target PATTERN --expires-in SECONDS` grants a class authorisation, signed and audited.

- `[providers.claude] initialize_wait_ms` bounds how long the Station waits for Claude Code's answer to `initialize` (default 30000). Claude Code answers only after the user's `SessionStart` hooks have run, so a Station on a busy machine may need more.

- A Run opens a value kept in the Registry only in `global`, its own Operation's scope or a compartment it is read into now (audited before the value opens); a new secret that names an Operation and no scope is that Operation's (`ai6ctl secret put --operation`); removing a value needs the scope's key.

- M signs scope-key records, and secret requests are signed: a Station pins a root (`sealing.trust`, `ai6 secret-trust`), refuses a record that is unsigned, expired, below its newest (term, revision), signed for another revision or signed by a key no root certified, and a revoked or outside Station can no longer forge or roll back a scope key. A request is signed by a certified key (the gateway's, `AI6_EXPORTS_SECRET_REQUESTER`) and a Station checks it before it opens it.

- Secrets are written through the gateway: `ai6ctl secret put|rotate|rotate-key|grant|revoke|remove|list|status` (`POST /v1/user/secrets/requests`, `GET /v1/user/secrets`, `GET /v1/user/secrets/requests/{id}`, `config.manage` or `config.read` on `config:secrets`). The gateway holds no key: it seals each request to the Stations holding the scope's key, and one of them makes the change and answers; a value is read from standard input and appears in no answer, listing or audit record. A secret of the `registry` provider reads from the scope it names (`global` by default, `any` to weaken it), and a Station moves values sealed separately to each Station under the `global` scope key at start.
- Secrets are written through the gateway, from `ai6ctl` and from Outer Office's Roster page (Secrets, "Secret values"; the value goes in a masked box that is emptied when sent): `ai6ctl secret put|rotate|rotate-key|grant|revoke|remove|list|status` (`POST /v1/user/secrets/requests`, `GET /v1/user/secrets`, `GET /v1/user/secrets/requests/{id}`, `config.manage` or `config.read` on `config:secrets`). The gateway holds no key: it seals each request to the Stations holding the scope's key, and one of them makes the change and answers; a value is read from standard input and appears in no answer, listing or audit record. A secret of the `registry` provider reads from the scope it names (`global` by default, `any` to weaken it), and a Station moves values sealed separately to each Station under the `global` scope key at start.

- A `mission` assessment of a Source item may name the Agent `role` its first run takes (`ai6ctl reports assess --role`, `role` on `PUT /v1/reports/{id}/assessment` and on the charge's `assess_report`), checked against the roster's roles, and an Operation's `intake_role` is the role an intake brief takes when nothing names one: the assessment's role, then the queued brief's, then `intake_role`, then none.

- A Station keeps `sealing.marks` beside its sealing key: the newest revision it accepted of each scope key record and value, and the key IDs a scope retired. An older record, or a replaced key put back, is refused as a rollback, so a Station dropped from a scope cannot restore the key it holds. A removed secret leaves a tombstone, so revisions never restart. A rotation wraps to each Station's published key only after it verifies against the pin its grant recorded (the new `pins` field of the `registry` provider), a write that overlaps a rotation is encrypted again under the new key, and a rotation over one that cannot be finished is refused.

- A credential in a `unex` provider configuration (the directory's `bind_password`, an authorizer's or authenticator's token) takes a secret reference, `{ provider = "file", key = "..." }` or `{ secret = "name" }`, read when the provider is built and held in memory only. The fields are the ones a provider's schema marks sensitive and the new `secret_fields` of the `unex` record; no name is assumed. The record shows a literal there as `<redacted>` (a reference as it is), a record written back as shown keeps the stored literal, and the inline-credential weakening names the reference as the fix and no longer counts a reference's own `key`.

- A value of a Run's `env` (a loadout's, an Agent's, a route's or a start request's) may write `${overlay.<name>}`, which becomes the directory that overlay is issued in on the Run's site, so a loadout names a tool of a pinned overlay with no hand-staged path. Naming an overlay the Run is not issued, or leaving it open, refuses the Run, naming the variable and the overlay. `examples/config/loadouts.toml` shows a pinned overlay with one program.

- The exposure preset `strict-except-secrets` applies every restriction but `secrets`: an Operation whose exposed Runs still need tracker writes through leased secrets names it, with no hand-built `restrict` list. `strict` stays the default.

- Fleet secrets use envelope encryption: the `registry` secret provider encrypts a value under a scope key (`global`, `operation:<id>` or `compartment:<id>`, field `scope`), and the key is wrapped once for each Station that may use it, so one write reaches every Station holding a wrap. The `Vault` gains `put_scope_key`, `grant_station`, `revoke_station` (drops the wrap, replaces the key and encrypts the scope's values again), `rotate_scope_key`, `write_value` and `read_value`. Values sealed separately to each Station before are still read.

- `ai6 api-token rotate` replaces the token of the Station's `/internal` API: a new 256-bit value is renamed over the `api-token` file, the old token is refused from the next request, and a running Station follows the file with no restart. It prints the file's path, never the token.

- `ai6ctl audit list [--operation ID | --station ID] [--action PREFIX] [--limit N]` reads the audit log through the gateway, and `GET /v1/user/audit` takes `?action=PREFIX`, applied before the page is cut. A read of a Mission's data through the Station's `/internal` API (the Mission, its Cable inbox and held list) writes an `internal.read` record, actor `station-api`, before it answers; `[api] audit_reads = false` turns that off and is logged as a weakening.

- `ai6ctl issue-proposals show ID --operation G` prints one issue proposal whole (each spec's tracker, title, labels and body, the exposure, findings and outcome) from the new `GET /v1/user/operations/{operation_id}/issue-proposals/{id}` (`mission.read`; another Operation's proposal answers 404), so an approver reads what they approve.

- A handler compacts and clears a live session: `AgentHandler::session_commands` (a new method of the handler kind: every handler plugin is rebuilt, its floor hash moved) says which, and a
  `SessionCommand` message (`compact` with an optional focus, `clear`) sent to a Run's session is a turn that reports
  `compacted` (tokens before and after), `compact_failed` or `cleared` before it completes. Claude Code runs `/compact` and
  `/clear` as user turns in the same process; Codex compacts a thread with `thread/compact/start`; Codex's clear and ACP
  agents' commands are not offered (refused, never sent as words).

- A long conversation is shortened in its running session before a fresh Run replaces it: compact in the warm
  session, then (handler cannot, compaction failed or left it over the size) clear the process and carry on from the
  summary, then a fresh Run. It applies to charges, standing orders' windows, Missions and Moneypenny at a full
  context window, which retries the turn once after the step that worked; the logbook, timeline or notice names the
  step with the tokens before and after. `[harness] compaction` is `in_session` (default), `clear` or `fresh`, a live
  setting; a Run record keeps `compacted_to`, the size a later window counts from.

- A Mission whose Run was taken up again after a Station restart fails instead of finishing done when a core tool
  (`[denials] core_tools`) was refused, and a tracker credential that cannot write (a GitHub classic token without
  `repo`, a GitLab token without `api`, a Jira account without Add Comments) now fails the Station's write check
  and degrades it naming the Source.

- A person asks a charge to run its next turn now: `POST /v1/user/charges/{scope}/wake`, `ai6ctl charges wake SCOPE`, a
  **Run now** button on Outer Office's Charges page and Moneypenny's `propose_charge_wake`. It needs the scope's control (the one
  that acknowledges), is audited as `charge.wake`, and a turn already running is reported rather than doubled; the timer
  is left where it was unless the charge's `wake_restarts_timer` says otherwise.

- A route can be marked `trains_on_input = true` (its source may train on what it is sent), and an Operation or an
  overlay `private = true`. A Run of a private Operation, or carrying a private overlay (or one fetched with secrets), is
  never placed on a marked route, and the route's reason says so. `[harness] os_env` names the platform variables
  (`SystemRoot`, `windir`, `ComSpec`, `PATHEXT` by default) every harness is given from the Station's environment
  unless its `env` sets them, so a Windows harness under strict exposure starts.

- `ai6 config migrate` runs the one-time steps a release's stored records need, with every Station and gateway stopped,
  on the configuration `ai6.cfg` names: a SQL database record by record, a directory of family files in place (comments
  and order kept). Each rewrite is printed with its step's name and a second run changes nothing. The first step,
  `codex-api-key-kind`, renames the account kind `openai-api-key` to `codex-api-key`. Until it has run, a pool that
  still spells the old kind is refused, and the refusal names the step and the command.

- Moneypenny can have a spend bound per turn and per conversation: `[assistant.limits] turn_cost_micro_usd` and
  `conversation_cost_micro_usd`, in millionths of a dollar. By default there is none. A turn past its bound is
  interrupted and she says what it spent; a conversation past its bound refuses its next message with the reason. The
  cost counts retries, and Outer Office shows a conversation's total.

- A Report can hold what AI6 knows: a `memory`, `tradecraft`, `rule` or `contact`, in the new scopes
  `person:ID` and `global` as well as an Operation's, with a one-line `summary`, `topics`, a `revision` a write
  names (refused once the Report has moved on), `updated_by`, the exposure mark a Run that reads it takes, a
  `proposes` change for an Agent's write, the filer Moneypenny writes as, and the state `standing`. The verdict
  `accepted` makes an Agent's proposal stand, or applies it as its target's next revision. Prior revisions are kept up
  to `[registry.limits.reports] versions` (8), a memory forgotten goes with them, and tradecraft, a rule or a contact
  is retired (closed, kept). `reports` searches words, kind, topics, title and scope over title, summary, topics and
  text (FTS5 on SQLite, `tsvector` on PostgreSQL, a scan in the file Registry), filtering what the asker may not read
  before it ranks or counts. The Report tools, the `/v1/reports` routes (`PUT`, `DELETE` and `/versions` too) and
  `ai6ctl reports` take the new fields and filters.

- Outer Office's Reports page is the one place for what AI6 knows: memories, tradecraft, rules and contacts (a person's
  own, everyone's, each Operation's and the guides shipped with the build) are listed beside the Reports with kind and
  topic filters, opened with edit, forget, accept or decline a proposal, and **Override for this deployment** on a built-in
  guide, and every Report downloads as Markdown. The Memory page and its `memory` route are gone; Moneypenny's `open_page`
  takes `reports` with `report_kind` and `topic`.
- Memories are Reports of kind `memory`: Moneypenny's memory of a person, an Operation's and everyone's are read and written
  by `reports`, `read_report`, `file_report` and `forget_report` (hers and an Agent's) and by `/v1/reports`, and Outer
  Office's Memory page reads and writes through those routes. Her starting context lists a person's memory summaries
  from Reports within `[assistant.gateway] memory_context_bytes`.

- The `unex` record's `sign_in_policy` (a `coqui_sign_in_policy` provider, default `coqui_signin_rules`,
  and its configuration) decides which methods a sign-in may use, from where it is made and what it still
  needs, and is checked at start as the authenticators are. With none, each configured method alone is
  enough, from anywhere, as before. `GET /v1/auth/methods` answers the offer for its own request;
  `POST /v1/auth/login` decides the method it was given before any provider is asked or any try is
  counted, so a refused one is `403` and costs its address and name nothing, and asks only the providers
  the offer lists (`AccessProviders::named`); a sign-in keeps the steps it passed
  (`AccessTokenRecord::factors`), and `resume` and `renew` decide again with them, `401` when the policy no
  longer completes them; a page's viewer is decided as `certificate` or `proxy`. Bearer API keys stay
  outside the policy. `GET`, `PUT` and `DELETE /v1/user/access/sign-in` read and change it under
  `access.read` and `access.manage` at `config:access`, audited, and a change is in force at once on the
  gateway that took it and on the others at their next poll, each reading the stored record again under the
  lock a change holds; a policy that cannot be built, or lists a provider that is not configured, offers nothing
  rather than leaving an older one in force. The policy sees the address a reverse proxy gave in the last line of
  `client_address_header` (none when it is missing, never the peer's), and a sign-in record with no steps, other
  than a Station's, signs in once more. A policy that offers no sign-in is accepted:
  the gateway starts, says so, and only API keys work; `ai6ctl access sign-in show|set|clear` with a key holding
  `access.manage` changes it.
- Every Report is a Markdown document: `GET /v1/reports/{id}/document` writes each field but the text as front matter in a fixed
  order (`kind` is the Report's own), and `POST /v1/reports/import` reads it back, filing a new Report or giving a stored one
  its next revision, with the gateway's own keys checked, never trusted. `ai6ctl reports show -o md`, `reports export`,
  `reports import` and `apply -f *.md`; `ai6::directorates::m::report_document::read`.
- The gateway serves a brief, a green ink request, a held brief, a Mission's reviews, a charge's report and a
  Report as documents (`.../missions/{mission}/brief`, `.../green-ink/{id}/document`,
  `.../held-briefs/{key}/document`, `.../reviews/document`, `/v1/user/charges/{scope}/document`,
  `/v1/reports/{id}/document`): `{markdown, references, trackers}`, the Markdown opening with frontmatter the
  gateway writes (never a secret or an environment value) and an author's own frontmatter kept as text under
  `author`. Issue keys and `owner/repo#n` resolve to the Source's address; Mission, Operation and Run IDs become
  `app:` routes only where the reader holds `mission.read`, another Operation through the compartments (audited
  first), and a Mission or Operation reference lists its linked issues and its Sources' boards. `Accept:
  text/markdown` returns the Markdown alone. `[text] document_bytes`, `document_references` and `document_board_wait` of the `unex`
  record bound it.
- A Source provider answers `board_url`, the page where its instance's issues are read as a board (the
  `github`, `gitlab` and `jira` providers derive it from their settings, which also take a `board_url`); the
  Headquarters Station relays it (`SourceRead` `boards`).
- Charges keep their area working. A charge is told of Missions it should look at (`stuck`: a Mission with no
  Run holding it, `verifying`, queued, blocked or held for long, and for M a charge whose lease lapsed or
  whose turn did not run), each once, with thresholds on the charge record (`stuck_run_lost_after`,
  `stuck_verifying_after`, `stuck_queued_after`, `stuck_blocked_after`, `stuck_charge_after`; `none` turns one off).
  The timer carries a health summary of the area, and `wake_every_idle` (default `none`) replaces `wake_every`
  while the area has no open work. Every charge owns its area and fixes what it finds with `board`,
  `settle_mission`, `retry_mission`, `resume_mission`, `cancel_mission`, `wake_charge` and `notify_person`
  (M on all of AI6, a Station's charge on its Station, an Operation's on its Operation); M also decides
  any Operation's verifying Mission. Each act is audited with the charge as the actor before it is taken.

- A Mission can be created with the handle you want: `handle` in the create body, refused `400` when
  malformed and `409` when any Mission ever had it, with no number taken from the Operation's counter.
- `GET /v1/missions/search` finds Missions in the Registry by Operation, Agent, state, handle, ticket and
  words in the brief or outcome, with or without anything published, limited to what the person may read
  (a compartment's crossing audited). `[search]` in the `unex` record sets its page, ceiling, the briefs
  it reads and the longest text.
- An Operation's charge has read-only tools over its own Operation: `search_missions`,
  `mission_record`, `mission_attempts`, `held_briefs`, `mission_timeline` and `operation_approvals`,
  bounded by `[oversight]` in the `station` record.
- A Source can let listed accounts decide green ink with a `/approve` or `/reject REASON` comment on a
  Mission's linked item (`decisions = { approvers = [...] }`, off by default). The decision is audited with
  the comment's ID before it is made, a comment from anyone else is audited as refused, and listing
  approvers is reported as a weakening.
- The `acp` handler has an `abort_wait_ms` setting (5000): how long a Run ended without a close waits for the agent to take its `session/cancel` before the process is ended.
- Outer Office has a Charges page: M's, each Operation's and each Station's charge with its Run's state, Agent and route,
  Station, last wake and what that turn recorded, and for a person with `charge.converse` a live view of the
  Run (history, then streaming; type to it, answer its permission requests, interrupt it where `mission.control`
  or `station.configure` is held, reconnect from the last frame), its decisions and its logbook. A Mission's detail
  has the same live view under `mission.control`. `GET /v1/user/charges` and `/v1/user/charges/{scope}` serve
  it, and Moneypenny can open it (`charges`, with `charge`, `operation_id`, `station_id` and `tab`).
- A person can attach to a charge's live Run, or a Mission's, as to a harness in tmux: with `charge.converse`
  on the charge's scope (`operation:<codename>`, `station:<id>`, or `config:charge` for M's), or
  `mission.control` on the Mission's Operation, `GET /v1/socket/attach` replays the Run's history and then
  streams what it shows (messages, tool calls, plans, permission requests). They type into it as its
  user (a prompt is one turn of the Run's own provider session, queued behind a wake, stamped with who
  sent it, and never a Mission), answer what it asks (several people may be attached and the first
  answer decides), and interrupt it (`mission.control`, or `station.configure` for a Station's or M's
  charge); detaching leaves the Run running. Every attach, detach, prompt, answer and interrupt is
  audited. The Station serves it through the `RunHub` trait. `ai6ctl charge attach SCOPE` and `ai6ctl
  mission attach ID` are line-based clients. Settings: `[attach]` in the `station` and `unex` records.
- The Station's charge is the Chief of Station: one standing Run per Station (`station:<id>`) that keeps
  the Station fit and provides what the Operations ask of it, replacing the Head of Station rounds that an
  `each_station` Sleeper queued as Missions. Its tools are `station_report` (now with each Run's quiet
  time, whether it counts as stalled, and the queue), `file_report`, `tidy_safe_house`,
  `provision_theater`, and two new ones: `surrender_claim` stops a stalled Run and gives its brief back to
  the Registry, and `answer_request` answers an Operation's 00. A Run that makes no progress for the
  charge's `stall_after` (default 1800 seconds; `none` leaves it to the Run's watchdog) is told to the
  charge once.
- An Operation's 00 asks a Station for an Agent, a Theater, an account or capacity with
  `request_resources`; the Station's charge provides it or says why not (busy, not fitted, outside the
  Operation's allowance) and the answer wakes the 00. The Station checks every provision itself, so a
  promise it cannot back is sent as a refusal with its reason; both are audited.
- M's charge watches Source polls: a poll in flight, or none finished past the Source's interval, for
  longer than `poll_frozen_after` (default 600 seconds; `none` never) wakes it, and its `raise_flag` tool
  puts what it finds on M's board as a Report of M's scope.
- Outer Office has a Reports page under Work: one row per Report across the Operations and Stations the
  person reads, filtered by Operation, state, who filed it, classification, kind and priority, with the
  selected Report beside the list (its filer, source reliability, markings, assessment and resolution). A
  person with `mission.control` assesses an open Report (Mission, duplicate, related, no action, awaiting,
  later or decision, with a note, credibility, priority and a judgement) or reopens one, sees the gateway's
  refusal in its own words, and opens a source's standing. A Mission's page lists the Reports it resolves
  and those filed while it ran. `GET /v1/reports` also answers the deployment's `priorities` and
  `classifications`, and Moneypenny's `reports` route links to the page.
- Reports are assessed (`ai6::directorates::registry::assessments`): the Operation's charge
  (`assess_report`, `reopen_report`, and `reports` and `read_report` for it) or a person
  (`PUT /v1/reports/{id}/assessment`, `POST /v1/reports/{id}/reopen`, `ai6ctl reports assess|reopen`)
  assesses an open Report as `mission`, `duplicate`, `related`, `no_action`, `awaiting`, `later` or
  `decision`, sets its credibility and priority, and states a judgement in the probability yardstick's
  words with a confidence. Each assessment is audited first. A Report closes, keeping its resolution, when
  its Mission settles or its `decision` green ink request is signed, and opens again at an `awaiting`
  deadline or `later` time, each audited; a duplicate links both Reports; a handling mark is checked at
  each crossing. A closed Report's outcome counts toward its source's reliability by the `roster`
  record's `reports.rating_*` settings, shown with the Reports behind it
  (`GET /v1/reports/sources/{key}`, `ai6ctl reports source`).
- A Mission can be drafted in Moneypenny's conversation: the card shows the brief to edit and where the
  Mission would run, the same Confirm as any proposal follows, and once queued it shows the Mission's
  state and result and a link that reopens it. A confirmed `propose_mission` settles with a `receipt`
  (`{page, operation_id, mission_id}`, from AI6's answer) and its `opens` then reopens that Mission. The
  empty Missions queue offers New Mission and Draft with Moneypenny for an Operation picked by name.
- Outer Office shows an Operation by its name, its ID when it has none: Stations check in `operation_names`,
  and `GET /v1/user/profile` and `GET /v1/stations` operations carry `name`.
- A Station card opens Settings on that Station, and a Station without the execution role says so there
  instead of a disabled capacity field.

- Outer Office lists the Missions no Session has been recorded for: queued, waiting for a place (with
  placement's reason), retrying a start (its failures and next try, with the reason), a brief no Station
  has taken, and a Mission that failed before it started (with its failure), on Missions and in
  Overview's Upcoming. `GET /v1/missions` and the Mission detail carry them with `pending`; a Station's
  check-in lists the Missions that failed before starting under `failed_starts` and gives a queue entry
  the reason of its last failed start in `waiting`.
- A Mission waiting for a verification decision can be decided from Outer Office's board and table (the
  Mission menu: Verify done, Redispatch, Verify failed, each with a required reason), and its page
  takes the verdict beside the decision and says what deciding needs when the person lacks
  `mission.verify`.

- People are shown by name. The gateway keeps what the directory said of each person who signs in (the
  Registry's `principals`, within `[registry.limits.principals]`) and names them: the audit carries
  `actor_name`, `POST /v1/user/principals` resolves IDs, `GET /v1/user/principals?q=` finds people and
  groups by name, and a page's classification bar says "for you" to its owner. Outer Office shows a
  person's name with their ID on hover (an ID never seen stays as it is, muted), lists the people who
  signed in under Access > Accounts, and finds a person or group by name when a rule's subject is typed.
- Outer Office's collection pages are tables with sortable columns, filter chips that hold several
  values, a quick search on `/`, compact or comfortable rows, cards on a narrow window, keyboard
  navigation and selection with bulk actions; the view is in the link (`sort`, `order`, `text` and each
  facet). Audit, Timeline, Agents, Account Pools, Sessions, Missions and the Access rules and accounts
  are on it; with All Operations an Agent or a pool account read in several Operations is one row
  naming them. Missions hide the reviewers' turns unless the link says `reviews=show`, and cancel,
  retry or resume the selected ones. Every action the access kinds define has words in "Your access".

- Providers are reported with the schema and form of their configuration. Every Station publishes, at
  check-in, each provider it has loaded of any kind (`providers`, bounded by `[scheduler]
  provider_catalog_bytes`, 512 KiB by default; past it the schemas and forms are left out and each
  entry keeps its digest), and Universal Exports reports its own. `GET /v1/user/stations/{id}/providers`
  and `GET /v1/user/providers` (with `?kind=`) answer them. A field that picks a provider is a choice of
  the providers the hosts report for its kind, with the chosen provider's settings drawn from its own
  schema and form beside it, in Outer Office's Agent and Theater forms; a write whose settings are not
  the chosen provider's is refused, naming the provider and the key.
- A provider library a Station found and did not load can be approved from Outer Office. Under
  `strict` a Station lists, at check-in, each library no `plugin` record accepts (`found_libraries`:
  file, digest, declared kinds, signer; at most `[scheduler] found_libraries`, 64 by default), read
  without running it. `GET /v1/user/stations/{id}/libraries` answers them and `POST
  /v1/user/stations/{id}/libraries/approve` writes that Station's own `plugin` record, a pin of the
  reported bytes or a trust of the publisher that signed them, held until sent with `confirm` and
  audited `plugin.approve`. The new action `plugin.manage` on `config:plugin` is in no built-in role
  but `chief`, and every other write to the `plugin` family through the gateway needs it too. A
  publisher trust is offered only for a key a `plugin` record names, and a confirmation has to carry
  the key and the record revision its preview returned. The gateway takes no library bytes.
- Outer Office edits Theaters, loadouts, sandbox profiles, MCP servers, overlays, secrets, secret
  providers and account pools in the schema-drawn record form, on the Roster page, under
  `config.read` and `config.manage` on each family.
- Outer Office edits every other family in the same form: the Station's runtime settings (`station`,
  route `station`, under `config.read` and `config.manage` on `config:station`), provider library pins
  (`plugins`), the TLS policy (`tls`) and the Cable relay (`cables`); the trust-root ones keep their own
  action and a confirmation of what a change loosens. An Operation's `sources` are drawn as one form
  per Source instance, with the chosen provider's own settings beside the instance's keys. The Station
  Settings tab links to the Station's own and the global `station` record.
- Outer Office shows which records a Station has of its own: a station-scoped family on the Roster page
  has a scope (global defaults, or one Station with how many records it holds of its own), a record
  is added, edited and removed in that scope, and a banner says how many Stations run the revision, which
  wait for a restart and which refused it, with the reason. A Station's card shows the same as a chip,
  and an amber chip when one of its Theaters reports a setting looser than its default.
- The record editor narrows a large form: a search over the names and help of settings, "modified
  only" with a count and a way back to the default for each setting, a chip for each section that
  folds it away and counts what it holds modified, a key-by-key review of what a save changes (and the
  record as configuration), and searchable pickers for fields that name other records.

- API keys beside people's sign-in. The `unex` record's `authenticators` is an ordered list of
  `{provider, config}` in place of `authenticator` and `authenticator_config`; each credential goes to
  the provider that claims it (a bearer key to the key provider, a name and a password to the others in
  order), and adding a provider is stored without a confirmation. People make, list and revoke their own
  keys (`POST`, `GET` and `DELETE /v1/user/keys`, `ai6ctl keys create|list|revoke`, the Keys section of
  Outer Office's profile). A key acts as its person, narrowed to the `ACTION@SCOPE` pairs named at
  creation, and is judged again at every use; it has an optional expiry (`[unex] key_ttl`, 90 days by
  default) and a recorded last use, is shown once, and is in no log or audit record. Service accounts
  stay available under `account.manage`.

- Run tool instructions direct Agents to post linked-issue comments through `issue_comment` or an
  AI6 skill that calls it. The Station sends them using the Source's tracker identity.

- An Operation can enable a publisher Agent for issue comments and questions through
  `[operation.ID.issues.publisher]`. An answer-only Run receives the draft, cover identity, tone
  and formatting instructions. The Station posts the replacement or records the refusal reason,
  keeps both versions in the outbox and audits their digests on the Mission timeline. Unavailable
  publishers leave drafts waiting. Omitting the setting sends posts directly.

- Pool accounts' usage is read when something asks, never on a timer. Handlers report their usage (`AgentHandler::usage_support` and `usage`,
  with the buckets of `coqui-acp`'s usage model): Codex through `account/rateLimits/read`, Antigravity through
  agy's loopback quota (a running Session's, else a private `agy acp` with an empty session), Claude Code and
  the `acp` handler from turns only, and a Claude Code or Codex account also through its harness's account provider
  (`account_usage::read_limits`: one request with the account's own credential to the provider's own endpoint, no
  program started), which gives a Claude account its plan windows with no turn. A person asks with `ai6ctl pools usage`,
  Outer Office's **Read usage now** or
  `POST /v1/user/operations/{id}/pools/{pool}/{account}/usage` (`pool.read`; the ask waits in the Registry as
  `AccountState::usage_request` for a Station holding the account, and the board's `usage_read` shows how it went);
  an Agent asks with `check_quota`, which answers its own account's windows; and a Run about to be given an account,
  a Mission about to choose a route, a Run that ends at a limit and a renewed login each read the account. A reading
  is kept for `[roster.usage] keep` seconds (60), and one is made at a time per account, so a burst of asks reaches
  the provider once; what is read goes to the account's quota like a Run's report. For a limited account, room in the
  buckets covering a parked Mission's models frees the account and resumes it, and a reset moved later re-parks it.
  A refusal's stated `retry-after` parks a Mission ahead of the Operation's fallback. The Account Pools page and
  `ai6ctl pools` show the models a window covers and when it was read.

### Fixed

- Moneypenny's `compartments` tool answered nothing: its one route's answer was filed under a name the tool did not read.
- The Station keeps tracker credentials out of Run environments and loadout leases, including credentials configured for other Operations. Linked-issue tools mask tracker credentials in their replies.

- An open Moneypenny conversation survives a gateway roll. A message sent as the socket dies is sent once more when the conversation is ready again and does not show it, and a conversation the restarted gateway takes back from its log shows a turn that was in flight as ended with the notice "The gateway restarted during this turn." instead of leaving it waiting; the next message mints fresh tools.

- A person is shown as `Given M. Surname`, not the directory's raw display string. When the directory supplies `givenName` and `sn` (and `initials`), the gateway composes the name for the profile, the principals the Registry keeps, the picker and Moneypenny, and sends `initials` (first letter of each) for the avatar; without them it shows the display name as before, and Outer Office derives the letters from it. A directory that gives `Surname, Given M` no longer shows the wrong initials.

- The Outer Office web build serves at any mount path: `index.html` no longer carries a `<base href>` fixed by `flutter build web --base-href`, and `oo_base.js` sets the base to the directory the page was loaded from, so one build works at `/` and under a prefix without a rebuild. A mount path must end in a slash (a proxy redirects one without).

- A `done` a person disputed (or failed in verification) no longer counts towards a promotion: M counts each such Run as failed, for the Missions count, the failure rate and the brief it files, until a `confirmed` verdict restores it. Moneypenny's routes and Outer Office accept the `held` Mission state, a Green Ink route takes `tab=expired`, and the Overview's Missions tile links to held Missions too.

- A Run whose Theater is remote and whose harness is Claude Code no longer sends its first message before the hook that turns its shell to the Theater is in force. The message is held until the plugin's start hook reports; if it does not within `[theater_tools] take_over_wait` (30 seconds; `none` waits as long as it takes) the Run does not start, and a Run never goes on without the take-over. A tool the harness calls before the hook is in force ends the start, a Claude Code older than the hook's minimum (2.1.295) is refused, and a resumed Run holds its message the same way.

- Vetting no longer holds every issue made from a template: a hidden HTML comment that the Source's own issue templates carry (GitHub `.github/ISSUE_TEMPLATE/*.md` and `ISSUE_TEMPLATE.md`, GitLab `.gitlab/issue_templates/*.md`, read through the new `Source::issue_templates` and remembered for `[vetting] template_age`) or that matches the instance's `allowed_hidden` regular expressions passes; any other comment still holds the brief. A refused Q Branch loadout names its reason in every case (the table or list at fault, never a value), and a toml shape error says so.

- Claude Code is started with a Run's standing context in a file, not on the command line: a charge's logbook can hold 200 KB, and on Windows a command line over 32,767 characters is refused, so the Station's own charge failed every turn with "The filename or extension is too long (os error 206)". The file, `--append-system-prompt-file`, is in a directory of the Run's own that only its owner may read and that goes with the Run.

- The attention summary and `GET /v1/user/reports/unassessed` list only the open Reports the person may assess (reads the scope, holds `mission.control` on the Operation or `station.configure` on a Station or M, and reads the content), so no item says "You are not read in to its content" and sits there for good.

- The Report an approval that lapsed unspent raises names when it was approved and when it was valid until.

- A Report an Agent files above its Operation charge Agent's clearance, or in a compartment that charge is not read in to, is refused at filing, naming the highest classification the charge may read, instead of being stored where no one could assess it.

- A green ink request is refused when it is filed if its target names no decidable object: a `merge` that is not `PR N`, `PR OWNER/REPO#N` or a pull or merge request URL, a `release`, `push` or `delete` with no ref or tag name (or one with whitespace), an `issue-close`, `issue-assign` or `issue-comment` that is not `TRACKER:ITEM`. `[approvals] validate_targets = false` lifts it and is logged as a weakening.

- A Mission whose Agent declares a loadout that this Station has not loaded waits, naming the Agent and the missing
  part (catalog, loadout, secret or overlay), instead of starting a Run with no credential and no tool environment.

- A denial the green-ink hook forms itself (a command it cannot name, a Station it cannot reach, no Station to ask)
  says that no request was filed, and a gate check the Station cannot answer is journaled.

- A deliverable probe that fails is kept on the Run as failed evidence and clears the probe request, and the probe
  route answers a Registry failure as unavailable, not a bare 500.

- A brief still claimed by a Mission that ended on this Station is filed by the intake pass, and a verdict on a closed
  Run whose claiming Station is dark files the claim.

- A green ink note or reason that is too long (or holds a control character) is refused with the bound it broke ("the note must be 1 to 1024 characters ...", or the store's byte bound) instead of a bare 400, and `ai6ctl` prints a 400's reason where it said "a value is out of bounds"; `--note` help and `docs/operations.md` state both bounds.

- `ai6ctl held-briefs` says in its help, and a refused list says in its error, that listing needs `mission.create` on the Operation and `mission.read` is not enough.

- A request made with an API key to a route that needs the person's own sign-in (`/v1/user/keys`, Moneypenny) is refused with 403 and the reason, "an API key cannot do this; sign in with a password or a sign-in token", where it was a bare "request is not authorized"; the account, key, sign-in and second-factor routes answer every refusal as `{"error": TEXT}`, so `ai6ctl` shows the reason of a 401, 403 or 404 as it does a 400.

- A Claude Code Run held to reading until its plan passes reads only under its working directory (`Read(/**)`); an
  answer-only Claude Run loads no `CLAUDE.md`, the user's own included, and an answer-only Codex thread reads no
  `AGENTS.md` of the checkout; a Codex thread held to `desk` is told it has no tool that reads a file. A login a Run
  writes back that names another account than the sealed one is refused and the Registry's copy put back. A verified
  plugin copy that changed between the check and the load is not loaded, and the verified directory is the Station
  user's alone on Unix.

### Removed

- `claude_mcp_config`: a loadout's servers reach every handler through `LoadoutCatalog::run_loadout` and `AgentStart::loadout` instead.

- Moneypenny's own skill catalog: the `[assistant.skills.<name>]` tables (`path`, `pin`), `skills_unpinned`, `SkillEntry` and `ai6 assistant pin-skill`. A skill is issued as an overlay's is: her `skills` list (`[assistant] skills`, and a group's or person's narrowing) names `overlay/skill`, the Station fetches the overlay against its pin and installs only `skills/<skill>/`, and none of the overlay's `bin/`, `lib/`, rules or environment reaches her. A deployed `[assistant.skills]` entry is moved by hand into an `[overlay.<name>]` record with its pin (`ai6 overlay pin DIR`), and the list names `overlay/skill`. The app's `/` menu names each skill with its overlay, since the gateway holds no overlay to read a description from.
- The memory store: the `memories` record family (`ai6_memories`, `ai6_memories_search`, `ai6_memory_versions`,
  `ai6_memory_proposals`), `[registry.limits.memories]` (the Report limits in `[registry.limits.reports]` replace it),
  the `memory_search`, `memory_read`, `memory_write` and `memory_forget` tools, `/v1/user/memories`,
  `/v1/user/assistant/memory`, `ai6ctl memories` and `docs/memories.md` (its content is in `docs/reports.md`). The
  `memory.write` and `assistant.memory.admin` actions stay. A deployed PostgreSQL database moves its rows once with
  a script, backup first.

### Changed

- Moneypenny's network is `denied` unless set: the default of `[assistant] network`, of `NetworkPolicy` and of `AssistantNetwork` was `limited`, which with no host already reached nothing, so a default deployment behaves as before, and a deployment that lists `allowed_hosts` must now also choose `limited`, reported as a weakening with `open`. A group or person table asking for `limited` under the default is refused naming the key.
- A harness login kept in the Registry is sealed only to the key a Station's certificate names, as a scope key is (`pools add`, `add-station`, a renewal); a Station with no certificate is refused, saying so, unless `uncertified_stations` in `sealing.trust` takes published keys, which is reported as a weakening.
- A Theater's commands, files and terminals come from the shared `agentic-host` crates and its tools from `coqui-acp-env`, and AI6 holds no exec or file code of its own. The `local`, `ssh`, `adb`, `container` and `qemu` transport crates, the transport kit (`ai6::directorates::q::transport::kit`), the `ai6_transport` kind and `ai6-process-tree` are deleted: the providers are `native` (the Station's own machine, which replaces `local`), `ssh`, `adb`, `container`, `qemu` and, on Windows, `wsl`, linked into `ai6` (feature `host-providers`, part of `daemon`), and a process tree is ended by `agentic-host-process`. `Transport` is a plain Rust trait over them; the host kinds (`host_exec`, `host_files`, `host_terminal`) are what a library may offer. A Theater's paths are absolute, a file is replaced atomically where its source can, a command's whole process tree is ended at its timeout, and the ssh host key is checked against `known_hosts` when none is pinned. The reverse forward and the host's system come from the ssh connection (`bohio-provider-ssh`); `adb` and the other providers no longer forward. The `reader_grace_ms` setting of the `ephemeral-container` provider is gone, and its container is reached through the built-in `container` provider.
- Remote-hands mode serves the Theater's environment in the way each harness takes best. The tools are `coqui-acp-env`'s and replace `theater_run`, `theater_read`, `theater_write` and `theater_list`: `exec`, `fs_read`, `fs_write`, `edit`, `apply_patch` and `fs_list`, each put to green ink as the environment's call policy (the whole command, program and arguments, for `exec`). Codex works through its own exec-server environment (`AI6_THEATER_EXEC_*`), and Claude Code keeps its shell, which a plugin's hook (`ai6 hook-forward`, `AI6_THEATER_PLUGIN_DIR`) runs on the Theater; both keep the tools for what they do not carry, and a Run at `desk` or `read` clearance, a review and a plan stage get the tools only.
- coqui-acp and coqui-acp-env are pinned at `40102daa`, agentic-host at `d7d79d70` and coqui-a2a at `6d1d7e54`; a Theater's environment is agentic-host's `Composed` over its sources.

- `coqui-acp-bridge` comes from `agentic-peer` (the relay of `ai6 theater dial`), and the other `coqui-acp` crates are at the revision that no longer carries it. The home of the peer identity and trust store the relay and `ai6 theater dial` use is `AGENTIC_PEER_HOME` (was `COQUI_AGENTIC_PEER_HOME`) and its default directory `agentic-peer` (was `coqui-agentic-peer`), with no fallback: move an existing directory and rename the variable by hand.

- Which account of a pool, or which route of an Agent, takes a Run is decided by `coqui-acp-pool`: AI6 keeps the pool
  records, the claims and limits in the Registry, the scoping to Operations and the reads of each window, and hands the
  crate the state of one choice. `headroom`, `round_robin` (the least recently used, from state the Stations share) and
  `priority` pick the same member for the same state as before, and ties go to the member listed first.

- A limit says its kind (a usage quota, a rate limit, credit, a context window) and whether the work can go on with another
  account, as coqui-acp reports it; one that cannot ends the turn as a failure, and a conversation that fills its model's
  context window starts over in a fresh session. The Claude Code and Codex handlers read a limit through the drivers'
  `limit_of_line` and `limit_of_message`, and the `acp` handler takes the limit an agent states in its refusal's `_meta`
  before it reads the words. The gateway tells the sign-in policy which browsers it found itself (its own pages, the public
  origin, a same-origin fetch), since coqui-access now treats any other claim of a client kind as one that can only add steps.

- Outer Office builds with the Flutter commit Canoa uses (`3.51.0-1.0.pre-291`, Dart `3.15.0-173.0.dev`), taken from
  Boriken Dev's scanner-clean mirror of Flutter rather than `flutter/flutter`; `sdk.lock` gains `flutter-upstream`, the
  `flutter/flutter` commit whose engine the web build names.

- Account kinds are the ids Claude Code's and Codex's account providers give them, and what applying one does is
  those providers' (`coqui_acp_claude::accounts::apply`, `coqui_acp_codex::accounts::apply_with`). `AccountKind::OpenaiApiKey`
  (`openai-api-key`) is `CodexApiKey` (`codex-api-key`); `ai6 config migrate` renames every stored one, once (the
  step `codex-api-key-kind`; see "Added"), and a `pool` record that still spells the old kind is refused, the
  refusal naming the step. The
  environment kinds, a `config-dir` of handler `claude` or `codex` (the harness runs on the directory as it is, nothing
  is written there) and the Codex key or token login (`CommandLogin`, now `accounts::apply_with` run on the home) go through
  `apply`; an account with its own `env`, a `config-dir` of another handler and a `harness-login` are set by AI6 alone.
  `CREDENTIAL_VARIABLES` is derived from the providers' catalogs: their secret variables (now also `CODEX_API_KEY`,
  the Bedrock, Foundry and AWS keys and tokens, and the client key of Claude Code) and the directories their logins are
  kept in. An endpoint, a cloud-provider switch, a region or a profile is not among them: a loadout's `env` may still
  set one and a pooled Run keeps the one its Agent's environment sets. `AccountKind::env`, `login_flag` and the
  `CREDENTIAL_VARIABLES` slice are gone; `CREDENTIAL_VARIABLES` is a `LazyLock<Vec<String>>`. `ai6` depends on
  `coqui-acp-claude`, `coqui-acp-codex` and `coqui-acp-harness` with no feature on.

- A sealed Claude Code or Codex login (`files` naming `.claude/.credentials.json` or `.codex/auth.json`) is renewed by
  that harness's account provider (`coqui-acp-claude`, `coqui-acp-codex`, at coqui-acp `b81c78a`) instead of a
  `renew_command`, which those two logins no longer take (the load refuses one, naming the provider). The provider
  renews only inside the harness's own window, answers a lost login as a refusal the round marks failed, and the round
  reads the files back as before. `LoginRenewer` gains `can_renew`, and `assign_renewals` takes the renewer, so a login
  the Station can renew without a command is not reported as one that may lapse. Other harnesses keep `renew_command`.

- The Claude Code handler starts and runs Claude Code through `coqui-acp-claude` (its stream-json
  session, control requests, interrupt and exit) on the Station's terminal, instead of its own stream
  code. A Run now asks Claude Code to `initialize` before its first message, which Claude Code answers
  with no model turn; a Claude Code that ends before it answers still starts a Run, which ends with the
  `failed` event naming how it ended.

- The Codex handler starts and runs the app server through `coqui-acp-codex` (its session, requests,
  approvals, interrupt, steer and exit) on the Station's terminal, instead of its own JSON-RPC code. A turn
  now waits for the app server to accept it, so a refused turn fails `send_message`; `interrupt` names the
  running turn; a question that is not a command or file approval is reported to the app server as
  unanswered rather than left open, and a request the driver does not take is answered `-32601`.

- Outer Office: Moneypenny's chat, its web pop-out and the view of a Run a person talks to are drawn with
  the shared chat widgets of `coqui_acp_chat_ui` (the transcript, the composer with its `/` list, the cards),
  with the colours of each of the six themes as a `ChatLook`. Her views, proposals, page and navigation
  cards, "Sources checked" row and avatar are renderers passed to the package. Her `/` list is keyboard
  driven as before and lists names that start with the word before those that hold it; the composer offers
  Stop and no Send while she answers; a Run's permission request is the shared card, which says who
  answered once someone did. A document's Markdown is drawn by the shared chat's Markdown, with the
  references Universal Exports resolved as one of its syntaxes, and its frontmatter is split and read by the
  Agent Overlay Specification's rule, which refuses YAML tags, anchors, aliases and merge keys, so a document
  of aliases cannot grow in memory; the app's own Markdown parser is gone.
- A Sleeper has no `each_station` (one brief per Station per window); the Chief of Station's charge is
  woken instead. Removing it changes every Sleeper's fingerprint, so each stored authorization must be
  given again, and an Operation record that still sets `each_station` is refused. Gone with it:
  `ai6::HEAD_OF_STATION_ROLE`, `ai6::is_head_of_station_role` (a brief or a proposal may name any role),
  `sleeper_brief`'s and `SleeperStore::fire_sleeper`'s per-Station parameter, the Station argument of
  `MissionEntry::sleeper` and `MissionEntry::standing`, and the `station:logbook` exposure source.
- Missions' state filters that no Mission is in are left out until one is.
- A Session is a Run, a watch is a charge, and a Mission's attempt is its next Run. The word Session stays only
  where another protocol or product owns it: ACP's `sessionId`, the Claude Code and Codex CLIs' own session ids,
  a person's sign-in session and its cookie, MCP's `Mcp-Session-Id`. A Run has one UUID AI6 makes (`id`) and
  keeps the harness's own id apart as `provider_id`; a Mission's runs are `<handle>.<n>`, the run's counter is
  its `number`, and a Mission's history lists them. The names change in the Rust API, the Registry's tables and
  files, DipTel's frames, the gateway's routes (`/v1/station/runs`, `/v1/user/operations/{id}/runs`,
  `/v1/user/roster/charges`), the access actions (`run.read`, `run.input`, ...), `[charge.<scope>]`, the
  `charge` record family, `ai6ctl`, Outer Office and the docs. `ai6ctl exec <MISSION|RUN>` starts a Mission's
  next Run or resumes a Run that ran. A deployed database is moved once by a script that refuses a second run.
- The coqui crates are on one revision set built on coqui-builder (guatiao, the peer family, coqui-access,
  coqui-acp, coqui-agentic-peer and coqui-a2a). The Station TLS policy and the access providers' settings
  read a no-bound as `none` (`null` is a key that is not given) and a duration as `30`, `30s` or `250ms`
  (never `[secs, nanos]`); a `tls_weakened` entry prints its values as `Type(text)`, for example
  `tls_versions = [TlsVersion(1.3)] (default [TlsVersion(1.2), TlsVersion(1.3)])`.
- Overlays are read by the shared `coqui-aos` crate (reading, validating, composing, the environment and the
  tree digest); AI6 keeps fetching, the store, Theaters and the refusal of hooks. An overlay whose manifest is
  `OVERLAY.md` is read, its body being its context; a manifest or `SKILL.md` front matter is read as AOS reads
  any (no YAML tag, anchor, alias or merge key); a refusal reads `class: subject at line N column M`; and
  `[overlays] files` counts directories with files. Every vector of the specification's eight files passes.

- A sign-in lasts while it is used: `[gateway] session_idle` (thirty minutes) ends one that is not renewed, each
  `POST /v1/auth/renew` moves the idle deadline on and answers `idle_ends_at`, and `session_max` is unset by
  default, so there is no fixed twelve-hour cut. The session cookie follows the same rules.
- Records of the configuration provider are managed by `ai6ctl`, through Universal Exports, as `kubectl`
  does: `ai6ctl get KIND [KEY] [FIELD] [-o cfg|toml|json|yaml]`, `apply -f FILE|DIR|-` (any
  documents, each with any kinds' tables, read by extension or first line; all or none; `--dry-run`),
  `edit`, `set FIELD=VALUE` (read by the field's schema type), `unset`, `delete` (refused while another
  record names it) and `api-resources`, with `--station ID` for a Station's own records and
  `--if-revision`. The gateway gains `POST /v1/user/resources/apply` and `GET /v1/user/resources`;
  `/v1/user/roster/{kind}` takes a family's name as well as its plural, refuses a delete another
  record names (`?force=true` goes anyway) and refuses a person naming the family. The `theater`,
  `loadout`, `sandbox`, `mcp`, `overlay`, `secret`, `secret_provider` and `pool` families, and the trust-root `plugin`, `tls`, `cables` and `unex`, are served
  under `config.read` and `config.manage` on `config:<family>`; a trust-root record that loosens what is in
  force is held back with its weakenings until sent again with `confirm` (`ai6ctl -y`).
- `ai6 config import`, `show`, `rm` and `export` are gone, with `config::export` and
  `config::family_document`; `ai6 config` keeps `schema`, `path` and `public`. A first install starts
  on an empty database, the bootstrap's `chief` holds every action and loads the rest with `ai6ctl
  apply`.
- `[scheduler] retry_delay` is now `retry_backoff` (5 seconds): each further failed start of a
  Mission doubles the wait, up to the new `retry_backoff_max` (600 seconds). Neither has a floor.

### Fixed

- A Run lost with its Station reported `working` for ever, a Run a redispatch replaced kept reporting `verifying`,
  and a settled Mission left its earlier Runs reporting `verifying`. A lost Run now reports its Mission queued
  until `on_lost` files it failed, and the results of every closed Run of a settled Mission end.

- A remote-hands command could not run longer than a minute: the harness's MCP client gave up on
  `theater_run` first (Claude Code and Codex wait 60 s, Antigravity 180 s). The Station now tells the
  handler the longest call, `[theater_tools] max_timeout` plus 30 s, and each sets its harness to wait
  that long.

- Verify, verdict, probe and the Mission controls answered 404 for an Operation bound to a remote
  Theater or with no local checkout: the gateway only knew Operations a Station holds a checkout of.
  A Station's check-in now also lists the Operations it may place a Mission of (`runnable_operations`),
  and the gateway accepts those.
- A Mission waiting for a decision (verifying, held, or blocked with its harness closed) no longer takes
  up a place in its Station's capacity: with `max_concurrent_missions = 1` the Station starts the next
  Mission instead of waiting for someone to decide the first.
- That held only when the Station holding the waiting Mission placed the next one: another Station
  placing work there still counted it. A Station's check-in now names its waiting Missions
  (`waiting_missions`), and every Station leaves them out of its load.
- Outer Office shows the held briefs, green ink requests and Mission proposals the Operations that answered
  returned, and names the Operations that could not be read and why (not found, refused or unreachable),
  instead of "could not be read" for the whole section; an Operation the account may not read is left out
  quietly. The Agents page keeps its table as the main content, with the scorecards under one collapsed
  "Scorecards" heading.

- The Mission board no longer forgets ended and verifying Sessions when the gateway restarts. It reads
  the Registry's Session records (state, reason, Station, exposure) and lays the lifecycle frames
  received since over them; `[gateway] board_sessions` bounds how many recorded Sessions it lists, the
  most recently updated first.
- An overlay with an `OVERLAY.md` body and a root `CONTEXT.md` delivers the body only: a Session's
  delivery reports `context-ignored` naming `CONTEXT.md`, and a `[harness.<id>] context` hint naming it
  is dropped too instead of delivering it beside the body.
- `ai6 serve` no longer exits when its Registry or configuration provider cannot be reached at start
  (a host name that does not resolve, a refused or dropped connection, a server still starting): it says
  why, waits and tries again, with the waits and the time to give up set by `[provider] retry_first`,
  `retry_factor`, `retry_longest` and `retry_for` (default: keep trying until it opens). A malformed
  location, a certificate that does not verify and a wrong password still exit at once.
- A Station checks a queued Mission against the Registry when it starts and before each retry: a brief
  filed, put back in the queue, held or claimed by another Station drops the entry (once, on the
  timeline). A working Mission found at restart is settled instead of resumed when its brief ended or
  its Session record is gone ("Session lost at restart"). A start that cannot succeed (no checkout
  path, a safe house provider that is missing, a safe house that cannot be opened) fails the brief
  once with its reason instead of looping.

- `GET /v1/user/profile` reads its Operation and Station actions from `ai6::OPERATION_ACTIONS` and the new
  `ai6::STATION_ACTIONS` instead of a list of its own, which left out `mission.review` (so Outer Office
  never offered the overrule), `session.context` and the `issue.*` actions. The lists are in catalog order.

### Added
- Outer Office has a **Quartermaster** group in its rail (one `OoRailGroup` entry) holding **Loadouts**, **Overlays**, **MCP Servers** and the Account Pools page, which moved out of People and policy. Each page lists its records with Add, Edit and Remove through the roster's record editor (a form from `record_forms.json`, no second one), at `#/loadouts`, `#/overlays` and `#/mcp_servers`, each taking `key`. A loadout shows its sandbox, MCP servers, overlays and secret names; an overlay its source or path, pin, the loadouts and Operations that issue it and, from each Station's check-in (`GET /v1/user/overlays`), the digest, skills and what it holds; an MCP server its command, the loadouts that issue it and a **List tools** button (`POST /v1/user/mcp/{name}/tools`) that draws the tools a Station lists, as plain text, or the reason it could not. The pages read through a small interface (`lib/quartermaster/quartermaster_api.dart`) and the web build does all of it. Moneypenny's `navigate` takes the three new pages.


- Outer Office on the web: Moneypenny's Pop out opens her chat in a browser window of its own, a second copy
  of the app on the same conversation, draft and theme (a `BroadcastChannel` between the two pages). A
  blocked pop-up says so; closing or reloading either page brings the chat back. `docs/assistant.md`.
- Moneypenny's `/` commands: the composer's menu lists her skills and what her harness announced
  (`GET /v1/user/moneypenny/commands`, `EVENT_COMMANDS`, `ai6::AssistantCommand`,
  `skill_summary`); `/name args` runs a skill of hers, and an unknown name goes as text with a notice.
- `ai6ctl mission settle HANDLE --reason`, `ai6ctl station queue list|drop|reload STATION [ENTRY]` and
  `ai6ctl sleeper disable|enable OPERATION NAME`. A Sleeper that is disabled mints nothing, keeps its
  definition and authorization, and keeps being disabled when authorized again. A standing Sleeper
  authorized again after an edit briefs its next window anew and says so on the timeline
  (`sleeper`, `revised`). A Station asking for its controls after a restart is handed again the ones
  it took and never reported on.
- Watches: a standing Session per scope (`m`, `operation:<codename>`, `station:<id>`), configured
  as `[watch.<scope>]` (the `watch` family: `agent`, `operation`, `wake_every`,
  `max_turns_per_hour`, `max_events_per_turn`, `max_waiting_events`, `turn_timeout`, `lease`). The
  scope's Station claims it like a Session's lease (M's on the Headquarters Station, an Operation's
  on a Station it allows, a Station's on itself), takes it over when the holder goes dark, keeps
  one provider Session and resumes it, and starts a fresh one with the watch's logbook when the
  resume fails. It wakes for a Mission entering `verifying`, a Cable to its Agent, a quarantine or
  a dark Station, a control (`WatchStore::request_watch_wake`) and a timer, one turn per wake, with
  hourly turn and waiting-event quotas. A Station's watch has `station_report` and `file_report`.
  A watch is no Mission, brief or placement. Its record is the `WatchStore` family (SQL table
  `ai6_watches`, bounded by `[registry.limits.watches]`). `docs/watches.md`.
- Reports: one Registry record for what is observed (`ai6::directorates::registry::reports`, both
  backends), scoped to an Operation, a Station or M, with its filer and sub-source, links to Missions,
  Reports, decisions and evidence, a state, credibility `1` to `6` (`1` only with a corroborating
  link), a source reliability `A` to `F` (`F` when new), a priority and deadline, and markings: a
  classification and handling mark from the `roster` record's `[roster.reports]` lists, compartments
  and a tearline.
  Reading the content needs the scope's read, being read in to each compartment and a clearance at
  or above the classification (clearance records in the Registry, granted and revoked live through
  `/v1/reports/clearances` and `ai6ctl reports clearance`, each audited), for people and Agents
  alike; a link shows only the ID
  and markings. Every Agent's Session has `file_report`, `reports` and `read_report`, rate limited per
  Session and per scope; the Head of Station's round report is also a Station Report. People file,
  list, show and remark them through `/v1/reports` and `GET /v1/missions/{id}/reports`, and with
  `ai6ctl reports file|list|show`. Filing creates no Mission or brief.
- Outer Office: the Missions board counts `verifying` Missions as waiting for a decision, and such a
  Mission's page shows its deliverables with their probe evidence and the final report, and lets a person
  with `mission.verify` probe again and decide done, redispatch (with an amendment) or failed.
- Liaison: A2A 1.0 as the wire format of Cables, in Universal Exports. A configured peer
  (`[unex.liaison.peer.<name>]`: its link key `id`, the `principal` it acts as, its `addressees`)
  reaches AI6 on a proven coqui-agentic-peer link (`[unex.liaison] listen`, the `a2a/1` binding of
  coqui-a2a) or on the gateway's A2A JSON-RPC binding (`POST /v1/a2a`, signed in as its principal).
  Its message is a Cable from `a2a:<peer>` to one Agent or an Operation's role, through the relay
  with its grants, quotas, lifetime and audit, under the principal's `cable.send`; the reply Cable
  is the A2A answer. Nothing becomes a Mission or brief, and nothing is kept but Cables: a Task is
  the peer's Cable and its context the conversation. A context stays with the Session that took its
  first message, then the Agent's next Session (`CableSendRequest::with_affinity`,
  `CableRecipient::taken_by`). A Cable to `a2a:<peer>` or `a2a:<peer>/<addressee>` is sent to the
  peer over A2A, on its link or by dialing its `url`, and its answer comes back as a reply.
  `CableRelay::withdraw` and `CableState::Withdrawn` back `CancelTask`;
  `CableStore::cables_from` lists one sender's Cables, and `update_cable_delivery` takes the
  Session that took a delivery. Every call is audited (`liaison.*`).
- A Session that ends done no longer settles its Mission: a Mission of an Operation is `verifying` until a
  decision, never by itself, whether or not it declares anything to check. What it is to deliver is declared
  by its role (`deliverables = [...]`) and its brief (`ai6ctl missions create --deliverable`), each `kind`
  or `kind:target` (`branch`, `commit_on`, `comment`, `artifact`, `approval`, `file`). The Station gives
  read-only probes of them, each with a timeout in `[probes]` (`git_timeout`, `http_timeout`,
  `tracker_timeout`, `file_timeout`, `comments`), and keeps what each found on the attempt as evidence
  without judging it. A person with `mission.verify` asks (`ai6ctl missions probe`, `POST .../probe`) and
  decides (`ai6ctl missions verify done|redispatch|failed --reason`, `POST .../verify`): `redispatch` is the
  Mission's next attempt, told the reason and an amendment, and counts against the Agent that ran the
  verified one. `[registry.limits.sessions]` gains `amendment_bytes`, `deliverables`, `evidence_entries` and
  `evidence_detail_chars`. Review and panel Missions, Head of Station rounds and Missions with no Operation
  still settle done.
- Harness logins kept sealed in the Registry. A `harness-login` account with `files` has its login
  sealed separately to each Station named, opened only by those Stations' own sealing keys
  (`sealing.key` beside `identity.pem`, its public half published and signed by the identity), and
  written under a home of the Session's own. What a harness renews comes back under a revision
  check, an older or emptied copy never replacing a newer one, and a revision that moved reaches
  other Stations' Sessions at their next poll. A renewal round at the Headquarters Station leases one
  Station at a time to run an account's `renew_command` before the login ends, with
  `[accounts] renew_every` (600 s), `renew_within` (1 h), `renew_after` (6 days), `renew_timeout`
  (120 s), `renew_lease` (300 s), `renew_backoff` (300 s), `renew_backoff_max` (6 h) and
  `renew_attempts` (5). An account that will not renew is marked as needing a person and its Sessions
  go on to the next route. The `registry` secret provider serves any sealed value. The pool board
  shows a login's Stations, end, last renewal, lease holder and state. `[registry.limits.accounts]
  sealed_bytes` (4 MiB). The commands to add a login come later.
- A standing order keeps behaving: a failed attempt's reason is in its outcome
  (`reason_from_harness` when the words are its harness's) and on the timeline (`sleeper`,
  `attempt-failed`) and board (`order-attempt-failed`), and the next window fires as the next attempt;
  `resume = true` starts a new Session when the provider refuses the resume or the last attempt
  failed; a window that finds its attempt stalled, with no live Session, or not starting supersedes it
  (audited `sleeper.superseded`, timeline `sleeper`, `superseded`). Every window that passes unfired
  is on the timeline (`sleeper`, `skipped`, naming why), `[registry.limits.sleepers] skipped_events`
  (64) of them one by one, and the approval keeps what is reckoned (`SleeperMark`,
  `SleeperStore::mark_sleeper`).
- Overlays reach a Session: a Station fetches each one a loadout or an Operation issues to a store keyed
  by its digest (a directory or a Git source, the source's blobs with no checkout filter), verifies it at
  every start and gives the Session a read-only copy outside its working directory, on its own host or,
  through the transport, under `.ai6/overlays/` on a Theater. `<NAME>_OVERLAY_ROOT` and
  `<NAME>_OVERLAY_STATE`, `bin/` on `PATH`, `lib/python/` and `lib/node/`, `env` and `env_files`, and rules,
  routing and context in the initial context. `AgentStart` and `AgentResume` gain `overlays`; Claude Code
  and the Antigravity CLI load skills natively, Codex and ACP agents get a routing line. A `desk` Session
  gets the text and nothing to run. A changed copy refuses the start; a resumed Session with other digests
  says so on the timeline (`overlay`, `changed`). A helper in an overlay's `bin/` reaches a Mission's `PATH`
  with nothing staged on the host.
- Overlays with code: where a Session may run commands, the interpreters and commands an overlay needs
  are looked for once per check-in, and a Theater lacking one leaves the Mission waiting with the reason.
  Dependencies go into an environment of the overlay's digest, setup runs in AOS's phases with a record per
  Theater, env scripts run at each start, `AGENTS_PYTHON` names the interpreter, and `cmds/` runs under a
  pinned `dotagents` with an empty `AGENTS_HOME`. Weakenings are on the timeline (`overlay`, `weakened`).
  `[overlays]` gains `context_bytes`, `fetch_timeout`, `deps_timeout`, `output_bytes`, `dotagents_pyz` and
  `dotagents_pin`.
- An overlay that a later edition of the format would read differently is refused, naming why: one with
  `OVERLAY.md` and no `overlay.cfg`, and one asking for hooks (`[hooks]`, or a root `hook.<ext>`), which
  this AI6 does not run.
- A settled Source item reopens as its Mission's next attempt (same UID and handle): an
  instance's `reopen` is `label` (the default: a label added since AI6 last read the item, its own
  status and Agent labels aside), `comment` (also a comment, not AI6's, by someone the tracker lets
  answer for the item; reported as a weakening) or `never`. The attempt is briefed from the item as
  it reads then and the comments that reopened it; nothing reopens while an attempt is in flight.
  Each reopen is audited (`mission.reopened`) and on the timeline (`source`, `reopened`). `[sources]
  reopen_watch` (20) and `reopen_watch_every` (300 s) bound how the Headquarters Station reads
  settled items again to see a label taken off. `BriefStore::reenter_brief` queues a finished
  brief as its Mission's next attempt.
- A standing Sleeper: `standing = true` makes a Sleeper one Mission (one per Station with
  `each_station`), each window a new attempt whose run records the window (`SessionRecord::window`);
  a window that comes while an attempt is in flight is skipped (`Fire::InFlight`) and logged once.
  `resume = true` (needs `standing`) resumes the last attempt's provider Session when its handler
  can, else starts a new one, and says which on the timeline. A Sleeper that sets neither keeps
  its fingerprint and its approval.
- Missions numbered by their ticket: Mission create takes `issue = { tracker, item }` to follow up
  an item that has a Mission (`G-gh-31-2`, then `-3`, linked to the item), or `create_issue = {
  tracker, title?, body? }` (needs `issue.create`) to create the ticket first: the Headquarters
  Station enters the Mission once the issue exists, numbered by it (`G-gh-104`) and linked to it
  as its source. `ai6ctl missions create` takes `--issue TRACKER:ITEM` or `--create-issue
  TRACKER`. `TrackerIssue` carries the issue's `code` and `code_tag`, so a tracker library built
  before them gives none and its created issues are numbered by item ID.
- A Mission's outcome can be checked. The Agent's final message is kept for each Session (a new
  `ai6_final_reports` table; `[registry.limits.sessions] final_report_bytes`, 64 KiB, a cut marked),
  is in the filed outcome as `final_report` and in a Mission's detail. `POST
  /v1/user/operations/{op}/missions/{id}/verdict` and `ai6ctl missions verdict`, under the new action
  `mission.verify` (seeded on `controller` and `auditor`; a deployed policy must add it), record
  `confirmed`, `disputed` or `failed-verification` on the latest attempt: audited as `mission.verdict`, on
  the timeline, shown on the board. A disputed or failed one counts as `disputed` on the scorecard, a
  failure of that Agent.
- A role's `require_approval_before_done` (default false) holds a Session that ends done with no green ink
  request decided in that attempt: the Mission is `held` (a new Mission and DipTel state) with the reason
  `no approval was decided`, until a verdict makes it `done` or `failed`.
- Green ink requests that expire undecided stay listed: `GET .../green-ink/expired`, `ai6ctl green-ink
  list --expired` and an Expired tab, within `[text] green_ink_expired_window` (30 days) and
  `[registry.limits.approvals] expired_listed` (200). `POST .../green-ink/{id}/rearm` and `ai6ctl
  green-ink rearm` open one again under `approval.decide`, audited as `green_ink.rearmed`; its Mission
  waits for it again.
- A revoke of an approval keeps its reason: `revoked.note`, from the route's optional `{"reason"}` and
  `ai6ctl green-ink revoke --reason`.
- A green ink request can carry `links`, `{label, url}` over `https` (`[registry.limits.approvals]
  links`, `link_label_bytes`, `link_url_bytes`). The page renders reasons as Markdown and links Jira keys,
  issue numbers, commit SHAs and branch names to the Operation's Sources, from `GET
  .../green-ink/sources`.
- A brief no Station has taken, queued or held, can be withdrawn: `POST
  /v1/user/operations/{op}/missions/{id}/withdraw` with an optional `note`, under
  `mission.control`, files it as failed with who withdrew it and the note, audited as
  `mission.withdraw` and put on the timeline (`intake`, `withdrawn`). `ai6ctl mission withdraw`
  does the same, and a `cancel` of such a Mission withdraws it in place of asking a Station.
- A cancel a Station never confirms settles: Universal Exports records when a cancel of a claimed
  brief was first asked for (a new `ai6_briefs.cancel_requested_at` column, added to an existing
  database by the schema step `briefs.cancel_requested_at`), and once that is older than
  `[registry.limits.briefs] cancel_settle_after` (300 s) the Headquarters Station files the brief
  as failed, "cancelled; the Station did not confirm", and releases its lease. The Station holding
  the Mission, finding the brief settled while it is still on the attempt the settlement names,
  stops it.
- `AgentHandler::program` names the program a harness is started as; the Claude, Codex,
  Antigravity CLI and `acp` handlers answer it. The new slot changes the handler kind's floor
  hash: a handler library built before it is refused until it is built again.
- `[accounts] model_probes` (4) and `model_probe_timeout` (20 s): how many accounts and routes a
  look at the models asks at once, and how long each is waited for.
- Moneypenny reads an Operation's tracker items as they are now (`source_item`, `source_items`):
  the gateway relays the read to the Headquarters Station, which holds the tracker's token, and
  answers with the item, its comments and which of them are AI6's, bounded by `[assistant.gateway]
  source_comments`, `source_items`, `source_wait`, `source_reads` and `source_answer_bytes` and
  the Station's `[sources] read_wait` and `read_bytes`.
- Images in Moneypenny's chat: the web app takes a pasted or picked PNG, JPEG, GIF or WebP
  (at most `[assistant.limits] images` of `image_bytes` each), the gateway keeps it beside her
  pages for as long as the conversation log keeps the message, the job names it by digest and
  the Station reads its bytes for a handler that takes images (Claude Code); one that does not
  is told so. A click on an image, or on an SVG she drew, enlarges it.
- A page's address, the key of its view tokens and its cookie outlive a gateway restart; pages
  are kept in the gateway's state directory by default, which it names at start, and a refusal a
  person could not see the reason for is logged once.

- Moneypenny's conversation log: with a Registry, Universal Exports keeps every entry of every
  conversation as it arrives, with her tool calls and their arguments, each answer's size and
  status, and for what her harness did the Station, provider Session, Agent, route, pool account,
  model and tokens that ran it. Secrets never reach it: tool tokens are no part of an entry, and
  the person's access token and her tool token are redacted wherever they appear. It keeps 90 days
  and 1 GiB (`[assistant.gateway] log_age`, `log_bytes`, `log_prune_every`, and
  `log_flush_timeout`, how long a stopping gateway waits for what is queued;
  `[registry.limits.assistant_log] entry_bytes`). A conversation outlives a gateway restart: it is
  rebuilt from the log and resumes its provider Session. `GET /v1/user/assistant/conversations`,
  `.../{id}/log` and `.../{id}/context` read them; another person's needs `audit.read` and
  `session.context` on `config:assistant` and is audited.
- Session context: at a Mission Session's end, and after each of Moneypenny's turns, the Station
  files the harness's own record of the Session (Claude Code's transcript, Codex's rollout, the
  Antigravity CLI's transcript) through the handler's new `session_record` answer, or the events
  it saw for a harness with none, said so in the record; 8 MiB each, the newest part kept
  (`[registry.limits.contexts]`). `GET /v1/user/operations/{op}/sessions/{id}/context` serves it
  with the new action `session.context`, seeded on `controller` and `auditor`, and audited.
- Outer Office: a Context tab on a Session's page; her menu's Conversation log and Logged
  conversations.

- The `acp` handler lists an agent's models before any Session, from what the agent offers through
  `coqui-acp`'s `describe`, bounded by the new `describe_*` settings (64 options, 1024 values, 64
  modes, 500 sessions, 10 pages, 4096 bytes of text; any value). `text_flush_bytes` (64 KiB) and
  `max_tool_kinds` (4096) are settings too. An agent that does not say is listed as unknown, with the
  reason.
- The `gitlab` Source and Tracker (`ai6-source-gitlab`): open issues of a gitlab.com or
  self-managed project that carry the intake labels become Missions `<operation>-gl-<iid>`, and
  the outcome comes back as a marked comment. As a Tracker it reads, comments on and edits,
  labels, assigns, closes and creates issues, attaches a child as a task under its parent,
  makes `relates_to` links, and lists replies from the issue's author, a project member at
  `reply_min_access` (Developer) or above, or `reply_authors`. Its token is `PRIVATE-TOKEN` from
  `token_env` (`GITLAB_TOKEN`); every page, page count and timeout is a setting. `settling_secs`
  defaults to 120: gitlab.com leaves an issue's `updated_at` alone for a change within about a
  minute of its last one. Tested against recorded gitlab.com answers and, on request, live.
- The `antigravity` handler (`ai6-agent-antigravity`) runs the Antigravity CLI, `agy`, through its
  stream-json mode, measured on agy 1.4.12 on x86-64 Linux. A Session's ID is read from its stream,
  and a resume sends nothing until the stream names the conversation asked for. A tool refused by the
  permission check or a hook is a `denied` event, though agy's turn says `SUCCESS` and exits 0. Each
  launch has its own directory beside the working directory for a custom agent that fixes its tools
  and carries its system prompt, its MCP config and the green ink hook. `desk` has no command tool and
  denies commands by rule, which also holds a conversation agy keeps the tools of. Moneypenny gets
  `read_file` and her own MCP tools, and a mode asking for more is refused by name. A checkout carrying
  agy's own hooks or MCP servers is refused unless the Operation allows its project settings, and they
  join the manifest a pin covers. agy's updater is off during a Session unless `auto_update` is set.
  The words for a limit are the `limit_phrases` setting; what a signed-in account's quota says has
  not been seen in a run.
- A scorecard for each Agent, route and model: `GET /v1/user/operations/ID/agents/scorecard`,
  `ai6ctl agents scorecard` and a Scorecard section on the Agents page. It is computed from the
  Session records and usage ledger on each request. Each attempt is judged by whose doing it was:
  done, failed, blown and stalled are the Agent's own, while a provider limit, a lost Station, a
  hand-off, a person's stop or wait and a spending limit are listed and not held against it. Every
  number lists its attempts, and a row under `small_sample` judged attempts says so. The Session
  record gains `opened_at`, `closed_at`, `result` and `launch.agent`, and `[operation.ID.scorecard]`
  sets `window_days` (30) and `small_sample` (5).
- Models are discovered per account and route. `AgentHandler::models(environment)` is a new optional
  handler call that lists what the account behind an environment may use with no model turn; the
  default, and any handler that cannot, answers `unknown` with why. Claude Code lists through its
  `initialize` control request and Codex through the app server's `model/list`; the `acp` handler
  does not list yet. Each Station asks for every pool account (with its credential leased as a
  Session's is, no account claimed) and every route no pool serves, every `[accounts] models_every`
  seconds (3600; 0 never), and reports the answers at check-in; `GET /v1/user/models`,
  `ai6ctl models` and the Pools page show them. No credential is in an answer.
- M proposes from the scorecard and may hold. Each round at Headquarters it files green ink requests
  of kind `hold` (an Agent, or one route of it, whose failure rate is above `hold_above`) and
  `prefer` (an Agent across `reorder_gap` of another that shares a role), with the numbers and the
  Missions in the reason; every rule is off until its threshold is set, no row with a small sample
  counts, and an Agent with no roles or a model in `never_prefer` is never put ahead. A hold a
  person signs keeps the Agent or route out of selection until it is lifted (`ai6ctl agents lift`,
  the Agents page, `DELETE .../agents/{agent}/hold`); a Session already running finishes. With
  `auto_hold = true` M holds by itself, audited, unless that leaves a role with no Agent, which it
  proposes instead. Holds are a new Registry family (`[registry.limits.holds]`, table
  `ai6_roster_holds`).

- An Agent can list routes in place of one handler, `[[agent.<id>.route]]`: a handler, what that
  source calls the model, and an account source, with `effort`, `handler_settings`, `pool`, `env`,
  `secrets` and `priority`; what one leaves out comes from the Agent. `balance` chooses among them:
  `headroom` (the default), `round_robin` or `priority`. A route counts when its handler runs on the
  Station, it can hold the Session's clearance (`AgentHandler::clearance_refusal`), what it names is
  configured and its source has room; with none the Mission waits, naming each route and why. The
  plain form is one route, and both forms together are refused. A Session keeps its route: a resume
  stays, moves only to a route of the same handler whose accounts carry its history, or is a new
  attempt, and a limit moves work by the same rule. A route's `env` passes exposure and a review; its
  `secrets` are issued whatever the Session read. The Session record's `launch` gains `pool`; the
  board's attempts gain `route` and `account`, and `ai6ctl mission`, `ai6ctl agents`, the Agents page
  and the timeline (`route` / `chosen`, `moved`) show them.
- Moneypenny's Sessions use routes and account pools. A harness's limit marks its route for every
  Station and, if the turn had shown no text and started no tool call, the same message goes to her
  next route within the turn, each route once, and the person is told which took over; after text or
  a tool call, or with no route left, the turn ends with a notice and her next message takes another
  route. Her conversation resumes on the same route while it has room and otherwise starts afresh
  with its recap. A Station with none of
  her routes' handlers refuses the message, so another can take it. `AssistantJob` and
  `AssistantReport` gain `route`; `[assistant.desk] limit_fallback` says how long a limit with no
  reset time lasts, 30 minutes by default.
- The account kind `harness-login`, which hands over nothing and counts use and limits of the login
  a harness already has, and `named_only` on a pool, which keeps it from an Agent or route that does
  not name it. A `loadouts.toml` may hold only `[secret.<name>]` tables.
- The `acp` handler's `limit_phrases`: the words that mark a failed turn as a provider's limit, by
  default those the Grok CLI and others use, so `Rate limited` from Grok parks a Session rather than
  failing it.
- `ai6 config rm FAMILY KEY [--scope station:ID] [--force]` removes one record, from a directory of
  files, SQLite or PostgreSQL. It reads every family at every scope first, so a read error removes
  nothing; while another record names it, it refuses and lists them. `--force` goes ahead, says what
  still names it, and the audit record does too, though the provider's own checks still apply. Each
  removal or refusal is audited as a roster edit is, in the Registry; a removal the Registry cannot
  record does not happen. A TOML file keeps its comments in its common shape; any other form is written
  again and loses them. Universal Exports still takes no edit of a directory of files.
- `env` on a loadout: non-secret values a Session is given, which exposure does not take away, so a
  Mission from a Source under `strict` finds its `PATH`. A name that is a provider credential's, a
  secret's or a pool account's variable, or AI6's own, is refused at load, and a value is shown to
  anyone who reads the record. `SessionEnv` is the table's type, for any record that holds one, and
  `LoadoutCatalog::check_session_env` its check.
- `ca_file` on a GitHub or Jira Source or tracker instance: a PEM file of certificate authorities
  added to the public roots, by absolute path, for a site under a company's own authority. A bad file
  is refused naming its path, and a set one is reported as a weakening at start and at check-in.
- `ai6 config schema [SECTION]` prints the JSON Schema of a section of `ai6.cfg` or of a record kind,
  or lists every section with its title. The settings tables in the docs are generated from the same
  declarations, and `cargo run -p ai6 --features cli --example settings_reference -- --check` fails
  when one differs.
- `[oo]` has one declaration, `OoSettings` in the `ai6` crate: Outer Office takes its schema with the
  build, reads every default and bound from it, and draws it as a form in the operator menu, which on
  desktop writes `ai6.cfg` back and on the web shows the deployment's file. `ai6 config schema oo`
  prints it.
- What was written in the code is now a setting, at the same value: `[assistant.desk] held_cables`,
  `held_cable_ttl` and `page_upload_timeout`; `[registry.limits.cables] page`;
  `[registry.limits.sessions] exposure_sources`; the `station` record's `[approvals] checked_steps`,
  `[sources] replies_read`, `[vetting] answer_tail_bytes`, `[recovery] probe_timeout`,
  `[secrets] min_matched_bytes` and `[head_of_station] reason_bytes` and `audit_target_bytes`; the
  `unex` record's `[gateway] socket_buffer_bytes`, `[timeline] audit_page` and `max_audit_page`, and
  `[text] mission_title_chars` and `mission_prompt_bytes`; an Operation's `[issues]`
  `max_split_children`, `duplicate_window_secs` and `creation_approval_secs`; `[provider]
  replace_retry`.

- `ai6 config public [--output PATH]` writes the public `ai6.cfg` a web page reads beside
  `index.html`: `[unex] url` and what the page needs of `[oo]`, from an allow list, so a new key is
  private until someone says otherwise. Text under `[oo]` other than `[oo.appearance] theme` and
  `[oo.assets] cdn` is left out and named on standard error, and a `url` holding a credential, a query
  or a fragment is refused.
- The `deps` branch holds every Rust crate `Cargo.lock` names, for every target: each `.crate` from
  crates.io and a source archive of each pinned git commit, 72.6 MiB, which a plain clone of the
  repository also downloads. `tools/sdk/crates.py use DEPS_DIR` sets up a build from them with no
  network, `sync` and `refresh` keep them equal to the lock, and `tools/sdk/check_lock.py` fails when
  the commit `sdk.lock` names does not cover it.
- Outer Office: any text can be selected and copied, across a whole page or dialog. Moneypenny's
  answers have a **Copy** that copies her Markdown, and her menu's **Export conversation** saves the
  conversation as Markdown with frontmatter.
- Outer Office renders a document as Markdown (`OoMarkdown`): its frontmatter as a panel of fields,
  then headings, paragraphs, nested and numbered lists, task boxes, quotes, code, tables and rules.
  Nothing is fetched and no HTML is rendered. An app link and a reference Universal Exports resolved
  open in the app; a Mission reference also offers its linked issues and its Sources' boards. A web
  link opens at once on a known tracker and after showing its full address anywhere else. Moneypenny's
  text uses the same renderer with web links off.
- `ai6 plugins pin --import [--scope station:ID]` stores the entries as `plugin` records of a
  provider that takes changes, each replacing the record of its file name and leaving the others,
  and prints which libraries were added, changed (old and new) or already so. A rebuild is one
  command, where it was a print, an edit and an `ai6 config import`.
- Outer Office's `tool/cdn_files.json` lists files for several Flutter engines
  (`engine_revisions`, which replaces `engine_revision`), and `tool/cdn_files.dart add` lists
  another SDK's engine beside those already there. `fill` checks a build against its own engine's
  files and warns only for an engine the list does not name, so a vendored SDK on another engine
  no longer gets a warning on every build. `tools/sdk/check_lock.py` wants the lock's engine among
  them.

### Changed

- `[registry.limits.sleepers] catch_up` replaces `window_age`: a missed window fires once, late, within
  its own period by default, not within a day, or within the seconds set, and `none` keeps no limit. An
  approval given again for an edited order may fire the window it missed.
- A cancel accepts a Mission that ended: it stays as it is and the control is `applied` with its
  state. A control's route knows a Mission by its brief in any state, and `mission withdraw`'s `409`
  names `mission cancel`.
- Every Session has its Cables wherever its harness runs. A runner's relay no longer reaches the
  Station through a reverse forward: it carries each of the harness's MCP requests over the ACP
  connection the Station reaches the runner by (`_ai6/cable_request`, `_ai6/cable_answer`,
  `_ai6/cable_cancel`), and the Station answers from the Session's own Cable endpoint with that
  endpoint's bearer, which is no longer in the launch environment a runner is handed. A runner
  needs no `forward`, and `_ai6/cable` is gone. The detached wrapper keeps its reverse forward;
  a Theater where the wrapped harness would have no way to its endpoint (no runner, a transport
  without `forward`) is ruled out for field mode at placement, with the reason, unless it says
  `cables = "optional"` (new Theater key, `ai6::CableReach`), which starts such a Session
  without Cables and is reported as `weakened`. `[runner] cable_streams` (64) bounds the relayed
  requests a Station answers at once for one Session, and `cable_connect_timeout` is now how long
  the Station may take to reach its own endpoint for one. `AcpOptions::extensions`
  (`ExtensionHandler`, `Notifier`) hands a Session's extension notifications to the caller. The
  `acp` handler's fake agent takes `FAKE_CABLES`, a script of Cable tool calls.
- `mission retry` without an Agent chooses one again from the roster as it is now: the best Agent
  qualified for the Mission's role and its brief's tags, not quarantined, held or retired, whose
  handler the Station can run; the Agent it had keeps it while it ranks as high. A named Agent is
  still taken as named, and a retry no Agent can take is rejected with the reason.
- A Mission created through Universal Exports with `stations` naming a Station that never checked
  in, or one its Operation's `stations` leaves out, is refused `400`, naming it; an unknown pin is
  told the Station IDs it equals ignoring case and those of Stations on a host of that name.
- A look at the models runs beside the check-in beat, never on it, so slow handlers no longer make
  a live Station look dark.
- Secrets come from secret providers, a Guatiao kind (`ai6_secret`): a provider reads a secret by its
  `key` and the further fields it declares, and may lease, revoke and store. `file`, `env` and
  `inline` are built in; others load through `[station.plugins]`. `[secret_provider.<name>]` is a new
  record family, global or per Station: a loaded provider and its settings, named by many secrets, a
  credential among its settings itself a secret reference. Every secret reference takes one shape,
  `{ provider = "NAME", key = "KEY", ..fields }` or `{ secret = "NAME" }`, in `ai6.cfg` as well:
  `{ file = .. }`, `{ env = .. }` and a bare value are refused. `[secret.<name>]` is flat:
  `provider` (default `file`), `key` (default its name) and the provider's fields beside AI6's keys;
  `from` is gone. A provider declaring a field AI6 keeps (`provider`, `key`, `secret`, `env`,
  `green_ink`, `kinds`, `targets`) is refused. `SecretBackend`, `StationSecrets`, `SecretRequest`,
  `SecretBackendFailure` and `StationConfig::with_secret_backend` are gone: `SecretBroker::new`
  takes the catalog and a lookup of built providers.
- A Mission and each of its runs are keyed by a UID, a UUIDv7 in lower-case text minted where the
  brief enters; the readable `<operation>-<n>` is the Mission's **handle**, unique without case and
  never given twice, and a run's is `<handle>.<attempt>`. Every relation (Session records, Cables,
  reviews, linked issues, green ink, memories, audit, timeline, controls) and every Registry file
  and row is kept by the UID. A handle can be renamed by whoever holds `mission.control`: `POST
  /v1/user/operations/{op}/missions/{id}/rename`, `ai6ctl missions rename` and the Rename action on
  Outer Office's Mission detail; the old handle stays reserved and still names the Mission, and the
  rename is audited (`mission.rename`) and on the timeline. Routes, `ai6ctl` and Moneypenny's tools
  take a UID or any handle a Mission had, and answers carry `mission_id` and `handle`;
  `GET /v1/missions?mission=` finds one. A branch, a tracker comment and a report take the handle
  the Mission has when written. `[registry.limits.briefs] mission_id_bytes` is now `handle_bytes`.
  The Registry's stored layout changed (the `mission-ids/` records, `ai6_mission_ids.handle`, the
  `handle` of a brief and of a Session record), and a Registry from before needs its Missions given
  UIDs; a Mission has one Session record per attempt.
- AI6 builds on Guatiao 266baf9c, coqui-acp ee19118 and coqui-access add863cf, one Guatiao revision for
  every kind and plugin; no kind's floor hash moved, so plugins built against it load as before once
  rebuilt together. coqui-acp's bridge proves a new identity by Noise.
- **Breaking for handler plugins**: the Session a handler returns is the shared agent session kind of
  `coqui-acp-provider` (object kind `agent_session`, pinned with `coqui-acp` at `3c2b30e`), in place
  of AI6's own `ai6_agent_session`. `AgentSession`, `AgentMessage`, `AgentEvent`, `UsageLimit`,
  `TokenUsage`, `QuotaReport`, `LIMIT_EVENT` and `DENIED_EVENT` move there and stay re-exported at
  `ai6::`; their JSON is unchanged. `AgentSession::session_id` answers a string, which the Station
  and the field runner check as a `SessionId` where they record it: one that is not fails the
  Session. Every handler plugin is rebuilt against the new kind.
- A turn an ACP agent gives up by itself is a `cancelled` event, the shared contract's own kind, in
  place of `blocked` with `TURN_CANCELLED`. The Station, the field runner and Moneypenny count it as
  ending the turn: a Mission is blocked by it as before, and AI6's ACP facade and the runner answer the
  prompt `cancelled`.
- `ai6::directorates::section_00::acp` re-exports `coqui_acp`'s `Exchange` builder in place of the
  `exchange` function, and `AcpOptions::disconnect_detail` is asked at most once (`FnOnce`).
- Outer Office's Agents, Account pools, Green ink and class authorisation pages open on **All
  Operations** instead of the first one; the picker narrows to one, and an Operation that could not
  be read is named with its reason beside the others' rows.
- Those pages have **Add filter**, offering the Agents, Missions and pools their rows hold. The
  routes `agents`, `green_ink` and `pools` take `mission_id`, and `green_ink` takes `agent`, for the
  app and for Moneypenny's links alike.
- The Roster page opens on **All records**, every kind's keys under its name; its picker narrows to one
  kind, where records are added and edited.
- Outer Office's map, skyline and paper hero pictures have 2560 and 3840 pixel files, so a 4K window no
  longer stretches them to more than three times their size.
- The ACP client is the `coqui-acp` library, pinned by revision, with AI6's launch extension, the
  event stream of its own facade and runner, runner sequence numbers and acknowledgements, restricted
  Sessions and the words of `limit`, `blocked` and `failed` kept on top. What changes for a caller:
  an agent that answers `initialize` with a protocol version other than 1 is refused; `exchange` takes
  `Option<Duration>` (none waits without limit) in place of milliseconds; `lines_over_io`, `IoLines` and
  `Diagnostics` are `coqui_acp::lines::over_io` and its types, taking a longest line (`UNBOUNDED_LINE_BYTES`
  sets none); a restricted Session's agent that runs an edit, delete, move or execute tool is ended with
  `the agent ran a … tool without leave; the session was ended`; an unreadable permission request is
  refused in the words of the library. A façade whose start does not come before its connection ends is
  a start failure at once, not after the start timeout.
- The `station` and `unex` records and their tables read through the type's one declaration instead
  of serde's derives. A stored record keeps loading as it was written; a refusal names the key and
  never the value. `UnexRecord`'s `*_config` fields are `ai6::ProviderConfig`.
- **A Cable no longer crosses an Operation on a Station grant alone.** A recipient in another Operation
  needs a compartment giving the sender `cable.send` there, as well as the grants; `cross_operation =
  "station_grants"` in the `cables` record keeps the grants alone, logged and reported at check-in as
  `cables_weakened`. `discover_agents` follows the same line, and `CableRelay` keeps no such log by
  default: `with_person_audit` is now `with_durable_audit`, and without one nothing crosses.
- `send_cable` takes scope `operation`, as its description said it did.
- An audit record's `resource` may also name `operation:`, `mission:` or `compartment:`.

- The Agents page and `ai6ctl agents` show the model an Agent's roster record sets, which said
  `default` for an Agent with no finished Mission and the old model after a change. The handler's
  default is said only when the record sets none, a date only from a tenure of that model, and what ran
  stays below as history. `AgentView.routes` carries it, for a person who also holds `roster.read`;
  without it, only what ran, as `agent.read` gives. `AgentFacts` gains `model`.
- A SQL Registry or roster gets a table or index it lacks when it is opened, so a new one needs no
  script: every statement of the schema can run again, and only what is missing runs, under the lock
  two Stations opening together already wait on. The version stays 1. A role with no `CREATE` right
  now starts on an up-to-date database (`CREATE TABLE IF NOT EXISTS ai6_schema` stopped it at every
  open), and when something is missing it stops at start, naming the role, the schema and what is
  missing, rather than at first use. Two Stations opening a new SQLite file together no longer fail on
  changing the journal mode.
- Schema steps: a SQL Registry or roster also gains a column its table lacks when it is opened.
  Each step is named and runs once, recorded in the new table `ai6_schema_steps`; one whose column
  is already there is recorded without running. The first, `mission_ids.handle`, adds the handle
  book's `handle` column to a database from before Mission handles, which needed a hand
  `ALTER TABLE`. Every open then compares each table with the columns this build makes it with and
  stops, naming table and column, at one that lacks a column; a column it does not know is allowed.
  The version stays 1.
- `tools/sdk/check_lock.py` fails when `pubspec.lock` names a package the `deps` commit's `pub/` lacks,
  which only an offline build found out before.
- Moneypenny's chat comes back by itself after a socket fails, and says `Reconnecting…` meanwhile:
  after `[oo.chat] retry_delay` (default 1 second), doubling up to `retry_max_delay` (default 16). It
  stays down after a refused sign-in, a person's `Stop trying`, a socket lost while stopping an answer,
  and once the gateway's profile says she is off; `Try again` still works in each.
- A socket of a web build no longer carries the page's query or `#/route`: Moneypenny's kept them,
  and a Session's left a bare `#` that a browser's `WebSocket` may refuse.
- A person's avatar shows the initials of their first and last names, not their first two.
- The green ink gate reads redirections as a shell does, so `git push origin main 2>&1` and `git push
  origin main > log` are the push of `main` rather than a refusal over a ref named `2>`, and `git push
  2>&1 origin main` goes to `origin`, not a remote named `2>`. It holds more of what it could not read
  and used to pass: a word only the shell can fill in, in any shell's spelling (`git push origin
  HEAD:$BRANCH` was read as a push to a branch literally called `$BRANCH`, so no protected ref was
  asked about), a command in a double-quoted `$(...)`, one after a comment or here-document holding an
  apostrophe, `git.cmd`, an unquoted `C:\Git\cmd\git.exe`, `iex`, shortened `pwsh -Command` flags,
  `pwsh -EncodedCommand`, `cmd /c"..."`, a `^` inside a word for cmd, and a shell nested deeper than
  `[approvals] classify_nesting`, which was skipped. A commit message in a here-document that has a
  line reading like a governed command is held, as one without an apostrophe was.
- Provider libraries can be signed with no tooling but `ai6`, so a rebuild needs no record change:
  `ai6 plugins keygen --out PATH` once on the build host, `ai6 plugins sign --key PATH FILE...` in
  every build (`FILE.sig` beside each library, valid for that file name alone), and `ai6 plugins pin
  --publisher KEY FILE...` once for each name. `ai6 plugins check [--config PATH] [PATH...]` says what
  a `strict` scan would, with nothing loaded and no copy written, and exits 1 on any refusal.
  **A publisher entry is weaker than a digest pin, and a stolen key matters more.** Anything that key
  signed for that name loads, an older vulnerable build included, since nothing binds a version; a
  stolen key signs anything until the record changes, with no revocation list; and the key sits on
  whatever signs, where a digest pin needs no secret. So `PinSet::weakenings` adds a line per key whose
  signature alone is enough, `publisher ed25519:... alone admits N libraries`, which reaches the log,
  `GET /internal/plugins` and `plugins_weakened`, and a Station with such an entry now reports it.
  `require = "both"` gives up none of this and gets no line. New: `PublisherSigner`,
  `publisher_entry`, `check_libraries`.
- A `strict` scan removes old verified copies of provider libraries, which were never removed: it
  keeps what it loaded and the newest `keep_verified` files of `[station.plugins]` or `[unex.plugins]` (default 8; `0` keeps none of
  them; `"none"` means no limit). A copy another process loaded or is about to load is left, and a copy
  that cannot be removed is listed and never fails the scan. This covers the Station, Universal
  Exports and the field runner (`ai6 runner serve --keep-verified`). New: `KeepVerified`,
  `PluginPolicy::with_keep_verified`, `ServeConfig::with_keep_verified`,
  `PluginScanSummary::verified_removed` and `verified_held`.

- **Outer Office reads `ai6.cfg`.** `OO.cfg` and `OO_CONFIG` are gone: on the desktop it reads the one
  file the other programs read (`AI6_CONFIG`, else the same directories, with an extension or first
  line choosing the format as they do) and takes `[unex] url`, `[unex] ca_file`, now trusted as well
  as the system's roots, and `[oo]`, which holds the tables `OO.cfg` had: `[oo.appearance]`,
  `[oo.chat]`, `[oo.refresh]` and the rest. On the web it reads the public `ai6.cfg` beside the page.
  Saving an address edits only the `url` line, keeping comments and every other section. A message
  names a key or a position and never quotes the file. `#!cfg` is no longer a format line.
- **One bootstrap file.** `ai6.cfg` serves every program on a host or for a user, and `unex.cfg`,
  `UNEX_CONFIG`, `UnexBootstrap` and `UNEX_FILE_NAME` are gone. Shared: `[provider]` and `[registry]`.
  `[station]` holds `id` (the old `station`), `state_dir`, `listen`, and `[station.plugins]`,
  `.identity` and `.secrets`. `[unex]` holds the clients' `url` and `ca_file`, the gateway's `listen`,
  `public_origin`, `proxy_secret`, `proxy_secret_min_bytes` and `state_dir`, and `[unex.plugins]`,
  `.access` and `.pages`. The Station's `[unex] token` and the gateway's `station_token` are one key,
  `[unex] station_token`. A key nobody knows is refused by every program, and each says when a key it
  needs is missing. A file of the old layout is refused, naming the key: a deployment moves its
  file with the binaries. Settings and `[registry.limits]` read through `FromValue` and declare a
  title and a default in their schema (`Bootstrap::schema()`). A `unex.cfg` beside a directory
  provider's family files is now the `unex` family's file.
- Configuration documents are read through `anycfg` over guatiao's value, in one reader for
  bootstrap files and family files. A `.cfg` file now names its format on its first line (`#!json`,
  `#!yaml`, `#!toml`, or a document starting `%YAML`), else it is TOML. A refusal names the key or
  the position and never quotes the document, and a repeated key is refused in JSON as in TOML and
  YAML. A YAML plain scalar has its type before a setting is asked, so `n`, `yes` or `123` in a
  text setting needs quotes. New: `ai6::bootstrap::format::{parse, read}`.
- A Mission ID names its Operation and a number or the tracker's code, not a random one: `ai6-42`,
  `ai6-gh-63`, `ai6-AI6-64`, `ai6-backend-63`, `ai6-nightly-43`. It is chosen once, where the brief
  enters, and stays through a retry, a return to the queue, a resume and a restart. Numbers
  count per Operation across every Station and gateway on the Registry and are never reused. IDs
  already stored stay as they are. New: `MissionEntry`, `BriefStore::allot_mission_id`,
  `entered_mission_id` and `enter_brief`, `Brief::mission_id`, `SourceItem::code` and `code_tag`,
  `[registry.limits.briefs] mission_id_bytes`. Removed: `ReviewTarget::review_key`. A PostgreSQL
  Registry already in use needs two new tables.
- A run's Session record is `<mission>.<attempt>` (`ai6-42.1`), not a random ID; the provider's
  Session ID stays apart. A Mission shows a name beside its ID, an issue's title as data or a
  person's title, with a link to the issue, in Outer Office and `ai6ctl`, whose `missions` table
  gains a `NAME` column. Search matches the ID, the run and the name. New: `Brief::name`,
  `Mission::name`, `LaunchManifest::name`, `[registry.limits.sources] name_bytes`.
- **Security.** Moneypenny refuses to run on a Station that also runs Missions on its own host. They
  run as the same OS user as her harness, whose environment holds her tokens, and a throwaway process
  under one user read a planted value from another's environment on both Linux and Windows. Any job
  there is refused with that reason, and the Station says so when it starts. Run her on a Station
  without the `execution` role or a local Theater, or set `[assistant]
  allow_beside_local_missions = true`, which accepts it and is reported as a weakening. **A Station that
  runs both today stops serving her until you do one of those.**
- Moneypenny's conversations carry no exposure: it is for an Agent doing work, and a Mission's
  Session keeps it unchanged. **This weakens what protected you.** Nothing she reads marks her
  conversation, so text she reads can steer her with nothing to show it happened. Her memory
  commits at once with its diff in the chat, whatever she has read, so such text can persist into
  later conversations; the commit is still refused when a file changed on `main` since she read
  it. Her views, proposals, link cards and pages no longer say "Made after reading text from
  outside AI6", a page's bar no longer warns or names what she read, `frame = false` now applies
  to every page, and **Open Moneypenny's links at once** applies to every link. Your confirmation
  is the one control on what she does. It is tighter in one way: every Cable she sends or replies
  with now waits for your confirmation, whatever she has read, because a Cable reaches other
  people and Agents. Her tool results stay framed in `<ai6-data>`, green ink stays a person's, and
  a Cable from her exposes no Session
  ([what this gives up](https://jose-pr.github.io/ai6/assistant/#what-she-reads-and-what-that-gives-up)).
- Removed with it: `[assistant.gateway] exposed_sources` and `source_bytes`, `[assistant.limits]
  memory_import_depth`, `AssistantJob::exposed`, `AssistantPageFile::outside_text`,
  `CheckpointSpec::record`, `outside_tool`, `AssistantReach::scripts_reach_hosts`, the EXPOSED
  column of `ai6ctl pages list`, and `POST /v1/station/assistant/exposure`; a Station asks `GET
  /v1/station/assistant/cables` for the person's Cable permissions. A roster or database record
  that sets one of those settings is refused until it goes. Files already under
  `.moneypenny/outside-text/` in a person's repository are left there, unread.
- A Mission's handler holds its Session to the Agent's clearance. At `desk`, or a clearance the
  handler does not know: the `claude` handler offers reading, searching, editing inside the working
  directory and AI6's MCP servers, and no `Bash` or `PowerShell`; on a remote Theater, no
  `theater_run` or `theater_write`. The `codex` handler starts the thread with no command tool and
  file changes inside the working directory, after its tool check, which refuses a release that
  offers a command; Codex reads through commands, so that Session can read no file. The `acp` handler
  refuses to start it, because AI6 does not choose an external agent's tools, unless
  `unconfined_desk = true`, reported as a weakening. `field` and `00` keep what they had. Answer-only
  and assistant Sessions do not change. On `claude`, `allowed_tools` can still add a command at
  `desk`, reported as a weakening. See "Agents and clearance" in the guide.
- A resume carries the clearance the Agent works at then (`AgentResume::clearance`), so a lowered
  clearance reaches a harness at its next start or resume, and a resumed Session is offered what
  the new clearance allows. A harness that is already running keeps its tools until then.
- `ai6ctl mission` prints each Session's lifecycle reason, such as `permission-denied`.
- A Mission on the `claude` handler can edit files and run commands. It runs under `--permission-mode
  dontAsk` with an explicit list: reading and searching, editing inside the working directory,
  `Bash` and `PowerShell`, a checklist and AI6's MCP servers; `WebFetch`, `WebSearch`, sub-agents and
  other MCP servers stay out. Before this it could only read and call AI6's tools, unless the
  operator allowed more in the harness's user settings, and it still reported `done`. Green ink
  still decides each command. An Agent's `handler_settings` (`allowed_tools`, `denied_tools`) change
  the list, and a rule that adds to it is reported as a weakening (`agents_weakened`). A harness
  with `Bash` runs as the Theater's OS user and can read its own environment: isolate with a
  container Theater where that matters.
- An Agent's `handler_settings` go beside the `station` record's `[providers.<id>]` table for its
  handler, which they used to replace.
- A turn whose calls the Claude Code harness refused is reported on the Mission, also when it ends
  `done`: a `denied` event, `denied_tools` on the Mission, the lifecycle reason `permission-denied`,
  and a line in the report on its source issue unless the cover hides it.
- After a refused resume the gateway shows the Mission's own state. It used to show its Session
  `working`, while the Mission was blocked.
- CI's app jobs and the documentation build use the SDKs `tools/sdk/sdk.lock` names instead of
  floating ones: Flutter at a commit rather than `channel: main`, Python and the docs tooling
  hash-locked, PostgreSQL's image by digest. One Rust leg stays on floating stable.
- In Outer Office a name opens what it names, on every page: Operations, Missions, Sessions,
  Stations, Theaters, Agents, roles and pools, and Overview's counts open their page filtered to
  what they counted. Each page has one heading and a line on what it is for; an empty page says
  what to do first, with a link, and Missions offers **New Mission in …**. Timeline and Audit say
  actions in words, with the action's name on hover; demo words are the same everywhere; Station
  cards take a phone's width.
- A Missions route's `state`, in Outer Office and Moneypenny's `missions` tool, goes by a Mission's
  state, that of the Session updated last, so the Missions under a count on Overview or an
  Operation are the ones it counted; it used to keep a Mission with any Session in that state. The
  page's state chips count Missions too. The Sessions page still filters each Session by its own
  state. Outer Office used to pick that Session by event number, which is counted per Session, so a
  long failed attempt hid the newer retry after it.
- Outer Office's wallpapers are one drawing in each theme's colours, exact at any size and under
  a fifth of the bytes, and the hero picks its file by the box's physical size, decoding only what
  the box needs (`[art] max_width` in `OO.cfg`). Light and Classic gain a sharper paper hero. The
  wallpaper's label no longer clips: it is drawn whole beside the sign-in panel, or not at all.
- Outer Office's rail is organised by what a person is asking: Work, People and policy, Machines
  and Record, each group shown only when the person may see something in it. Narrow windows get
  icons with labels on hover, a phone a bottom bar with **More**. A search result opens what it
  names, not just its page, and `[pages] search` says how many it lists.
- Outer Office asks less of a slow link. The board reads what the page shown displays every three
  seconds, what only the bell and search need every `[refresh] slow`, and the person's profile
  every `[refresh] profile` (60 s), instead of everything every three seconds; while the tab cannot
  be seen it reads once every `[refresh] hidden` (60 s; 0 reads nothing), and the pages' own timers
  wait too.
- Outer Office says what a person may do in plain words by group (Missions, Sessions, Green ink,
  Agents, Pools, Cables, Audit, Access), with the action names on hover, on Operations, an
  Operation's summary and the operator menu.

### Fixed

- A Mission waiting to start whose brief was filed meanwhile looped in "did not start and will be
  tried again" for good, across restarts, with nothing able to stop it: it now reads the brief first
  and is dropped (`mission`, `dropped`); an operator's retry still runs. An Agent not posted to the
  Operation fails the Mission and its brief at once, naming it.
- A Sleeper's windows are no longer held as duplicates of each other for sharing its title; a
  person's brief with the same title is still a duplicate of an open window.
- `ai6 config rm secret NAME` counts only real references to a secret: a `secrets` list entry, a
  `secret` value and a pool account of its name that reads one. A secret named like a setting, such
  as `path`, is no longer refused because every Operation has a `path`.
- `ai6 config public` writes `[unex] public_origin`, where browsers reach the gateway, as the
  page's `[unex] url` when the host's file has one, and its `[unex] url` only otherwise: that is
  often a loopback address, which broke the page for every browser.
- A brief placement finds no place for now says why: the Station logs it and puts it on the
  Operation's timeline (`account`, `waiting`, with the brief and the reason) once per brief and
  reason, naming each Station, Theater and Agent ruled out. A brief pinned to Stations hears only
  about those, and about each pin that never checked in; a pinned brief was passed over in
  silence before.
- A harness its Agent's environment cannot find (no `PATH`, as with no `[loadout.<agent>] env`, or
  not on it) fails the Mission at its first start with that reason, which its brief's outcome
  carries, instead of retrying forever behind `cannot start "claude"`. The `Mission` record gains
  `failure`, the reason AI6 failed it without its Agent.
- `universal-exports` stops gracefully at SIGTERM on unix, as a service manager stops it, not
  only at Ctrl-C.
- The `acp` handler's default `limit_phrases` name the Grok CLI's out-of-credits words (`spending-limit`,
  `run out of credits`, `402 Payment Required`), and the ACP client now keeps the reason Grok puts in an
  object `data`, so such a turn stops as limited and its route is passed over.
- An ACP agent whose connection is lost is never taken for one at a usage limit, whatever it last
  wrote: its Session fails with how it ended.
- Output a bridge dropped while no Station was connected fails the turn, naming the lines and bytes
  lost, rather than leaving a silent gap.
- A Session whose agent said it started and left at once is no longer refused as never started: what
  it said is read before the lost connection is.
- The outbound screen refuses GitLab tokens (`glpat-`, `gldt-`, `glrt-` and the other `gl…-` families) in
  what an Agent posts or sends, as it already did GitHub's.

- A page Moneypenny publishes loads on the API's own origin. Its `frame-ancestors` carried the `/pages`
  path, which never matches a parent's origin, so a browser refused to show it. The guide now lists
  `/pages/` among the paths a reverse proxy passes to the gateway.
- A gateway's 429 through Claude Code (`API Error: Request rejected (429)`, `api_error_status`) is a
  limit, not a failed turn.
- A program the `pipe` terminal starts outlives the thread that asked for it. The Grok CLI asks to
  be signalled when the thread that started it ends, which ended Moneypenny's harness on Linux with
  "the agent closed its connection" as soon as her first prompt was sent.
- Moneypenny's resume gets her Agent's `handler_settings`: on the `acp` handler it failed for want
  of a `command`, and every message started afresh from the recap.
- A message or a Stop reaches her harness while the Station waits on its output, rather than when
  the harness next writes something or closes for being idle.
- An `acp` Session lost to its agent's death says how the process ended and what it last wrote.
- An interrupted turn on the `acp` handler ends as an interrupted turn. A turn the agent cancels
  by itself, as Grok does when a tool is refused, no longer leaves Moneypenny's answer waiting: the
  conversation says why and takes the next message.
- A restricted `acp` Session refuses every permission request but reading and the tools of its own
  MCP servers. It used to grant the kind `other`, which is how Grok reports `monitor`, a tool that
  runs any command.

- **Security.** An ACP permission request AI6 cannot decide is refused, not answered with an error: one
  that does not parse, a decision that cannot start or an answer that cannot be written now answers
  outcome `cancelled` with a `blocked` event saying why. The Claude ACP adapter 0.99.1 has been seen to
  go ahead with the tool on an error answer, in Manual mode (not checked by AI6 against that adapter).
- A person's confirmation of a Cable works after Moneypenny's harness has gone. A held Cable waits an
  hour and an idle harness closes after ten minutes, and its closing dropped what it held, so the
  confirmation failed; every Cable she sends is held now. The desk keeps what is held past the harness,
  a harness that starts again carries it on, and a confirmation that sends nothing says why. A Station
  restart still drops what is held.
- A lowered clearance reaches a running harness. A person lowering it, a quarantine taking back a
  raise, desk duty beginning or a retirement left the harness its tools until it next ended. It is now
  stopped at the Station's next check-in, the Mission `blocked` with reason `clearance-lowered` and an
  `agent.clearance.stop` audit record, and a resume goes on at the clearance the Agent has then. A
  harness a field runner kept is stopped as soon as a Station re-attaches to it: its Session record
  (`SessionLaunch::clearance`) now says what it was launched at. A failed Registry read stops nothing.
- A Codex thread in remote-hands mode no longer keeps a command tool on the Station. Its read-only
  sandbox left `exec_command` reading any file the Station's user can read on Linux (measured with
  Codex 0.164.0; on Windows such commands were refused by policy). `features.shell_tool=false` now
  takes it out, and what the handler's documentation said, that it could not be switched off, was wrong.
- The Stations guide said Stations speak `ai6-station/1` to each other. Nothing dials or listens on
  it: they coordinate through the Registry. `ai6 identity` and `ai6 peer` stay as they are.
- A terminal that reconnects replays from what it received. It started from, and followed, the board's
  sequence, so it could skip output the board had seen and it had not. A viewer whose position was
  trimmed from the gateway's history, or whose Session's sequence skips a number, is now told: DipTel
  gains `TerminalGap`, on a new channel 5 with `gap_frames` and `IncomingFrame::Gap`, which Universal
  Exports sends on attach and live, and Outer Office shows `[AI6: output is missing here]` there.
- Terminal output longer than the gateway takes in one frame arrives whole. `[publisher]
  terminal_bytes` defaulted to 1 MiB against the gateway's `frame_bytes` of 256 KiB, and the gateway's
  refusal ended publishing. It now defaults to 192 KiB, which with room for a frame's header is that
  256 KiB; registering a Session (`POST /v1/station/sessions`) answers `terminal_bytes`, what its
  frames may carry; the Station splits output to fit, and halves a frame the gateway still refuses.
- A Station keeps publishing through a gateway outage. One failed publication or one full queue used
  to end its publish thread until the Station restarted; a single `desk` Codex start could do it, its
  tool check's output filling the queue. Now it tries again with growing pauses (`[publisher]
  publish_retry_delay`, `retry_max_delay`), registers each live Session again when the gateway
  answers, and every `refresh_every` seconds for one that restarted during a quiet spell, with its
  brief and latest state, and goes on with its sequence. Output past `[publisher] queue` is dropped,
  oldest first; the Session's sequence skips a number there, a Session's latest state is never what
  goes, and `/internal/publisher` gains `lost_terminal_bytes`. Consecutive reads of a Session travel
  as one frame. Output past `pre_bind_terminal_bytes`, a Session changing its ID and a lock failure
  no longer stop publishing either. Failed input and control polls now back off too.
- **Security.** Codex's tool check no longer reaches a Session's viewers. `codex mcp list --json`
  prints each MCP server's environment values and `codex debug prompt-input` the thread's
  instructions, and both went through the terminal a Station publishes, so anyone with
  `session.read` on a `desk` Mission or an answer-only review on Codex could read them. Those
  commands now run through `AgentTerminal::spawn_private`, a new slot every implementer of the kind
  adds: only the handler reads its output. Treat a value an MCP server's environment held as read
  by those people if such Missions ran with a publisher.
- Resuming a Mission whose harness is still running no longer ends it. The old harness answers
  being stopped with the end of its turn, and that could fail the Mission with the new harness
  running, or refuse the resume. The old harness is now stopped once the new one has taken its
  place, and nothing it says after that counts. A Session that truly ends while its resume is
  under way refuses the resume (`409`), and the harness the resume started is stopped.
- A person stays signed in past the access token's hour. `POST /v1/auth/renew` moves the token's
  expiry on, up to `[gateway] session_max` (twelve hours) from signing in, with the same value, so
  her chat, her tools and a waiting proposal carry on. Outer Office renews `[refresh] renew_before`
  (ten minutes) ahead on its own timer, says once when the sign-in is about to end, and goes back
  to its last conversation after signing in again. `session_max = 0` turns renewal off
  ([Access and sign-in](https://jose-pr.github.io/ai6/access/#staying-signed-in)).
  (the Access and sign-in guide, "Staying signed in").
- Outer Office on the web stays signed in across a page reload. A browser's sign-in also gets an
  HttpOnly, `Secure`, `SameSite=Strict` cookie scoped to `/v1/auth`, which script on the page cannot
  read, and at startup the app asks the new `POST /v1/auth/resume` for a fresh token. The sign-in
  still ends `[gateway] session_max` after signing in, a resume cannot move that, and signing out ends
  the cookie and every token of that sign-in. This gives something up: someone with the browser open
  on that machine stays signed in until then, without a password. `[gateway] session_cookie = false`
  turns it off, and a reload signs in again. The desktop app, `ai6ctl` and API clients are unchanged.
  (the Access and sign-in guide, "Staying signed in").
- A long answer no longer loses Moneypenny's tools when her tool token's time passes: past it, the
  token of a running turn stays accepted while its Station is heard from within `answer_deadline`,
  and until the person stops it. Her Cable token follows the same rule.
- The access token's default and the ceiling of `ttl_seconds` are settings, `[gateway]
  access_token_ttl` and `access_token_max_ttl`, and a request may name a lifetime under a minute.
- A resume with no message of its own (a restarted Station's, or an operator's) tells the harness
  to carry on: Claude Code and Codex do nothing until they read a message, so the Mission sat
  `working` until it stalled. An interrupted turn that ends before the harness reported any
  Session is not left waiting for a resume that could never run.
- `ai6 runner connect` no longer waits for ever on a runner that accepts and stays silent: the
  `[runner]` setting `answer_wait` (10 s by default) bounds the read of its answer.
- A gated Codex thread's `apply_patch` no longer waits for a stall:
  `item/fileChange/requestApproval` is answered by the rule the Claude handler's gate keeps. An
  edit inside the working directory is accepted; a path outside it or a wider `grantRoot` is
  declined and the Agent told, since Codex applies an accepted patch wherever it points.
- A mirror is no duplicate of its own original, so a class authorisation `issue-create` can
  approve one; a second copy of the same issue still is.
- `own` means a comment AI6 wrote, decided by AI6's mark and never by its author, so one person's
  token works: that person's reply on a tracker is delivered like anyone's when `reply_authors` or
  the tracker's rules permit it. GitHub marks with its hidden comment; Jira with the comment
  entity property `dev.coqui.ai6`, set on every comment AI6 writes and read with
  `expand=properties`.
- A Source issue's labels no longer become a brief's required Agent tags, so anyone able to label
  an issue cannot fail its Mission, and AI6's own status labels cannot either. They stay readable
  to the Agent inside the fenced brief. A brief that never became a Mission reports that, not an
  empty Mission ID.
- A harness that reached no model no longer ends its Mission `done`: a Claude Code `result` with
  `is_error` or an `error_*` subtype is a failed turn, whatever its subtype says. Under strict
  exposure a Session keeps the credential its harness reaches its model with (its pool account, or
  a loadout secret in a provider credential variable), so a Source Mission can run; every other
  secret stays withheld.
- A stalled Mission can be resumed: the stall closes its harness and keeps its safe house, which
  is finished when the Mission reaches a final state, also when that is a cancel with no live
  Session. A refused resume says why: the Station logs the cause, and the operator's answer
  carries the provider's first line unless it holds something shaped like a secret.
- Interrupting a Mission leaves it `blocked` however the harness reports the end of the turn:
  Claude Code answers an interrupt with a result, which ended the Mission `done`. The Mission is
  blocked before the harness is told, with reason `interrupted`; the end of that turn closes the
  harness, and its Watchdog waits for the operator. Ctrl-C in a Session view does the same.
- A Claude Mission can be resumed: a resume no longer demands the provider Session ID before the
  harness's stream reports it, which Claude Code does only after reading a message. The ID is
  checked when it appears; a harness that resumed another Session is stopped and its Mission stays
  blocked, with reason `resume-refused`, nothing recorded.
- A Claude Mission can call its AI6 tools: the handler allows exactly the `ai6-cables` and
  `ai6-theater` servers with `--allowedTools`. Under `-p` Claude Code denied them, and the Mission
  went on to end `done` having done nothing.
- A Claude Mission's AI6 tools work from its first Session: the Cable endpoint is bound when the
  Session ID first appears in the harness's stream, and the ACP facade passes that ID on with the
  event that reported it. Until then every issue, Cable and green ink tool answered "Cable
  identity is unavailable".
- With `assistant = false` Outer Office no longer offers Moneypenny. `GET /v1/user/profile` says
  whether the gateway serves her (`moneypenny`); off, the app shows no card, button or chat, and
  Settings says so. On, she greets only once her socket is ready, and a socket that fails, closes
  or stays silent past `[chat] connect_timeout` shows **Try again** instead of an endless
  "Connecting…" and an uncaught exception.

### Added
- Outer Office has a **Quartermaster** group in its rail (one `OoRailGroup` entry) holding **Loadouts**, **Overlays**, **MCP Servers** and the Account Pools page, which moved out of People and policy. Each page lists its records with Add, Edit and Remove through the roster's record editor (a form from `record_forms.json`, no second one), at `#/loadouts`, `#/overlays` and `#/mcp_servers`, each taking `key`. A loadout shows its sandbox, MCP servers, overlays and secret names; an overlay its source or path, pin, the loadouts and Operations that issue it and, from each Station's check-in (`GET /v1/user/overlays`), the digest, skills and what it holds; an MCP server its command, the loadouts that issue it and a **List tools** button (`POST /v1/user/mcp/{name}/tools`) that draws the tools a Station lists, as plain text, or the reason it could not. The pages read through a small interface (`lib/quartermaster/quartermaster_api.dart`) and the web build does all of it. Moneypenny's `navigate` takes the three new pages.


- **Compartments: need-to-know access across Operations.** Clearance stays how far an Agent may act
  in its own work; a compartment says what one may know of, and say to, other Operations' work. It
  names what it grants (`mission.status`, `mission.read`, `product.read`, `cable.send`, `cable.read`,
  `mission.propose`; anything else is refused), what it covers (Operations, with what is under them
  unless `propagate = false`, or single Missions) and who is read in (`person:`, `group:`, `account:`,
  `operation:`, `mission:`, `agent:`). The record is the new `compartment` family, global, with a
  `min_clearance` and limits that each take `none`; looser than the default is a weakening. Every read
  and every Cable asks the provider what is granted at that moment, so a removed grant holds from the
  next call; a record that cannot be read grants nothing, and a provider that cannot be read refuses.
  Every crossing is written to the audit log before it returns, and a failed write refuses it.
- An Agent holding a compartment has `compartments`, `missions_in`, `mission_brief` and
  `mission_products` on its Session's MCP server. A brief or a product marks the Session
  `product:<operation>`. `propose_mission` takes `operation`, needing `mission.propose` there and
  clearance `00`; the proposal is untrusted intake in the target, exposed `brief:compartment`.
- Cable scope `compartment`, with its own fan-out and buckets across Stations, and replies that stay on
  the grant that opened the conversation. `discover_agents` shows Agents reached through a compartment
  by codename, Operation and Mission only.
- People: a compartment adds to the access policy for `mission.status`, `mission.read`, `product.read`,
  `cable.send` and `cable.read`, and nothing else. New actions `compartment.read`, `compartment.manage`,
  `compartment.cover` (an Operation's consent to be covered, not delegable by default), `mission.status`
  and `product.read`; routes `/v1/user/compartments`, `/v1/missions/{id}/products` and
  `/v1/missions?compartment=K`; `[gateway] compartment_audit`; `ai6ctl compartments` and `ai6ctl
  missions products`; a Compartments page in Outer Office, a chip on an Operation and a Missions filter;
  Moneypenny's `compartments` tool.
- A PostgreSQL configuration provider needs the new table `ai6_config_compartment` before the new
  binaries start: `CREATE TABLE ai6_config_compartment (scope TEXT NOT NULL DEFAULT '', key TEXT NOT
  NULL, definition TEXT NOT NULL, revision BIGINT NOT NULL, PRIMARY KEY (scope, key))`, as role `ai6`.

- `tools/sdk/`: `sdk.lock` names every SDK a build needs at exact versions, `bootstrap.sh` and
  `bootstrap.ps1` install them under one directory, verified, without touching the system or the
  shell profile, and `check_lock.py` holds the lock to the repository.
- Outer Office has a Linux runner. Linux, Windows and the web are its supported targets.
- Forms in Outer Office for adding, editing and removing Operations, Agents, Agent roles, cover
  policies and Moneypenny's settings, in place of the JSON box. Each form comes from the record's
  own type: `#[derive(ToValue, FromValue, Schema, Form)]` declares every field's title, words,
  default, choices and section once, and `GET /v1/user/roster/{kind}/schema` serves the schema and
  form to anyone with `roster.read`. Fields that name another record offer it, handlers and
  Stations come from what Stations report, what is rarely changed is folded, a refusal shows on the
  field it names, and a removal first says what names the record. **Add** and edit controls are on
  the Operations and Agents pages too. Rows show a summary in the fields' titles; a read-only "As
  configuration" view stays for copying ([Operations](https://jose-pr.github.io/ai6/operations/)).
- `If-Match` on `PUT` and `DELETE /v1/user/roster/{kind}/{key}`: the `revision` each record now
  carries, or `0` for one that must be new. A record changed since it was read answers `409` with
  `changed` and changes nothing; the app offers to reload. A write without it replaces what is
  there, as before.
- `handlers` on each Station of `GET /v1/stations`: the Agent handlers it reported at check-in.
- Records are read through Guatiao's value: a stored definition or a file becomes a value at the
  format boundary and the type comes from that (`FromValue`), so a refusal names the key in
  Guatiao's words, never the value. What is stored does not change. `RosterSettings` and
  `RosterBuilder::max_operation_depth` take a `Limit` and `WatchdogOverrides` holds `Seconds`.

- Outer Office signs in with a name and password on the web as on desktop, on a page of its own
  with the wordmark over the theme's wallpaper. A wrong password, the login limit's `429` (its
  `Retry-After` counts down and holds **Continue**), a refused origin and an unreachable gateway
  each say what happened. An organization proxy that vouches for the person keeps its button. The
  token still lives only in memory. The new `GET /v1/auth/methods`, which needs no token, says
  what `POST /v1/auth/login` accepts ([Access and
  sign-in](https://jose-pr.github.io/ai6/access/#signing-in-from-a-browser), with what a reverse
  proxy must pass).
- `[unex] ca_file` in `ai6.cfg` and `ai6ctl --ca-file` (`UNEX_CA_FILE`): a PEM file of certificate
  authorities trusted for Universal Exports besides the public roots, on every Station and
  `ai6ctl` request to it. A file that cannot be read or holds no certificate is refused at start,
  naming the path; a set `ca_file` is reported as a weakening
  ([Configuration](https://jose-pr.github.io/ai6/configuration/)).
- Moneypenny publishes pages: `publish_page` (a dashboard that reads live data through
  feeds, a report, or one file; from `personal/` or `scratch/` through the Station, or inline
  text), `unpublish_page` and `pages`. Universal Exports keeps them (`unex.cfg` `[pages]`,
  quotas and options in the roster's `[assistant.pages]`), expires them after a day unless
  the person remembers one, and serves each through a capability link under a CSP `sandbox`
  (an opaque origin: no cookie, storage or `/v1` of its host), optionally on an origin of its
  own, in a frame under a classification bar naming what she read. Only the person, and whom
  they share it with, opens a page; feeds run with the viewer's own permissions. Her conversation now lists what exposed
  it, and the Station names the web tool and host instead of `tool:outside-text`. Outer
  Office shows each page as a card (kind, size, expiry or Remembered, what she read, its
  feeds) whose Open launches it outside the app, with a menu to open it with the network
  off, remember, forget, share or delete it, and **Her pages** in her chat's menu lists the
  person's pages and those shared with them; `ai6ctl pages list | open | remember | forget |
  share | rm` does the same. A person shares their page (`PUT /v1/user/pages/{id}/shares`)
  with `person:`, `group:` and `account:` subjects, a compartment they are read into or an
  Operation where they hold `mission.read`, audited as `moneypenny.page.shared`; each viewer's
  feeds run with that viewer's permissions, a viewer no share names any longer loses the link
  at once, and `[assistant.pages] sharing = false` turns sharing off and shares grant nothing.
  A page is private: its address, `{pages base}/p/{id}/`, opens by itself (a bookmark, a
  reload, a new tab, another device), and every request under it names its viewer and checks
  the page for them: by the page authenticator (the `unex` record's `page_authenticator`, such
  as `coqui_access_mtls` on the gateway's own TLS, `[unex.tls]`, or `coqui_access_proxy`
  behind a front door), else by the page cookie a sign-in in a browser sets (`ai6_pages`,
  `HttpOnly`, `Secure`, `SameSite=None`, `Path=/pages/`, checked against the sign-in each
  request, ended by signing out). Neither counts under `/v1`. Anyone else gets what an unknown
  page gets (404), an ended sign-in is told it is signed out (403), and the page's files and
  feeds also need the view token the frame names for its viewer. A browser with no page cookie
  gets one by a hand-off: the desktop app, `ai6ctl` and the web app where pages have their own
  origin open an address with a single-use token (`POST /v1/user/pages/{id}/open`,
  `[assistant.pages] handoff_ttl`, `handoffs`), which sets the cookie and redirects to the clean
  address; both are audited. The link to
  send someone is the app's, `#/pages?page_id=ID`, which opens Her pages at that page after
  sign-in. A person may give a page a public link (`PUT /v1/user/pages/{id}/public`, the card's
  menu, `ai6ctl pages public`), which needs no sign-in, serves no feeds, lasts until turned off
  and is audited as `moneypenny.page.public`; `[assistant.pages] public = false` stops them, and
  a gateway serving pages on the API's own origin reports allowed public links as a weakening.
  A script in a file at the top of a dashboard reads a feed as `data/NAME`, and a bundle with a
  top-level `data/` directory is refused.
  `frame = false` drops only the bar: the page stays in the gateway's frame
  ([Moneypenny](https://jose-pr.github.io/ai6/assistant/)).
- Moneypenny's proposals show what they rest on and what they touch. A proposal records the
  read tools she called since the person's last message (each with its identifier arguments
  only), the conversation's exposure and what exposed it (`exposed_by`, `tool:NAME` or the
  Station's source as given), and the link of the page it changes (`opens`). The card reads
  "Proposal · needs ACTION on SCOPE", lists "Based on" her reads, offers an "Affects" chip
  that only opens the page, says how it stands in words with icons, answers Confirm once,
  and reads "Outcome unknown, check the page" after thirty seconds of applying. Every kind of
  chat entry has an icon and a semantics label from one table
  ([Moneypenny](https://jose-pr.github.io/ai6/assistant/)).
- Outer Office says how current and how complete what it shows is. Each source of the board
  (Stations, Sessions, Missions, held briefs, green ink, Mission proposals, timeline) settles
  on its own: a failed read keeps the last data and says "Last updated", a 403 hides it, a
  401 signs out and clears everything, and a strip appears only while the gateway is
  unreachable. Overview and the bell say nothing needs the person only when every attention
  source was read, and now include green ink requests and Mission proposals waiting, each
  opening its own request. A control the person asked for is sending, accepted, applied,
  refused or an outcome unknown, disables its Mission's menu while open, and lists under
  **Your requests** with **Check again**, which never posts twice. Times are relative with
  the exact local time on hover; search says it covers what loaded and opens with Ctrl+K.
- Outer Office's Missions page is a queue and its Mission, Station and Operation routes open
  detail views over what the board already holds. Rows say state, place and age (relative
  times with the exact local time on hover), sorted newest update first by default with ties
  in Operation and Mission order; the `queued` filter counts held briefs and Mission proposals
  with links to Briefings; **Mission details** shows every attempt with Station and Theater
  links and, for a queued Mission, where its Operation's placement stands; a Station shows
  Online or Dark, its last check-in, resources as sampled (or **Not reported**) and the
  Sessions running there; an Operation shows its access, Missions by state and recent
  activity ([Outer Office](https://github.com/jose-pr/ai6/blob/main/clients/outer-office/README.md)).
- A field runner speaks the Agent Client Protocol instead of its HTTP API: a Station connects
  over the loopback port, or through `ai6 runner connect` on a terminal its transport opens,
  attaches to a Session with `session/load` (the runner replays what the Station missed), and a
  newer connection takes a Session over from an older one. `ai6 runner call` and the HTTP
  routes are gone; the runner's `url` in `runner.json` is now `address`. The Theater `runner`
  settings gain `connect_timeout_ms`, `initialize_timeout_ms` and `request_timeout_ms`; the
  `station` record's `[runner]` table gains `pump_poll`, `feed_poll` and `replay_batch` (which
  replaces `page`), renames `call_margin` to `start_margin`, and loses `max_wait` and
  `call_output_bytes`, which only the HTTP API had a use for.
- The `acp` handler (`ai6-agent-acp`): any Agent Client Protocol agent (the Claude and Codex
  adapters, `gemini --acp`) is an Agent's handler, started with the Session's full
  environment and judged by the green-ink gate. Configured by the Agent's `handler_settings`
  (`command`, `args`, `env`, `meta`, option ids and timeouts).
- An Agent's `handler_settings` table configures its handler provider (the provider validates
  it). Operator terminal input to a Claude or Codex Session, which speak JSON on plain pipes,
  is no longer written to the harness's input: typed lines become messages and Ctrl-C
  interrupts.
- The Agent Client Protocol (ACP) wire in `ai6` (feature `acp`, part of `daemon`):
  `AcpSession` drives any ACP agent as an `AgentSession`, and `AcpFacade` serves any
  `AgentHandler` as an ACP agent, with AI6's environment, model, effort, policy and events
  carried in `_meta["dev.coqui.ai6/launch"]` and `_ai6/event`.
- Built-in access roles. The gateway's people roles are now `chief`, `controller`, `operator` and
  `auditor`: `chief` holds every action, is computed and never stored, and is named only in the
  top-level `chief` list (and `unex.cfg`), which no stored rule shadows; the other three are
  ordinary roles a first start seeds. New actions `access.read`, `access.manage` and
  `account.manage`; a role bound at an Operation grants only the actions that mean something
  there (`OPERATION_ACTIONS`). A change is guarded: an editor adds only what they hold, only a
  chief changes the chief list, and the last chief cannot be removed. `ai6::access_from_toml`
  returns an `EffectiveAccess` (the tiers evaluated together, with `explain`), replacing the
  bare `RoleAuthorizer`.
- Operation roles. An Operation has its own access policy, the `operation_access` record: roles
  and rules that only add to the global policy, hold only Operation actions within the global
  `delegable` cap (every Operation action but `access.manage` and `approval.class` by
  default), and bind only at the Operation or one under it. Whoever
  holds `access.manage` there manages them and can hand out only what they hold, down the
  Operations a grant reaches. A rule the tree or the cap leaves without effect is listed as
  orphaned and the rest of the record stays in force.
- Access administration through Universal Exports. A first start with user access seeds the
  `controller`, `operator` and `auditor` roles (audited `access.seeded`); `unex.cfg [access] chief`
  names subjects that are always chief. `GET/PUT /v1/user/access` (roles, rules, the delegation
  cap, the chief list, `check`) and `/v1/user/operations/{id}/access` change the policy under an
  `If-Match` revision and the no-escalation guard, audited; `/v1/user/accounts` makes, disables and
  resets accounts (a password is shown once, never audited), with the `unex` record's `accounts`
  provider. Moneypenny reads with `access` and proposes with `propose_access_change` and
  `propose_account_change`; a reset password reaches only the app. `ConfigProvider::put_if` stores
  a record only when it is the one the writer read. `[text] access_name_bytes` in the `unex`
  record (128 by default) bounds a role name, an Operation ID or an account name in these routes.
- `ai6ctl access` (show, role set and remove, rules export and import, delegable, chief, check)
  and `ai6ctl accounts` (list, create, disable, enable, groups, reset-password), and an Access
  page in Outer Office: roles with a switch per action greyed where you could not give it, the
  ordered rules, the cap, accounts and a Check, for the global policy and for one Operation.
- The issue policy and a tracker instance's settings are declared once, on their structs, with a
  title and a description on each key; the tables in the Operations guide are generated from them
  and a test fails when they differ. The GitHub provider asks for REST API `2026-03-10`, whose
  issue creation carries no deprecation; `2022-11-28` sunsets on 2028-03-10.
- Trackers: a second Guatiao kind (`ai6_tracker`) the `github` and `jira` providers serve
  beside `ai6_source`, built from the same `sources.<name>` table and token. A Tracker reads
  an issue, lists the replies that may answer a question, posts and edits a comment, changes
  labels, assignees, state or a workflow transition, creates an issue (a child under a
  parent) and links issues; what an instance can do is discovered, and a call it cannot make
  fails naming what it can. An instance is named by its key under `sources`, `provider`
  picks the provider (default: the key), and `intake = false` keeps it out of polling. A
  Mission's outcome is a comment plus the instance's `status_labels` and `status_transitions`
  entry for it, replacing `done_label`, `failed_label`, `done_transition` and
  `failed_transition`; `Source::report` and `CxReport` are removed. Jira Cloud text takes
  headings, lists, code blocks and links.
- Linked issues and the outbox. A Mission that starts from an issue is linked to it (a
  Registry record on the file and SQL Registries; a link names a tracker instance and an item
  and how the issue relates to the Mission), and AI6 keeps the issue current: by default one
  status comment edited in place as the Mission works, waits or pauses, the instance's status
  labels and transitions, and the report as a new comment. Every write to a tracker is an
  outbox entry that only the Headquarters Station sends, fenced by the election term, audited,
  rate limited, retried with a doubling delay, and settled once across a Headquarters change.
  `[operation.ID.issues]` sets how much is written and its bounds; looser values are reported
  at start and at check-in. `CableStore::take_cable_quotas` is renamed `take_quotas`.
- Agents split work across trackers: `issue_create`, `issue_split` and `issue_mirror` ask for
  issues a person approves, or a class authorisation `issue-create` for an unexposed Session with
  no findings, or none under `create = "direct"`, a reported weakening. Children go under their
  parent where the tracker can; a mirror lists what it cannot carry and leads the original to the
  copy. A created issue never starts work: intake labels are stripped, and only an approval with
  `mark_ready`, which also needs `mission.create`, adds them. Caps per Mission and per day and the
  depth of a split are refused at the call
  ([Linked issues](https://jose-pr.github.io/ai6/missions/#linked-issues)).
- People work a Mission's issues: `issue.link`, `issue.comment`, `issue.update` and `issue.create`,
  seeded on controller and operator and delegable, with routes under
  `/v1/user/operations/{op}/missions/{mission}/issues`, `/v1/user/operations/{op}/issues` and
  `/v1/user/operations/{op}/issue-proposals`, `ai6ctl mission issues`, `ai6ctl issues` and
  `ai6ctl issue-proposals`, Moneypenny's `issue_proposals` and `propose_issue_*`, and Outer Office's
  Linked issues on Mission detail. A person's comment carries their name in a footer, and on an
  issue with an open question it answers it as an operator's text. A PostgreSQL Registry needs the
  new `ai6_issue_*` tables and `ai6_mission_issues` from `schema/postgres.sql`, created as role `ai6`
  with every Station and gateway stopped.
- Agents work their issues. A Mission linked to issues gives its Agent `issues`, `issue_read`,
  `issue_comment`, `issue_request_info`, `issue_update` and `issue_link` on its Session endpoint:
  comment on the source, a related issue a person accepted and the children it created, ask a
  question (the Mission blocks with reason `issue` until a permitted reply, an expiry that resumes,
  fails or keeps waiting, or a withdrawal), and change labels within the instance's `agent_labels`.
  Closing, reopening, assigning and an unlisted transition wait for green ink (`issue-close`,
  `issue-assign`); an exposed Session's post outside its own issue waits too (`issue-comment`,
  exposure restriction `issues`). Everything an Agent writes is checked first for secret values,
  credential shapes, invisible characters and links to other hosts. The Headquarters Station reads
  comments; replies from the issue's author or reporter, a maintainer or a listed login reach the
  Session as fenced untrusted text and mark it exposed (`issue:TRACKER`).
- Operations nest ([Subordinate Operations](https://jose-pr.github.io/ai6/operations/#subordinate-operations)).
  An Operation's `parent` names another Operation; a child layers its keys over its
  ancestors' (tables merge, scalars replace, the nearest wins; `inherit = false` opts out), a
  rule, pool glob or Cable grant on a parent reaches the Operations under it
  (`propagate = false` on a rule stops that), and a missing parent or a cycle refuses the
  roster. `max_operation_depth` bounds the depth (default 64). Universal Exports lists
  Missions by subtree and serves an Operation's effective policy and where each key comes
  from; `ai6ctl operations` and Outer Office show the tree.
- Every limit, pace and size the code fixed is a setting, its default the value it had, and
  a bound can be taken away where a bound makes sense (`null`, or `"none"` in TOML) with the
  loosened ones reported as weakenings. Bootstrap files hold what starting needs: the
  Registry's and the configuration provider's limits (`[registry.limits.*]`, `[provider]`) and
  `unex.cfg`'s `proxy_secret_min_bytes`. The `station` record gains `[scheduler]`, `[publisher]`,
  `[sources]`, `[transports]`, `[recovery]`, `[vetting]`, `[accounts]`, `[approvals]`,
  `[harness]`, `[provision]`, `[secrets]`, `[terminal_output]`, `[green_ink]`, `[detached]`,
  `[runner]`, `[audit]`, `[theaters]`, `[theater_tools]` and `[head_of_station]`, and
  `[providers.<id>]` tables that configure the handlers, terminals, safe houses and `local`
  transport it builds; the `assistant` record gains `[limits]`, `[desk]` and `[gateway]`; the
  `cables` record its body size and lifetimes; the `unex` record `[gateway]`, `[controls]`,
  `[timeline]`, `[login]`, `[text]` and `provider_config_depth`. Providers take their own
  bounds as config keys (`claude`, `codex`, `pipe`, `pty`, `git`, `copy`, the transports, the
  GitHub and Jira Sources and the ephemeral container provider), `OO.cfg` gains `[refresh]`,
  `[controls]`, `[pages]`, `[terminal]` and `[limits]`, and `ai6ctl` takes `--timeout` and
  `--poll-interval`. The ceilings and floors that refused a value as too loose or too tight are
  gone (a minimum clone timeout and secret lease, the secret broker's one-hour ceiling, the
  Source poll minimum, the gateway's 1 MiB frame and 300 second TTL ceilings, and the like);
  only nonsense, such as a zero where nothing could pass, is refused. The public constants that
  became settings are removed (`STDERR_TAIL_BYTES`, `MIN_PROXY_SECRET_LEN`,
  `DEFAULT_TIMELINE_PAGE`, `MAX_TIMELINE_PAGE` and others), `run_process` takes the reader grace
  and `with_proxy_secret` the least size. The wire contract's frame sizes (`ai6-diptel`) stay
  fixed, since the Dart client shares them. See
  [Configuration](https://jose-pr.github.io/ai6/configuration/).
- Configuration moved to bootstrap files and a configuration provider
  ([Configuration](https://jose-pr.github.io/ai6/configuration/)). A Station and the `ai6`
  command read `ai6.cfg`, Universal Exports `unex.cfg`, and Outer Office `OO.cfg`, each found
  by `--config`, a variable (`AI6_CONFIG`, `UNEX_CONFIG`, `OO_CONFIG`) or the user's then the
  system's configuration directory, holding only what starting needs: locations, listeners,
  directories, and secrets as references to a file, a variable or an inline value (the last
  two reported as weakenings). Everything else is a record in one provider every Station reads:
  a directory of family files in TOML, JSON or YAML (`FileProvider`) or SQLite and PostgreSQL
  tables (`SqlProvider`), each record global or one Station's own: Operations, Agents, roles,
  covers, Moneypenny's settings, Theaters, loadouts and pools, Cables, provider pins, the
  Station's runtime settings, its TLS policy (`tls`, reported at check-in as `tls_weakened`),
  and Universal Exports' sign-in and role policy (`unex`, `access`). `ai6 config
  path|show|import|export` read and write them. `ConfigSource`, `TomlConfigDir`,
  `SqlConfigSource` and `MemoryConfigSource` became `ConfigProvider`, `FileProvider`,
  `SqlProvider` and `MemoryProvider`; a singleton record is keyed `settings`.
  Removed: the flags `--config-dir`, `--config-poll`, `--headquarters-lease`,
  `--max-concurrent-missions`, the watchdog flags, `--role`, `--label`, `--terminal`,
  `--resources-every`, `--safe-house-cache`, `--safe-house-cache-age` and `--plugin-pins` of
  `ai6 serve` (the roster's `--config` is now `--provider`); `--port`, `--roster`,
  `--plugin-pins`, the sign-in, login-limit, access-cache and assistant flags of
  `universal-exports`; the runner's `--plugin-pins` (now `--pins`); the variables `AI6_HOME`,
  `AI6_STATE`, `AI6_REGISTRY`, `AI6_CONFIG_DIR`, `AI6_STATION_ID`, `AI6_CONFIG_PASSWORD`,
  `AI6_REGISTRY_PASSWORD`, `AI6_ACCESS_TOKEN` (now `UNEX_ACCESS_TOKEN`) and every
  `AI6_EXPORTS_*` (`ai6ctl` reads `UNEX_URL`, else `ai6.cfg`'s `[unex] url`); `password_file=`
  in SQL locations; a pin set's `profile`, which is each host's own `[plugins] profile`.
- The Station API asks every `/internal` request for `Authorization: Bearer TOKEN`, the token
  in `api-token` under the Station's state directory, made on first start; `/healthz` stays
  open. Universal Exports accepts an identity its reverse proxy asserts only with
  `X-AI6-Proxy-Secret` equal to `AI6_EXPORTS_PROXY_SECRET` (required with
  `AI6_EXPORTS_PROXY_USER_HEADER`, at least 32 characters).
- `assistant.denied_networks` (and in group and person tables, which only add to it): the
  categories `loopback`, `private`, `link-local` and `metadata`, networks, addresses and host
  names Moneypenny's web tools and scripts may not reach. Empty by default: `open` reaches
  everything the Station reaches, the Station itself included. Her WebFetch gate checks a name
  by every address it resolves to.
- Her scripts read only what an interpreter needs (not `/etc`, `/opt` or `/dev` whole), each
  interpreter's install directory, and never AI6's state directory or the Station's own program,
  under Claude Code and Codex alike.
- The `pipe` terminal keeps a program's standard error on its own pipe by default
  (`stderr = "tail"`) and adds only its last lines after the output ends; it starts the program
  alone (its own session, no inherited descriptor or handle) and kills processes that left its
  process group.

- Universal Exports keeps its Directory's lookups and a plugin Authorizer's decisions for a
  few seconds (coqui-access-kit's `Cached`; `AI6_EXPORTS_ACCESS_CACHE_TTL` 5 s,
  `AI6_EXPORTS_ACCESS_CACHE_NEGATIVE_TTL` 1 s, `AI6_EXPORTS_ACCESS_CACHE_ENTRIES` 10 000, `0`
  turning one off), and reports a longer lifetime at start. `Plugins::cached_directory` and
  `cached_authorizer` load a provider that way.
- Outer Office (short name OO) is the Flutter desktop and web operator app, in
  `clients/outer-office` (Dart package `outer_office`); Moneypenny is the AI assistant
  inside it. Its build defines are `OO_API` and `OO_DEMO`.
- Outer Office takes the design kit's look: six themes (Night Ops, the default, Black Ops,
  Dusk, Classic, Light, Red File) or the system setting, chosen by sight (a miniature of
  each theme with its name, character and a check mark) from the top bar's gear or the
  operator menu and stored as `oo.theme`, with every text colour at WCAG AA where it is
  drawn (panels over art included), a chart palette per theme that stays apart for
  colour-blind readers, the system's reduced motion honoured and its high contrast
  dropping every glow, gradient and picture; pale cartographic hero art for Light and
  Classic; accent edges and glow only on the selection and the primary action; the
  **Wallpaper** switch (`oo.backdrop`) for the art behind sign-in, the Overview hero and
  empty pages; the kit's icons; and a rail of twelve pages
  (new Overview, Operations and Sessions pages; Agents, Green Ink, Briefings and Roster take
  Administration's tabs; Theaters, settings and placement are tabs of Stations) that has
  labels from 1200 px, is compact from 900 px and sits behind a menu button below that.
  It opens on Overview, whose attention list includes the briefs vetting holds, read with
  the board from each Operation where the person has `mission.create`.
- Outer Office pages are routes: a closed set of pages, each with typed optional filters
  (`app:/missions?operation_id=G&state=failed`), the same in Moneypenny's links, the page
  context sent with each message and web URLs (`#/missions?operation_id=G&state=failed`).
  Every filter shows as a removable chip with **Clear filters**; a page change is a browser
  history entry and a filter change replaces it; **Copy link** copies the page's web link;
  a URL that is not a route opens Overview and says so. Universal Exports and the app parse
  routes alike, tested on one fixture. The old `app:/missions/OP/ID`, `app:/stations/ID` and
  `app:/theaters/ID` links are refused, and a Moneypenny message carries `route` (the
  route's JSON form) instead of `page`. Every column of the Sessions table sorts through
  the route. Board Sessions (`/v1/board`) carry `station_id`, from their Registry record, and
  `agent`, from their Mission's brief, which the Station and Agent filters read. A route's
  `text` filter is at most 128 bytes by default: the `unex` record's `route_text_bytes` and
  `OO.cfg`'s `[routes] text_bytes` set it.
- Outer Office makes no request outside its own origin by default: it bundles Roboto and
  its icons, and the web build loads CanvasKit from `canvaskit/` and fallback fonts from
  `assets/fonts/fallback/`. `[assets] cdn = "fonts"` or `"all"` in the `OO.cfg` beside
  `index.html` opts in to Google Fonts, or to it and Flutter's CDN for the engine.
- Moneypenny's chat in Outer Office moves like an editor's chat view: hidden behind the
  top-bar button (with a dot when she answered or proposed something meanwhile); docked
  beside the page from 1200 px, resizable from 320 to 720 px by its drag handle or the arrow
  keys, a modal sheet from 900 px and full screen below; expanded into the centre, the rail
  kept and the page left as it was; or, on desktop, in her own window. Ctrl+Alt+I (⌃⌘I on
  macOS) opens, focuses or hides it, Ctrl+Alt+Shift+I expands it, Ctrl+Alt+O pops it out or
  brings it back, Esc steps back; Enter sends and Shift+Enter starts a new line. Each
  person's layout and width are kept on each device as `oo.chat.<person>`. `OO.cfg`'s
  `[chat]` sets its sizes (the docked width and its limits, the arrow-key step, the page's
  minimum beside it, the expanded text column, her window's size) and transition time.
  Overview, Sessions and Missions lay out by the width the page has, so a docked chat never
  squeezes them. In the demo (`OO_DEMO=true`) she answers from a scripted sample
  conversation, labelled as such, with no network and no effect.
- The Outer Office web build serves the Noto fallback fonts itself (727 files, 34.4 MiB,
  OFL-1.1), so text in other scripts and emoji render with no outside request;
  `tool/cdn_files.dart fill` puts them in after `flutter build web`, from the `deps`
  branch's `cdn/` or downloaded, each checked against `tool/cdn_files.json`. The bootstrap
  passes its configuration to `initializeEngine`, without which the engine fetched
  fallback fonts from Google Fonts even under the default.
- Moneypenny's views gain stacked bar and pie charts, a `schedule` of bars over time, a
  `graph` of nodes and edges (layered or a tree) and `svg` drawings. Universal Exports admits
  only an allow-list of SVG drawing elements and presentation attributes, refuses anything
  else with the reason (script, style, event attributes, `href`, images, `use`, animation,
  filters, DOCTYPEs and entities) and keeps the drawing written out again; the app draws it
  with `flutter_svg` and loads nothing. Charts are drawn with `fl_chart`, graphs with the
  app's own layered layout. Every chart, schedule and graph has **Show as table**. A view
  built in a conversation that read outside text carries `exposed: true`, and the app frames
  it with a warning. Her `missions` tool takes the Missions page's filters (state, Station,
  Agent, text) and filters as the page does; the gateway's route code and the app's
  `routeMissions` are held to one shared fixture. The bounds of her views are settings,
  `[assistant.views]` (`AssistantViewLimits`, `AssistantSettings::views`, `ViewLimits`,
  `AssistantConfig::with_view_limits`), sent to the app with each conversation.
- Moneypenny points to pages: her `navigate` tool (`{"to": ROUTE, "label": TEXT}`) offers an
  app route, checked as every route is, with a label of at most `[assistant.views]
  navigate_label_bytes` (120 by default), as a `navigation` entry the app shows as a card with
  the page and its filters as chips and **Open**. Opening only reads and is not audited; it
  is a browser history entry, docks an expanded chat and marks the page **Opened by
  Moneypenny**, as her links do. A per-person choice in her menu, **Open Moneypenny's links
  at once** (`oo.chat.<person>.follow`, off by default), opens a card as it arrives, never
  one offered after she read outside text or while a dialog covers the page. Her
  instructions say to offer the route of the records she summarises and to say when a tool
  cut what she read; her `audit` tool takes an Operation or a Station as the Audit page does.
- Moneypenny runs on Codex with scripts and her workspace. With interpreters, the Codex
  handler admits Codex's code-mode tools (`functions.exec`, `functions.wait`) inside Codex's
  own sandbox, a permission profile (`ai6_assistant`) that denies the filesystem but the
  platform's paths, her working directory (read) and `personal/` and `scratch/` (write), with
  only the script environment kept (`ai6::SCRIPT_ENVIRONMENT`, shared with Claude Code) and,
  on Windows, `windows.sandbox = "mxc"`; each such start is reported as a weakening, since any
  command runs inside the sandbox. Scripts on Codex get no network under any policy. Her
  context file reaches Codex as developer instructions; her server's tools are approved
  without asking (`default_tools_approval_mode = "approve"`); commands are reported as the
  tool `exec_command`, which counts as `Bash` does for exposure; a `propose_shared_change`
  call is read from Codex's `mcpToolCall` item for its shared-change base.
  `AgentHandler::assistant_scripts` for Codex asks `codex sandbox -P` whether the sandbox
  runs. New `AgentHandler::assistant_skills`: a Station installs no skill for a handler that
  cannot keep to the catalog (Codex) and tells her so.
- A change to a shared repository records what the file held when Moneypenny made it. As a
  Station sees her `propose_shared_change` call, it reports the file's SHA-256 in her
  `shared/<group>/` checkout, or that there was none (`AssistantEvent::shared`,
  `AssistantSharedBase`); Universal Exports attaches it to the change as
  `AssistantChange::base`, waiting up to five seconds for the report and refusing the call
  without one. The commit is refused, nothing written, when the repository's `main` has
  changed that file since.
- Moneypenny runs scripts and reaches the web on Claude Code, inside its sandbox and within
  the roster's `[assistant]` keys `interpreters` (`["python3"]`), `network` (`limited`,
  `denied` or `open`), `allowed_hosts` (none) and `unsandboxed_scripts` (false), which
  `[assistant.group.<group>]` and `[assistant.person.<id>]` tables may narrow and never widen
  (a widening table fails the roster load naming the key; `AssistantSettings::reach_for`,
  `AssistantNarrowing`, `NetworkPolicy`). Universal Exports sends each message's reach
  (`AssistantJob::reach`, `AssistantReach`), with the person's directory groups
  (`AssistantJob::groups`) so the Station re-caps by the same tables and refuses rather than
  skip a per-group narrowing it cannot apply; a job with no person takes the strictest reach.
  The Station recomputes the cap on every message and restarts the harness when it changed.
  Claude Code gets `Bash` allowed only as `Bash(<interpreter> *)` under `dontAsk`, a sandbox
  that exits rather than run unsandboxed and denies reads everywhere (`denyRead: ["/"]`) but
  the working directory and the system directories an interpreter needs, so the Station user's
  home, AI6's files, `/proc` and other conversations stay unreadable; writes only in her
  working directory, never a `.git` under it; the model credentials and every non-essential
  environment variable hidden (`credentials.envVars`); and each conversation its own temporary
  and Claude Code configuration directory (`credentials.files`), so transcripts and any stored
  login are isolated. `WebFetch` is held to the allowed hosts by a `PreToolUse` hook (`ai6
  assistant web-gate`), which also refuses this deployment's own hosts, loopback and the
  metadata address even under `open`; `WebSearch` only under `open`. A Station whose harness
  has no sandbox (native Windows, or Linux without `bwrap` and `socat`:
  `AgentHandler::assistant_scripts`) starts her without scripts and tells her so, unless
  `unsandboxed_scripts` allows them, logged as a loud weakening; `network = "open"` and a shell
  interpreter are weakenings too. A `WebFetch` or `WebSearch` call, or a script that can reach
  a host, exposes the conversation at once, with or without a workspace, and the hold on her
  Cables sees it the same turn.
- Moneypenny's skills come from an allow-listed catalog in the global `agents.toml`:
  `[assistant.skills.<name>]` with `path` (absolute, or relative to the configuration
  directory) and `pin`, the digest `ai6 assistant pin-skill DIR` prints
  (`ProjectManifest::read_tree`, `SkillEntry`). The roster load reads each skill's `SKILL.md`
  and refuses a skill without a pin, one whose front matter does not name it or has no
  description, and one whose front matter has any key beyond the inert ones
  (`SKILL_INERT_KEYS`; `allowed-tools`, `hooks`, `shell`, `model` among those refused) or that
  injects a command (`` !`…` ``, `` ```! ``), naming it; `skills_unpinned` and
  `skills_allow_tools` let them load and are reported as weakenings. Every catalog skill is
  given to everyone unless an `[assistant.group.<group>]` or `[assistant.person.<id>]` table
  narrows `skills` (`AssistantNarrowing`, `AssistantSettings::skills_for`); Universal Exports
  sends the person's in `AssistantJob::skills`, and a Station refuses a name its own roster
  does not give the person (its catalog less its own tables for the job's directory groups)
  and restarts the harness when the skills changed. These are the tables that narrow her
  scripts and network. At each harness start the Station copies each into the working directory's
  `.claude/skills/<name>/`, never through a link, and checks the copy against its pin and its
  `SKILL.md` again; a skill that fails is left out with `ai6: assistant skill <name> does not
  match its pin` (or why it was not installed), a `provider` finding in the Station's logbook
  and a notice in the conversation. `.claude/` is a plugin named `ai6`
  (`AssistantMode::skills_dir`), and her standing text lists the skills. The Claude handler
  offers `Skill` with `Skill(ai6:<name>)` allowed, passes the directory with `--plugin-dir`
  (under `--restricted`, Claude Code 2.1.311 loads no other skill: not the working
  directory's, the user's or an installed plugin's), and sets `disableSkillShellExecution`
  unless `AssistantMode::skill_commands`. The Codex handler still refuses skills.
- Moneypenny keeps each person's work and memory in their own repository. The global
  `agents.toml` takes an `[assistant]` table (`ai6::AssistantSettings`, also
  `RosterBuilder::assistant`): `personal_repo` (`{person}` or `{person_digest}`; a local or
  `file://` repository is created bare on first use, private to the Station user on Unix), `[assistant.shared.<group>]` and
  `[assistant.org]` repositories (`write = false`), and `allow_elevated` (false). Universal
  Exports sends each message with the person's workspace (`AssistantJob::workspace`); the
  Station clones `personal/` and `shared/<name>/` into the conversation's directory, writes
  `CLAUDE.md` (importing `memory/MEMORY.md`), `AGENTS.md` and a context file beside it, and
  after each answer commits `personal/` to `main` as the person with a `Via: Moneypenny
  (conversation <id>)` trailer, replaying once and falling back to
  `moneypenny/<conversation digest>`. Changes to `memory/` are set aside and reported
  (`memory_changes`): committed at once in a conversation that has read nothing others wrote,
  a `memory_commit` proposal once it has, and a confirmed one commits exactly the confirmed
  files. A memory change records what each file held when it was made
  (`AssistantChange::base`, checked through `CheckpointFile::base`), and its commit is
  refused when one has changed on `main` since. `propose_shared_change` proposes a change to a group's shared repository for its
  members, or commits it at once (audited `moneypenny.shared.write`) when the group's
  repository has `write = true`. `{person}` takes lowercase identifiers only;
  `{person_digest}` works for all. A Station takes only the repositories its own roster gives
  the job's `person_id`. Her repositories' git directories live beside her workspace, every
  Git command the Station runs on them has hooks, filesystem monitors, filters (Git LFS
  among them) and links off (a committed link is checked out as a plain file), the Station never reads, writes or removes
  anything in her workspace through a link, junction or other reparse point, and paths with
  a name starting with `.` are neither written by her nor committed. A starting desk removes
  what desks that are gone left in the temporary directory.
- A SQL roster keeps the `[assistant]` settings as one record of the new kind
  `ConfigRecord::Assistant` (`assistant`, `ConfigRecord::ASSISTANT_KEY`), the row
  `assistant` of `ai6_config_assistant` in SQLite and PostgreSQL, checked with
  `AssistantSettings::validate` like any other change; without it the roster has the
  defaults. `TomlConfigDir::definitions` lists the global `[assistant]` table under the same
  kind. The roster routes take `assistant` (`/v1/user/roster/assistant/assistant`, under
  `roster.read` and `roster.manage`) and an accepted edit answers with the settings it loosens
  (`RosterChange::weakened`); Moneypenny's `roster` and `propose_roster_edit` tools take it
  too, a proposal naming each weakening in its summary.
- The person reads and changes Moneypenny's memory of them from the app: Universal Exports
  serves `GET /v1/user/assistant/memory` (the files of `memory/`, their sizes and the commit
  `main` is at) and `GET`, `PUT` (`{"content", "message"?, "base"?}`) and `DELETE`
  `/v1/user/assistant/memory/{path}`, each a memory job (`AssistantJob::memory`,
  `ai6::MemoryOp` with `MemoryAction::{List, Read, Write, Forget}`, answered with
  `AssistantEvent::memory`, `ai6::MemoryAnswer`) for the Headquarters Station, else the first
  healthy one, within 30 seconds (`504` otherwise). The Station works in a clone of the
  person's repository of its own and commits a write or a "forget" to `main` exactly, authored
  by the person with `Via: Universal Exports` in the message, never to a fallback branch; a
  write whose `base` the file no longer holds is refused (`409`). A person's memory is theirs
  alone: the new action `assistant.memory.admin` on `config:assistant` reads another
  person's (`?person=<id>`), audited `assistant.memory.read`, and nobody changes another's;
  the person's own changes are audited `assistant.memory.write` and
  `assistant.memory.forget`. The app's **Ask Moneypenny** menu opens **Her memory of you**:
  list, open, edit and save, add, and forget after a confirmation, with Universal Exports'
  own words when it refuses.
- Outer Office's Roster page lists Moneypenny's settings (the `assistant` record),
  edited under its fixed key `assistant` and added only while there is none, and after an
  accepted edit shows each setting the stored record leaves looser than its default.
- One record of a Moneypenny conversation's exposure, `Conversation.exposed` in Universal
  Exports, carried to the Station as `AssistantJob::exposed`: every read tool sets it but
  `field_guide`, `profile` and `station_settings`, and the Station sets it (`POST
  /v1/station/assistant/exposure`, read with `GET`) when she reads a file her repository
  records as written while exposed (`.moneypenny/outside-text/`, one entry per file, which
  conversations add to at once without replacing each other's): a `Read` or `Edit` of it, a
  `Grep` or `Glob` whose search covers it, a call whose input cannot be read, or a
  `MEMORY.md` that imports it. Reading other files does not. Group and organisation
  repositories are trusted text and expose nothing.
- An assistant mode names the directories she may write (`AssistantMode::files`) and a
  context file (`AssistantMode::context_file`): Claude Code gets its file tools under
  `--permission-mode dontAsk` with `Edit(/<dir>/**)` rules and the file through
  `--append-system-prompt-file`; every assistant Session runs with
  `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`. The Codex handler refuses both.
- A Station running elevated (root, or an administrator's elevated token on Windows;
  `ai6::station::elevation::is_elevated`) refuses every assistant job unless
  `assistant.allow_elevated` is set, which is logged as a weakening at each harness start and
  published at check-in (`assistant_weakened`) with the other `[assistant]` weakenings.
- The `git` safe house clones a repository (`SafeHouseSpec::clone`, a URL or local
  repository, created bare on request) and saves to a branch it shares
  (`CheckpointSpec::branch`): it commits in place, pushes as a fast-forward, replays once on
  a refusal, then pushes to `CheckpointSpec::fallback`; with `CheckpointSpec::record` the
  commit also records each file it adds or changes in a directory, from what it commits, and
  `CheckpointSpec::exclude` leaves paths out. The `copy` safe house refuses a clone.
- Moneypenny sends and reads Cables for the person she talks to. New access actions
  `cable.send` and `cable.read` on `operation:<id>` (in `ai6::ACTIONS` and the profile's
  Operation grants) bound what she may do; each `AssistantJob` carries the person
  (`person_id`) and the Operations where they hold either (`cables`, at most 64,
  `AssistantCableGrant`). With any, the Station serves her conversation a second MCP server,
  `cables` (`AssistantMode::with_cables`, environment `AI6_ASSISTANT_CABLE_MCP_URL`/`_TOKEN`),
  whose `discover_agents`, `send_cable`, `read_cables`, `acknowledge_cable` and
  `reply_to_cable` name an Operation and act as her Agent for the person, under the Station's
  `cables.toml`, quotas (the sender quota per person) and fan-out. A Cable sent for a person
  carries `on_behalf_of` (`CablePrincipal::with_on_behalf_of`, `Cable::on_behalf_of`,
  `CableDelivery::sent_as` `"<agent> for <person>"`), reaches only Agents of its Operation,
  and its reply only the conversation that sent it; her conversations
  (`CableEndpoint::with_conversation_only`) are in no other audience. The relay writes its
  audit record (`cable.send`, the person as actor) before storing it and refuses the send when
  it cannot (`CableRelay::with_person_audit`); Universal Exports audits it too
  (`moneypenny.cable.sent`). Before every Cable call the Station asks Universal Exports
  (`GET /v1/station/assistant/exposure` with `operation`, which then also answers `send` and
  `read`) whether the person may still send or read in that Operation, and refuses without an
  answer; the endpoint's token expires with her MCP token. `CableRelay::inbox_from` reads one
  Operation's Cables and leaves the rest undelivered.
- A Cable body exposes her conversation too: the Station shows one only after Universal
  Exports has recorded the exposure (`POST /v1/station/assistant/exposure`). In an exposed
  conversation a Cable she sends or replies with is held by the Station and shown as a
  proposal (`EVENT_CABLE_PROPOSAL`) with its recipient, lifetime and
  text, whose digest (`AssistantCable::request_digest`) Universal Exports checks against what
  it shows; the person confirms it (checked again, audited `moneypenny.confirmed`, then sent
  through a `cable_confirm` job within the answer timeout) or cancels it (`cable_discard`).
  Held Cables live in the Station's memory for at most an hour and never survive the harness;
  at 32 held Cables or 32 waiting proposals a new one is refused rather than one dropped. A
  control job's answer is taken only from the Station it was given to.
- Outer Office uses the Outer Office icon for its web favicon, web app icons (with maskable
  versions) and Windows application icon. Moneypenny's chat shows her own icon as an avatar
  beside her messages (labelled "Moneypenny" for screen readers).
- Moneypenny's answer can be stopped: the app's **Stop** button, in place of Send while she
  answers, sends `{"type":"interrupt"}` on the chat socket, which acts only on the socket's
  own conversation and is a no-op (`stopping: false`) when nothing is being answered. A
  message no Station has accepted is withdrawn; otherwise Universal Exports queues an
  interrupt job (`AssistantJob::interrupt`) for the Station running her harness, whose
  desk calls the handler's interrupt (stream-json for Claude Code, `turn/interrupt` for
  Codex) and reports the turn as `interrupted` (`EVENT_INTERRUPTED`). The conversation
  shows a `notice` entry, the harness stays up for the next message, and she is told the
  person stopped her. The Station reports a message `accepted` before anything her harness
  says about it, and nothing of a turn whose `accepted` Universal Exports refused.
- `POST /v1/user/operations/{operation}/missions/{mission}/actions` answers `404` for a
  Mission nothing knows (no Session record, brief lease, queued brief of the Operation or
  board entry) before anything is audited or queued; the Headquarters Station takes only
  known Missions no other Station holds.
- On Unix, killing a `pipe` or `pty` Session also kills the processes that left its process
  group (`setsid`, `setpgid`): every process whose parent is in the tree is found and stopped
  before all are killed.
- The `pipe` terminal starts its program alone. On Unix the program leads a session of its
  own and inherits no descriptor but its standard streams; on Windows it inherits only its
  three standard handles (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`) and is inside its Job Object
  from its first instruction (`PROC_THREAD_ATTRIBUTE_JOB_LIST`), and a bare program name
  found on no `PATH` directory is refused.
- Windows exit codes are reported as signed 32-bit values by the `pipe` and `pty` terminals
  (`0xFFFFFFFF` is `-1`), and the Claude Code and Codex handlers show a negative one with its
  NTSTATUS hex (`exited with code -1073741510 (0xC000013A)`, through
  `ai6::directorates::q::terminal::exit_code_text`).
- The Station logs the handler and terminal provider of each harness it starts or resumes,
  for Missions and Moneypenny alike (`ai6: Mission "<id>": started the claude harness in the
  pipe terminal`).
- The Codex tool check sees what an app-server thread is sent: it keeps `incremental_tools`
  on (`ai6_agent_codex::KEPT_FEATURES`), without which `codex debug prompt-input` renders no
  tool while the thread is still sent `functions.exec` and `functions.wait`. Codex 0.164 sends
  those two to every model in its catalog and no setting removes them, so in `strict` Codex
  answer-only (Chief of Staff) and assistant threads are refused on that release. Restricted
  threads also get `tools.experimental_request_user_input={enabled=false}`, and every MCP
  server of the user's own Codex configuration that is not the thread's is switched off
  (`mcp_servers.<name>.enabled=false`, names from `codex mcp list --json`, read and cached
  with the feature list): a `-c mcp_servers` table adds to the user's servers rather than
  replacing them. A server list that cannot be read, or a name that cannot be addressed,
  fails the check. `tools.view_image`, which Codex reports as unrecognized, is not passed.
- The `pipe` terminal provider (`ai6-terminal-pipe`): the program gets plain pipes for its
  standard input and output and no terminal, so its output arrives byte for byte and a
  harness that checks for a terminal reads its input. Standard error goes through a pipe of
  its own and only its last 8 KiB of whole lines follow the output once it has ended
  (`stderr = "tail"`, the default, `stderr_tail_bytes`), so a JSON stream
  is never broken up by it; it can be merged into the output (`"merge"`) or dropped
  (`"drop"`). Kill takes the whole tree:
  a process group on Unix, a Job Object on Windows.
- A handler declares how its harness talks (`AgentHandler::stdio`: `terminal` by default,
  `json` for the Claude Code and Codex handlers) and a terminal provider whether it gives a
  terminal (`Terminal::tty`). A Station, its assistant desk and the field runner give a JSON
  harness a provider without a terminal, preferring `pipe`, and refuse the Mission at start
  with the reason when none is available or `--terminal` pins one that gives a terminal;
  other harnesses prefer `pty`. `ai6::choose_terminal` and
  `Plugins::choose_terminal` apply the rule, and `ai6::DEFAULT_TERMINAL` is in
  `ai6::directorates::q::terminal` beside `DEFAULT_PIPE`. Claude Code 2.1.310 with `-p` exits
  at once when its standard input is a terminal, so it runs under `pipe`.
- The `pty` terminal reports the end of a program's output (`read` returns `0`) once the
  program has exited and its output has been quiet for 200 ms, on every platform, so a
  harness that exits is noticed although ConPTY keeps the output open after its program has
  exited. `kill` returns once the program, and on Windows its whole Job Object, has exited
  (at most 2 s).
- The Claude Code handler interrupts a turn with stream-json's `interrupt` control request
  (`{"type":"control_request","request_id":…,"request":{"subtype":"interrupt"}}`), which
  stops Claude on `pipe`, where a written `^C` is only input. Claude's `control_response` is
  read and dropped, never an event, and an `error` response is logged; Claude Code 2.1.310
  answers `success` even when no turn is running. Each message is written in one write, so
  an interrupt cannot land inside it.
- The Claude Code and Codex handlers notice a harness that exits while its terminal keeps the
  output open (a timed-out read asks the terminal's exit status) and end the Session with one
  `failed` event naming the exit code or signal and quoting the last eight lines the harness
  wrote outside its JSON stream, so a dead harness no longer holds a Mission until the stall
  watchdog or an assistant slot for good. `close` waits up to 2 s for the harness to exit.
- The Claude Code handler's resume sends its message right after starting Claude Code and
  returns without waiting for output, since with stream-json input Claude writes nothing
  until it has read a message; the resumed Session's ID is checked as events are read.
- A restricted (answer-only or assistant) Claude Code Session runs with
  `CLAUDE_CODE_DISABLE_ADVISOR_TOOL=1`, so Claude Code attaches no server-side advisor tool,
  and its tool tripwire also ends the Session on any tool the model's API runs itself (a
  `server_tool_use` or `mcp_tool_use` block, reported as `TYPE:NAME` in
  `AgentEvent::tools`). The handler's deny lists name only tools Claude Code 2.1.310 knows,
  without `MultiEdit` and `LS`.
- A Station's assistant desk closes a harness that fails or exits at once, reporting the
  handler's reason to the conversation and freeing its slot; one that writes nothing for ten
  minutes while answering is closed the same way. A resume that fails, when asked or before
  the resumed harness confirms its Session, is logged on the Station and the conversation
  starts afresh with its recap. A closed harness's directory is removed with retries for up to
  2 s while Windows still holds it.
- The `pty` terminal on Linux and macOS starts its program in non-canonical mode with no
  echo, so a handler's input line of any length (a large stream-json message or JSON-RPC
  request) reaches the harness whole and what is written does not come back as output.
  Signals (a written `^C`), CR-to-LF on input and output processing stay on.
- Theater setup on a round: a Head of Station round may call `provision_theater {theater,
  apply}` on a Theater its Station reaches. `apply = false` checks (as `ai6 theater provision
  --check`); `apply = true` runs exactly the steps the Theater's `requires`, `provision` and
  `runner` declare, refreshes the probe report placement reads, and audits
  `head_of_station.provisioned` when a step changed; it is refused while a Mission of the
  Station works on the Theater, and a failed step's output is withheld from the round. An
  ephemeral template and a Theater made for one Mission are refused.
- Safe-house hygiene within fixed limits: a Head of Station round may call
  `tidy_safe_house {mission, action, reason?}` on the kept safe house of a Mission of its
  Station that is over, holding the Mission's start reservation throughout so a retry or
  resume cannot reopen it meanwhile. `caches` removes the hygiene's cache directories once the
  safe house has been left alone for the cache age (in a Git safe house only directories Git
  ignores whole); `remove` discards it at once when its provider shows everything exists
  elsewhere (ignored files only inside cache directories), and otherwise files a green ink
  request of the new built-in kind `safe-house-delete` (`SAFE_HOUSE_DELETE`, compared as exact
  text; target `safe house MISSION on Station ID`) under the Operation that owns the safe
  house, on its Mission, that a person must decide even when that Operation's policy would let
  the Agent delete unattended (`green_ink::Desk::request_always`); no class authorisation
  approves it. Any later call spends the live approval on that one removal. A Mission that is
  not over or is being started, one the Station does not keep, and any other action are
  refused. Removals are audited
  (`head_of_station.caches_removed`, `head_of_station.removed`, resource `station:ID`) and
  record `kept = false`. `ai6 serve --safe-house-cache NAME` (repeatable) and
  `--safe-house-cache-age SECS` set the hygiene.
- Head of Station tools: a round (a Mission of role `head-of-station` whose leased brief is its
  Station's round of an authorized `each_station` Sleeper, by the provenance the Registry kept)
  gets `station_report` and `file_report` on its Cable endpoint, started or resumed; no other
  Session lists them, and each call checks again that the round is live and its Sleeper still
  authorized. Universal Exports refuses a brief for the `head-of-station` role and an Agent
  may not propose one. A round that reads `station_report` or a non-empty logbook is marked
  exposed (`STATION_REPORT`, `STATION_LOGBOOK`), since both quote other Missions' text; logbook
  entries reach later rounds quoted. `station_report`
  reads the Station's capacity, Missions not over, free space under the state directory,
  resources, Theaters with why placement would not use them, every kept safe house (Mission
  state, age, size, cache directories, whether its work exists elsewhere), provider libraries
  loaded without a pin and the enforced limits; nothing secret. `file_report` files a
  `StationReport` with typed findings in the logbook, records a timeline event and sends it to
  the `heads-of-station` Cable channel when configured. Each check-in carries the latest
  report (`head_of_station`); Universal Exports adds it to `BoardStation` for people with
  `station.read` on the Station, and Outer Office shows it on the Station card. `StationConfig::with_safe_house_hygiene(SafeHouseHygiene)` names the
  cache directories (default `target`, `node_modules`, `.dart_tool`) and their age (7 days).
- Safe-house providers may say what of a safe house's work exists only there and remove one
  whatever it holds: two optional `SafeHouseSession` slots, `exports` (`SafeHouseExports`:
  `unexported` change summaries, `dirty` and `ignored` paths; unsupported reads as all of it)
  and `discard`, wrapped by `SafeHouse::exports` and `SafeHouse::discard`. The `git` provider
  fetches each remote with `--prune` and lists commits since the base none of them holds,
  counts untracked files whatever the status configuration says, lists ignored paths, and
  reports submodules and Git LFS as unchecked work; it removes the worktree and its branch;
  the `copy` provider removes its copy and cannot tell what is exported. Neither ever removes
  work in place.
- Head of Station rounds: a Sleeper may set `stations` (narrowing its briefs, like a brief's
  `stations`) and `each_station = true`, which queues one brief per window for each Station
  whose last check-in placement accepts for the Operation and the sleeper's Agent or role,
  narrowed to that Station and keyed `sleeper--<operation>.<name>.<window>.<station>`, so a
  Headquarters failover never doubles a round; load, resources and quarantines do not exclude
  a Station. Both fields are part of the fingerprint when set (an unchanged definition keeps
  its approval). `SleeperStore::fire_sleeper` takes `(window, station)`. Each Station keeps a
  logbook of the newest 20 Head of Station reports (`LogbookStore`: `file_station_report`,
  `logbook`, on the file and SQL Registries; `StationReport`, `StationFinding`, `StationFindingKind`,
  `Severity`), and a round (`HEAD_OF_STATION_ROLE`) starts with that logbook as fenced,
  quoted context. The example
  roster defines the role and a commented `housekeeping` Operation.
- Moneypenny, the operator's assistant: the app chats with her over `GET /v1/user/moneypenny`
  and her model runs on a Station through the Agent's own handler (Claude Code or Codex,
  subscription or API key), as the roster Agent `moneypenny` (`--assistant-agent`,
  `--no-assistant`). Universal Exports relays each message to a Station
  (`/v1/station/assistant/next`, `/v1/station/assistant/reports`; `ai6::AssistantJob`,
  `AssistantReport`), which keeps one harness per conversation, warm for ten idle minutes
  and resumed afterwards. Handlers start her in `AgentStart::assistant` mode
  (`AssistantMode`: no built-in tool, only the named MCP servers; interpreters, skills and
  network beyond them are refused for now). Her tools are served on `/v1/moneypenny/mcp` to a
  token bound to the person and the conversation, and each runs through the gateway's own
  routes as that person, so a refusal there is a refusal for her; results are wrapped as
  data. `Gateway::with_assistant` and `AssistantConfig` are the library form. Her
  `propose_*` tools (Missions, Mission controls, proposals, held briefs, roster edits, Station
  settings, class authorisations) only record a proposal the person confirms or cancels in
  the app, and only when the person holds the permission; a confirm from the session it was
  proposed in is audited (`moneypenny.confirmed`) and then sent through the usual route.
  Her `show` tool displays views in a strict version 1 schema (text with in-app links only,
  tables, key-value lists, bar and line charts, Mission, Station and Theater cards, timelines,
  diffs, and forms that draft a proposal); an invalid view is refused with the reason.
  Outer Office has an **Ask Moneypenny** chat panel on every page that renders them
  natively.
- Vetting: before M places a brief, the Headquarters holder runs deterministic checks under
  the Operation's `[operation.ID.vetting]` settings (`vetting = "off"` turns them off, a
  reported weakening). A malformed brief (no visible title, text past `max_brief_bytes`,
  default 64 KiB) is refused with outcome state `refused`; a duplicate of queued, held or
  running work (same URL or title), untrusted briefs past `max_per_hour` (20) or
  `max_per_source_per_hour` (10), the day's spend at `operation_cost_usd_per_day`, or
  untrusted text carrying Unicode tag characters outside an emoji flag, bidirectional
  overrides or unbalanced embeddings, runs of zero-width characters, variation selectors or
  fillers, invisible operators, HTML comments (`html_comments`), forged fence lines or a
  manipulation phrase (`phrases` extends the list; text is normalized first) is held.
  Untrusted means a Source item, a Mission proposal, or a brief without valid provenance (a
  registry drop). Held briefs leave the queue (`VettingStore`: `hold_brief`, `held_briefs`,
  `release_held`, `refuse_held`, `requeue_held`, `clearance`, `clear_brief`,
  `promote_cleared`, on the file and SQL Registries; at most 1,000 per Operation). A release
  clears the kinds it was held for, for the brief's content as released
  (`ai6::content_digest`): an edited brief is vetted again. Releasing or refusing again is a
  no-op, and a claimed or finished brief can be neither. A brief held only for a rate limit
  returns to the queue after `rate_hold_hours` (24). The timeline records `intake` events.
  `ai6::vet` and `VettingPolicy` are the library form.
- The Chief of Staff: when an Operation configures the `chief-of-staff` role, each untrusted
  brief that passes the vetting rules is reviewed by a short review Mission first
  (`vetting.review = "untrusted" | "all" | "off"`); with no qualified Agent available it is
  held (`review-unavailable`), never placed unreviewed. The review runs answer-only
  (`AgentStart::answer_only` and `AgentResume::answer_only`: Claude Code with `--restricted`,
  no tools and no MCP servers; Codex in its read-only sandbox, never asking, web search off)
  at `desk` clearance, on its Station's own host, in a new private directory removed when
  it ends, with no Cable tools, loadout secrets, pool account or project settings, and only
  the model credential of its Agent's environment. It is exposed from the start, carries
  `review` provenance (`Origin::Review`), quotes the brief and the Operation's other work as
  data, and answers with a JSON verdict (`ai6::read_review`): a single clear verdict lets M
  place the brief as reviewed (`ReviewTarget` binds the review to the brief's content), any
  hold holds it, and an unreadable or ambiguous answer, a failed review or one that ends
  without an answer holds it with `review-error`. The reviewer can only add holds. The
  example roster gives `Tanner` the role.
- Vetted Mission proposals: Headquarters vets each pending proposal (the rules but the hourly
  rate, then the Chief of Staff's review, at most `max_proposal_reviews_per_hour` (20) per
  Operation and `max_proposal_reviews_per_session_per_hour` (5) per proposing Session) and
  stores the result on it (`MissionProposal::vetting`, `BriefStore::set_proposal_vetting`);
  the inbox, the API and Outer Office show it. A clean proposal from an unexposed Session that
  a live class authorisation of kind `proposal` covers (proposer Agent, or the parent
  Mission's recorded role, `MissionProposal::parent_role`; a requested role must be that
  role or one in `ClassAuthorization::proposed_roles`; title pattern; `max_uses`) is
  promoted by M once it is 30 seconds old and audited as `mission.proposal.approved` by
  `class:ID`; every other proposal waits for an operator. A promotion clears the promoted
  brief in the same Registry step; an operator's approval clears every finding but
  `malformed`.
- Held briefs for operators: Universal Exports lists, releases and refuses them
  (`/v1/user/operations/{id}/held-briefs`, `mission.create`; audited as
  `mission.brief.released` and `mission.brief.refused`), `ai6ctl held-briefs
  list|release|refuse`, and Outer Office's Administration has a Held briefs tab that shows the
  findings and the brief's text only on request; both show invisible characters by code
  (`<U+200B>`, `<tags: ...>`). Administration appears for an account whose only
  administrative permission is `mission.create`.
- Live configuration: a Station checks its roster source and `loadouts.toml` every 5 seconds
  (`ai6 serve --config-poll`, `StationConfig::with_config_poll`, 0 off) and applies a change
  without a restart; running Sessions keep what they started with. A revision that fails
  the configuration checks is refused once, logged, audited as `config.refused` and
  reported at check-in while the last good one keeps running; a changed `loadouts.toml`
  declares the pool accounts again and withdraws the ones gone
  (`AccountStore::withdraw_account`). Changes to `theaters.toml` and `cables.toml` are
  reported as needing a restart. Each Station publishes a `ConfigStatus` (`config`) the
  board shows. `ConfigSource` has `revision`, `definitions`, `put` and `remove`;
  `RosterError::kind` tells an invalid configuration from an unavailable or read-only
  source; a configuration directory resolves every Agent when it loads
  (`Roster::check_agents`). Universal Exports serves roster administration from
  `--roster` / `AI6_EXPORTS_ROSTER` (`/v1/user/roster/...`, `roster.read` and
  `roster.manage` on the new scope `config:roster`; edits audited as `roster.update`,
  `roster.remove` or `roster.refused`), and Outer Office's Administration has a Roster tab.
- Outer Office's Station settings set the minimum free memory and maximum CPU percent past
  which a Station takes no new Missions.
- Brief provenance (bona fides): every brief carries where it came from (`Provenance`:
  `origin` `operator`, `source`, `sleeper`, `proposal` or `registry_drop`, the
  authenticated `principal` and `reference`, `received_by`, `received_at` and a
  `sha256:` digest of the whole record, `record_digest`), set where it enters and kept by
  the Registry apart from the record, so a brief file or row cannot claim one, a brief
  edited afterwards loses it, and a finished brief's provenance is spent so the same record
  queued again has none. A brief found in the queue with none is a `registry_drop`:
  accepted, its Sessions exposed (`brief:registry_drop`), and never reported to a Source; a
  Source is reported to only for its own item in its own Operation. The Mission record, the
  gateway's Mission detail and Outer Office show the origin. `submit_brief` stores it,
  `ingest_source_item`, `fire_sleeper` and `promote_mission_proposal` take the receiving
  Station or gateway.
- Provider library pins and publishers (bona fides): a `plugins.toml` pin set
  (`PinSet`, `ai6 serve --plugin-pins`) accepts each provider library by its `sha256:` digest
  (`ai6 plugins pin PATH` prints the entry), by an Ed25519 publisher key whose signature of
  `ai6-provider-library-v1`, the file name and the library's SHA-256 ships beside it as
  `FILE.sig` (`publisher_message`), or by both. Under the `strict`
  profile, the default with a pin set, only accepted libraries load, each from a verified
  copy under the state directory, and a refusal names the expected and found digests or
  the publisher; `report`, the default without one, loads everything and lists each
  unaccepted library as a weakening; `off` checks nothing (`--plugin-profile`). Weakenings
  are printed at start, served by `/internal/plugins` and published in the check-in. A
  pin set named with `--plugin-pins` must exist. The field runner, `ai6 theater provision`
  and Universal Exports (`AI6_EXPORTS_PLUGIN_PINS`, `AI6_EXPORTS_PLUGIN_PROFILE`) check
  their provider libraries the same way.
- Harness project settings: a harness loads the configuration its working directory carries
  (settings, hooks, skills, subagents, commands, project `CLAUDE.md`, MCP servers, Codex's
  `.codex/` layer) only when the Operation allows it
  (`[operation.ID.harness] project_settings = "ignore" | "pinned" | "load"`, default
  `ignore`). Claude Code runs with `--setting-sources user --strict-mcp-config` and Codex
  with the working directory marked an untrusted project; AI6's own green ink hook and MCP
  servers apply either way. `pinned` loads it only while its manifest (every file under
  `.claude/` and `.codex/`, `.mcp.json`, and the scripts their hooks and MCP servers name,
  read without following links) has the Operation's `pin` (`ai6 harness pin DIR`), and
  otherwise starts as `ignore`; the manifest digest is recorded on the timeline either
  way. `load` and a SHA-1 pin are reported weakenings. `AgentStart` and `AgentResume`
  carry the decision (`project_settings`, `project_mcp`).

- Account pools: provider accounts shared by every Station and balanced by the quota they
  have left. `loadouts.toml` declares `[pool.<id>]` (handler, `operations` globs, strategy
  `headroom`, `round_robin` or `priority`) and its accounts (kind `claude-oauth-token`,
  `anthropic-api-key`, `anthropic-auth-token`, `openai-api-key`, `codex-access-token` or
  `config-dir`; the loadout secret or directory; `priority`, `max_concurrent`); an
  Operation's `pools` and an Agent's `pool` narrow which may be used. Each Session gets one
  account's credential and no other, claimed in one Registry write (`AccountStore`, on the
  file and SQL Registries); Codex accounts are logged in to a per-Mission `CODEX_HOME`.
  Claude Code `rate_limit_event`s and Codex `account/rateLimits/updated` notifications are
  kept per account (`AgentEvent::quota`), as are the tokens used each day. `on_limit`
  takes `rotate`, the default: a limited account is skipped until its reset, and the
  Session moves to another account (the same Claude Session, or a new Codex attempt with
  a hand-off). Intake keeps a brief queued while no account of its pools has headroom.
  Universal Exports serves the pool board (`GET /v1/user/operations/{id}/pools`,
  `pool.read`; other Operations' Sessions only as a count), shown by `ai6ctl pools` and
  Outer Office's Account pools view; `pool.manage` lifts a limit (`ai6ctl pools clear-limit`,
  audited). Limits last at most eight days (`StationConfig::with_account_limit_horizon`). A
  green ink secret cannot back a pool account, and a pooled Agent's loadout cannot set a
  provider credential variable.

- A SQL Registry and roster, so the Stations of an HA deployment need no shared
  filesystem. `SqlRegistry` (features `sqlite` and `postgres`) keeps every Registry record
  family in SQLite or PostgreSQL, one table each, with the file Registry's guarantees:
  every write takes the Registry's clock row first, so claims, leases, the Headquarters
  term and Session fencing behave the same. `SqlConfigSource` keeps the roster as one row
  per Operation, Agent, role and cover (the keys of its TOML table as JSON), built with
  `Roster::from_parts`; `put` and `remove` refuse a change that leaves the roster
  invalid, and its revision says what changed. Tables are created on first use and
  versioned. `ai6 serve --registry LOCATION` and `--config LOCATION` take a directory,
  `sqlite:PATH` or a `postgres://` URL, as does `AI6_REGISTRY` for the `ai6` command and
  Universal Exports (`registry::backend::{open, open_with, from_environment}`,
  `config::{open, open_with}`). PostgreSQL connections use TLS and verify the server by
  default (`sslrootcert=` for a private CA; `sslmode=require` or `disable` are accepted
  and printed as weakenings), take the password from `password_file=`,
  `AI6_REGISTRY_PASSWORD` or `AI6_CONFIG_PASSWORD`, and get statement, lock, idle and
  connection timeouts derived from the Headquarters lease (`SqlOptions`), so a Station
  that stalls inside a write cannot hold off a takeover. Leases use the database's clock;
  writes run `READ COMMITTED` and reads `REPEATABLE READ READ ONLY`; a Station that a newer
  `ai6` migrated past stops writing.
- `ai6 serve --headquarters-lease SECS` (`StationConfig::with_headquarters_lease`) sets how
  long the Headquarters lease lasts between renewals, and so how long a standby control
  Station waits before taking over (default 60 seconds).

- Load balancing. Stations publish their host's CPUs, CPU percent, load and memory at every
  check-in (`resources`, sysinfo), and each Theater reports its own from the probe: `nproc`,
  the load average and `/proc/meminfo`, narrowed by a cgroup v2 container's `cpu.max` and
  `memory.max`, or `sysctl` on macOS, sampled every 60 seconds between full probes
  (`ai6 serve --resources-every`). Placement rules out a Station or Theater with less free
  memory than `min_free_memory_mb` (default 512) or a CPU busier than `max_cpu_percent`
  (default 95), both Station settings in the Registry
  (`PUT /v1/user/stations/{id}/settings`), and scores the rest on Missions held against
  capacity, CPU, memory and Sessions on the Theater; an Operation's `placement = "spread"`
  (default) or `"pack"` orders them. The board, placement previews, Outer Office and
  `ai6ctl stations` show the figures, their sample time and each choice's score
  (`ai6::Resources`, `ResourceLimits`, `PlacementStrategy`, `probe_resources`).
- Recovery when a runner dies while its Station lives. A Station that cannot reach a
  Session's runner, or the harness the detached wrapper runs, for the Operation's
  `lost_after_secs` (default 45, `directorates::m::recovery::DEFAULT_LOST_AFTER_SECS`)
  probes it once more through the Theater's transport; if the runner is gone, no longer has
  the Session, or the Theater cannot be reached, the Session is marked `lost` with the
  reason and the brief is handed back, to be tried again or filed under `on_lost` like a
  Session lost with its Station. A runner that restarts ends the Sessions it lost with a
  `lost` event, which the Station handles the same way. A Station re-attaching after a
  restart or an adoption backs off between tries (`reattach_delay`: 5 s doubling to a
  minute), and gives the Session up once its
  tries have failed for `lost_after_secs` and a probe fails. A retry on the same Theater
  ends the lost runner Session first, and a retry working where the lost attempt did is
  told so in its hand-off.
- Recovery when a Station goes dark. Once its brief lease and its Session's lease lapse, the
  Headquarters Station hands the brief to a live Station that reaches the same Theater's
  field runner, which takes the Session lease (fenced) and re-attaches, replaying the events
  the dark Station never took: nothing is launched twice. A Session that ran on the dark
  Station's own host, or without a runner, is marked `lost` (`ai6::SessionStatus::Lost`,
  `FileRegistry::lose_session`) and its brief is queued again: the next attempt, on another
  eligible Station, links to it as its predecessor and is briefed on why it was lost and
  what it was last seen doing. `on_lost = "fail"` files the brief instead. Session records
  carry the harness's launch (`SessionLaunch`), its recent events and its last checkpoint;
  `FileRegistry::hand_over` gives a lapsed brief lease to another Station, and
  `directorates::m::recovery::adopter` chooses it.
- Safe-house checkpoints. With `workspace.checkpoint_remote` set, a Station saves each
  running Mission's safe house every `checkpoint_secs` (default 300) as a commit holding
  its uncommitted work, under the Operation's cover, pushed to the Mission's branch without
  touching the Agent's worktree; a later attempt's safe house starts from it. The safe-house
  kind has the optional `checkpoint` slot and `SafeHouseSpec.checkpoint`
  (`CheckpointSpec`, `SafeHouseCheckpoint`), which the `git` provider implements.
- Attempt history: `GET /v1/missions` and the Mission detail list each attempt
  (`universal_exports::MissionAttempt`: Station, Theater, status, why it was lost and its
  checkpoint branch), and Outer Office shows them on the Mission card.

- Theater provisioning. A Theater declares what Sessions need there
  (`[theater.ID.requires]`: `os`, `harnesses` such as `"claude>=2.1"`, `tools`, `disk_mb`)
  and how to install what is missing (`[theater.ID.provision]`: an ai6 build for its
  runner, provider libraries, an install command per program). The Station probes each
  POSIX Theater over its transport every five minutes and publishes the report at check-in
  (`TheaterSummary::requires`, `report`; `BoardTheater` likewise): placement rules out a
  Theater whose requirements are unchecked or unmet, and in field mode an Agent whose
  harness is missing there, each with the reason; Outer Office marks such a Theater and says
  what is missing. Credentials already on a Theater outside AI6's leases (a git credential
  store or helper, an SSH agent or key, a CLI login, a provider key in the login
  environment) are reported as weakenings, by location only. `ai6 theater provision
  THEATER [--check]` fits a Theater out over its transport, checking before each step:
  `ok`, `changed` or `failed` per step, so a second run changes nothing, and `--check`
  writes nothing (`ai6::directorates::q::provision`).
- Credentials as Q leases. A Station reads `loadouts.toml` and, at every Session start and
  resume, leases the Agent's loadout secrets from its secret backend and hands each value to
  the harness in its environment only (`[secret.NAME]`: `env`, `from = { file | env }` on
  the Station, `green_ink`, `kinds`). The Station's own backend (`StationSecrets`) reads a
  file (`secrets/NAME` in the configuration directory by default) or, logged as a weakening,
  the Station's environment; `StationConfig::with_secret_backend` replaces it. A
  `green_ink` secret is leased only while the Mission holds a live green ink approval of a
  kind it names, once per approval and no longer than it lasts. Leases are revoked when the
  Mission ends or its Session stops; each issue is a `credential` timeline event naming the
  secrets, never a value. `SecretBroker::lease_names` leases part of a loadout.
- Ephemeral Theaters. `access = { ephemeral = { provider, config, keep_failed,
  keep_failed_hours } }` makes a Theater a template: each Mission bound to it gets a fresh
  Theater from a Theater provider (the new kind `ai6_theater_provider`,
  `ai6::directorates::q::ephemeral`), fitted out as the template's `requires` and
  `provision` say, and destroyed once the Mission is done or abandoned; a failed Mission's
  Theater is kept for inspection within the template's bounds, and a restarted Station
  adopts what is left. The new `ai6-theater-container` crate is the `ephemeral-container`
  provider: one Docker or Podman container per Mission, reached by the `container`
  transport. Check-ins publish a Theater's `made_for` Mission, and placement never chooses
  it for another.
- Green ink: a person's recorded approval of one irreversible step. An Agent calls the
  `request_approval` tool on its Session's AI6 endpoint with the step's kind (`push`,
  `merge`, `release`, `delete`, `clearance` or one its Operation adds) and target. The
  Operation's `[operation.ID.green_ink]` policy (preset `strict` by default, or `licensed`,
  where `00` pushes and merges unattended; every key overridable) answers `not_required`,
  a live class authorisation answers `approved`, and otherwise the request is `pending`:
  the Mission is `blocked` with reason `green-ink`, its Watchdog paused, until an operator
  with the new `approval.decide` permission approves it for a chosen time or rejects it
  (`GET /v1/user/operations/{id}/green-ink`, `POST .../{request}/approve|reject`). The
  Station tells the Agent the decision and the Mission works again; a request nobody
  decides expires as refused after 24 hours. Class authorisations (`approval.class`,
  `/v1/user/operations/{id}/class-authorizations`) approve a kind of step on a target glob
  for named Agents or roles, up to a use limit, and are revoked there. Records live in the
  Registry (`ai6::ApprovalRequest`, `Approval`, `ClassAuthorization`); decisions are audited
  and requests appear on the timeline. Outer Office has Green ink and Class authorisations
  tabs under Administration.
- The green ink harness gate. The Claude handler passes Claude Code a `PreToolUse` hook on
  `Bash|PowerShell` through `--settings` (`onFailure = "block"`, Claude Code 2.1.295 or
  later) that runs `ai6 green-ink gate`; the Codex handler answers
  `item/commandExecution/requestApproval` with the same gate (`accept`, or `decline` plus a
  `turn/steer` naming what to ask for). The gate names the governed steps of a shell command
  (`ai6::classify`: `git push` refs, `git push --delete`, `gh pr merge`, `gh release
  create`, also inside `sh -c` and friends) and asks the Station through the Session's
  Cable endpoint (new MCP tool `check_approval`) whether a live approval covers each one;
  otherwise the command is refused with the `kind` and `target` to pass to
  `request_approval`. `ai6::directorates::section_00::gate` (feature `gate`) holds the
  client. `ActionScope::covers` matches an approval to a step however its ref was written,
  and `ApprovalStore::live_approval` uses it. A push of every branch, tag or ref
  (`refs/heads/*`) counts as protected when it can reach a protected ref.
- `ai6ctl green-ink list|approve|reject|revoke` and `ai6ctl class-authorizations
  list|revoke`, and `POST /v1/user/operations/{id}/green-ink/{request}/revoke`, which
  withdraws an approval (`approval.decide`). Green ink is audited end to end:
  `green_ink.requested` and `green_ink.expired` by the Station, `green_ink.revoked` by the
  gateway, beside the existing decisions and class authorisation records; every target
  names the request and its step (`REQUEST_ID KIND TARGET`), never the Agent's reason.
- The green ink gate reads more of the shell and holds what it cannot read: shell keywords
  (`if`, `do`, `{`, `!`), wrappers with their options (`timeout`, `nice`, `ionice`, `stdbuf`,
  `env -C`/`-S`, `sudo -u`/`-D`, `setsid`, `xargs`), `cd` and `git -C`/`--git-dir`/`GIT_DIR`
  (refs are resolved in the repository the command acts on), git aliases, `heads/`/`tags/`
  destinations, the repository's push configuration (`remote.NAME.push`, `push.default`,
  `push.followTags`, the branch's push remote, `-c` overrides), `--tags` beside refspecs,
  `--no-dry-run`, and `gh api` merges (`ai6::classify` takes an
  `ai6::directorates::m::approvals::Repository`). Pushes always name their remote, merges
  name `-R OWNER/REPO`, and any destination with a pattern character is protected. A `git`
  or `gh` it cannot place, an unknown ref, `xargs` arguments and `gh api` calls that move refs
  or releases are held. The Station gates every remote-hands `theater_run` command itself; a
  gated Codex thread runs with `approvalPolicy = "untrusted"` and input to a running command
  is declined; the Claude hook carries the Cable URL in its own arguments; `ai6 green-ink
  gate` denies input it cannot read; a start or resume request cannot set
  `AI6_GREEN_INK_GATE`, and a roster value is logged as a weakening.
- Green ink secrets take `targets` (globs on the approval's target), and an approval unlocks
  one lease on any Station, ever (`Approval::spent_at`, `ApprovalStore::spend_approval`). A
  green ink secret without `targets`, or served from the Station's own files or environment,
  is logged as a weakening. Revoking an approval is audited before it is applied.
- A `green_ink` credential's lease is revoked at the secret backend as soon as its approval
  expires or is revoked, and any lease past its lifetime is revoked at the next scheduler
  pass (`credential` / `revoked` timeline event).
- The DipTel lifecycle frame carries an optional `reason` (`green-ink`, `budget`), shown on
  the board beside the Session's state.

- Operator controls. With the new `mission.control` permission an operator cancels,
  retries, resumes or interrupts a Mission through
  `POST /v1/user/operations/{operation_id}/missions/{mission_id}/actions` (idempotent by
  key, audited as `mission.cancel`, `mission.retry`, `mission.resume`,
  `session.interrupt`). Universal Exports queues a typed DipTel control
  (`ai6_diptel::MissionControl`) for the Station holding the Mission, which takes it from
  `/v1/station/controls/next`, checks the Mission, its Operation and its fenced Session
  lease, applies it and reports the outcome, read back from the control's status route.
  A retry queues the Mission as a new attempt, optionally for another qualified Agent
  (`MissionStore::retry`). `ai6ctl mission cancel|retry|resume` and `ai6ctl session
  interrupt` wait for the outcome; Outer Office offers the controls in each Mission card's
  menu with the reason any is unavailable. DipTel has the `queued` and `abandoned`
  states, and board Sessions carry `updated_at`, so a client finds a Mission's current
  Session.
- An Operation activity timeline. `GET /v1/user/operations/{operation_id}/timeline`
  (`audit.read`) pages newest first through lifecycle transitions, control outcomes,
  Cables sent and Sleeper authorizations from a new Registry activity log
  (`ai6::TimelineEvent`, the newest 10,000 kept) merged with the Operation's audit records,
  correlated by Station, Mission and Session, filterable by Mission and continued by an
  opaque cursor. Items are metadata only. Outer Office shows it in a Timeline view.

- A Station's identity defaults to `<host>-<random>`, created on first start and kept in
  `station-id` in the AI6 state directory, so a restarted daemon stays the same Station;
  `--station` or `AI6_STATION_ID` override it.
- Theaters: a Station reads `theaters.toml` (`[theater.<id>]` with `access = "local"` or an
  `ssh` host, plus labels), always reaches its own host as the implicit `local` Theater and
  publishes its Theaters at check-in. A Session's launch record carries `station_id` and
  `theater_id` separately. `GET /v1/stations` lists each
  Station's Theaters, and Outer Office shows them and the Station and Theater of each Session.
- Transports. A Station reaches a Theater through a transport, a new provider kind
  (`ai6_transport`, `ai6::directorates::q::transport`) with optional, capability-gated
  operations: open a terminal, run a command, read, write and list files, and forward a port
  from the host back to the Station. Each transport declares its `Capabilities`
  (`terminal`, `run`, `files`, `forward`, `os`, `arch`); a contract suite beside the kind
  checks any transport against what it declares. Theaters declare `agents` (`auto`, `local` or
  `remote-hands`), `egress` (`direct`, a proxy, `station` or `none`), `harnesses`, `workdir`
  and `access = { transport = { provider, config } }` for any other transport provider.
  Stations publish each Theater's capabilities and declared facts, and `GET /v1/stations`
  and Outer Office's Theater tooltips show them; a Theater that cannot be reached is shown
  with the reason and ruled out of placement.
- Five transport providers. `ai6-transport-local` runs commands and reads and writes
  files on the Station's own host. `ai6-transport-adb` reaches an Android device through
  `adb` (commands, files built from shell commands, `adb reverse` forwards),
  `ai6-transport-container` a running Docker or Podman container through `exec`, and
  `ai6-transport-qemu` a QEMU guest through its guest agent; the shell-based file operations
  they share are in `ai6::directorates::q::transport::kit`. `ai6-transport-ssh` reaches a host over SSH with a
  built-in pure-Rust client (`russh`, `ring`), so it needs no installed `ssh` and behaves the
  same on every OS: commands, pty terminals, SFTP files and reverse forwards, reconnecting
  on its own. The host key is pinned (`host_key = "sha256:HEX"`); first contact without a pin
  is refused, naming the key to pin, unless `trust_on_first_use = true`, which the Station
  logs and `GET /v1/stations` reports as a weakening. Keys stay in files: only a key path is
  configured, and a passphrase-protected key is refused.
- Remote-hands mode. Placement chooses field mode (the harness runs on the Theater) or
  remote-hands mode (the harness runs on the Station and acts on the Theater through its
  transport) from the Theater's capabilities and its `agents` and `egress` settings, and
  every rejection names the missing capability. In remote-hands mode the harness's own shell
  and file tools are switched off (Claude Code `--disallowedTools`; Codex runs in a read-only
  sandbox that asks nothing) and four Theater tools (`theater_run`, `theater_read`,
  `theater_write`, `theater_list`) on a per-Session authenticated MCP endpoint act on the
  Theater instead. Placement choices, launch records, the published Mission brief and
  Outer Office carry the mode.
- The field runner, `ai6 runner serve`: the AI6 binary's Theater mode, which supervises
  harnesses on the Theater so a Session outlives its Station. A Theater declares it with
  `runner = {}` (or `command`, `state_dir`, `plugin_paths`, `terminal`), and the Station
  starts it when none answers. Every event a harness emits is spooled to disk with a sequence
  number before a Station reads it; a Station that is shut down, killed or fenced out leaves
  the harness running and its Mission Working, and the Station that comes back re-attaches
  and replays every event it missed from the last one it acknowledged. Each Session gets a
  Cable relay with its own URL and token that the attached Station repoints. The runner
  listens on loopback behind a token in its state directory; a Station on another host
  reaches it with `ai6 runner call` over the Theater's transport. Placement offers field
  mode on a Theater with a runner, on the Station's own host or another one.
- The detached wrapper: on a POSIX Theater with a declared harness and no runner (an SSH
  host where nothing is installed), the Station starts the harness over the transport under
  `setsid`, with its output spooled to a file, so a dropped link costs only time and the
  Station reads on from the last byte it took once the transport reconnects. Its Cable
  endpoint reaches the harness through a reverse forward.
- Placement is M's decision (`ai6::directorates::m::placement`). It filters by Station role, health, capacity, labels, checkout, Theater
  and available handler, orders by load then Agent priority, and gives a reason for every
  rejection. An Operation may list the Stations allowed to run it (`stations = [..]`); a
  Mission's brief may narrow the list but never widen it. Stations also publish their
  handlers, Theaters and each Operation's placement policy at check-in.
- Universal Exports `GET /v1/user/operations/{id}/placement-preview` (needs `mission.read`)
  returns the eligible Station, Theater and Agent choices and the reason for each rejection,
  and Outer Office's Stations view has a placement preview panel.
- Recovery. Every Session has a record in the shared Registry (`sessions/`): AI6 Session
  ID, provider Session ID, Station, Theater, attempt and predecessor, status. A Station acts
  on a Session only while it holds the record's lease and presents its fencing token, which
  is drawn from the Headquarters election term (`HeadquartersLease::term`) and always
  grows; a stale token is refused and the Station closes its harness and abandons the
  Mission. Moving a Session to another Station or Theater is not implemented.
- Provider usage limits. The Claude and Codex handlers report a usage or rate limit, with
  its reset time when given, as an `AgentEvent` of kind `limit` (`AgentEvent::limit`,
  `UsageLimit`, `LIMIT_EVENT`). The Mission becomes `parked` with `parked_until` and the same
  provider Session resumes when the quota resets (also across a daemon restart). An
  Operation sets `on_limit = "rotate"` (default), `"wait"` or `"backup"` (post the next qualified Agent
  on another handler as a new attempt in the same safe house) and `limit_fallback_secs`
  (default 1800, used when no reset time is reported). `parked` is a Session state in
  `ai6-diptel`, the gateway and Outer Office.

- Medical: usage and budgets. The Claude and Codex handlers report tokens and cost from the
  provider's own events (`AgentEvent::usage`, `TokenUsage`); the Station keeps a per-Mission
  ledger in the shared Registry (`usage/`), returned as `usage` by the Mission detail of
  Universal Exports. `[operation.ID.budget]` and `[agent.ID.budget]` set `session_tokens`,
  `mission_tokens`, `mission_cost_usd`, `operation_cost_usd_per_day` and `warn_at`; nothing is
  limited unless set or `preset = "strict"` is chosen. Crossing `warn_at` emits a `budget`
  event and an audit record; reaching a limit blocks the Mission with `blocked_reason`
  `budget` (resumable once the limit is raised). A Mission cost limit also becomes Claude
  Code's `--max-budget-usd`.
- Medical: exposure. A Session is marked when its Mission came from a Source item, it calls a
  tool the Operation lists (`WebFetch` and `WebSearch` by default), or it reads a Cable from
  another Operation or an exposed Session. The mark is kept in the Session record, inherited
  by later attempts, shown on the board (`exposure`) and as an `EXPOSED` chip in Outer Office.
  `[operation.ID.exposure]` picks `strict` (default: an exposed Session sends Cables only as
  replies, and its Mission proposals carry its exposure) or `observe`, and can choose
  restrictions and tools individually.
- Medical: quarantine. An Agent that stalls or loops three times, hits a budget stop twice, or
  blows its cover (`[operation.ID.quarantine]`, 24 hours, each trigger can be set to 0) is
  quarantined in the Registry: its Sessions stop on every Station, its Missions become
  `quarantined` (safe houses kept), its Cables are held and the roster skips it. An operator
  quarantines or releases with `ai6 quarantine list|add|release` or the Universal Exports
  `quarantine` routes (`agent.configure`); a released Mission returns to the queue with the
  next qualified Agent. `quarantined` is a Session state in `ai6-diptel`, the gateway,
  `ai6ctl` and Outer Office, and `ai6ctl` lists a Session's exposure.

- `ai6`: the Station daemon and AI6's public contracts in one Rust crate. Directorates
  under `ai6::directorates` (M, the Registry, Q Branch, 00 Section, Medical) and the Station
  runtime under `ai6::station` (server, provider host, safe houses, publisher, identity).
  The `ai6` command provides `serve`, `identity` and `peer waiting|accept`.
- Station daemon: a private loopback API for providers and the Mission lifecycle;
  Registry-leased intake with lease renewal and recovery; Mission records persisted in
  `missions.json` and reattached to provider Sessions after a restart; Station check-ins
  with roles (`control`, `execution`), labels and capacity; Headquarters Station election.
- Agents and roles: an Agent (`[agent.<codename>]`) owns its handler, model and effort and
  lists the roles it is qualified for; a role (`[role.<id>]`) is a purpose and a policy.
  M posts the highest-priority qualified Agent whose handler is available, so the next
  qualified Agent is the backup. Operators can override roles per Operation.
- The Station picks the terminal provider automatically, preferring `pty` when several
  are available; `ai6 serve --terminal ID` pins one. Agents do not choose a terminal.
- Safe houses: an isolated workspace per Mission, removed when untouched and kept with
  a report when it holds work. A safe house is made by a provider of the new
  `ai6_safehouse` Guatiao kind (`ai6::directorates::q::safehouse`); `ai6-safehouse-git`
  is the `git` provider (a worktree on its own branch). An Operation chooses one with
  `workspace = { provider, source, base, branch, isolate }`; the provider defaults to `git`
  for a Git checkout. The daemon runs no Git commands itself. `ai6-safehouse-copy` is the
  `copy` provider: a plain directory copy with no history.
- Cover checks read the safe house's changes through the provider. A provider that keeps
  no history makes the cover report say `checkable = false` instead of passing.
- Cover policies (`covert`, `partial`, `overt`, or `covers.toml`) with an Operation
  author identity; Mission commits are audited and a violation marks the Mission `blown`
  when the Operation sets `on_blown = "fail"`.
- Session watchdog: stall, repeated-output loop and blocked-prompt detection, with daemon
  options and per-Agent `[agent.<id>.limits]` overrides.
- Cables: a permission-scoped agent-to-agent relay (Agent unicast; Station, Theater,
  Global and named-channel broadcasts) with deliver/hold/refuse receiver policies, quotas,
  metadata-only audit, and per-Session MCP tools (`cables-mcp` feature).
- 00 coordination: a `00`-clearance Session can propose child Missions, which wait until
  an operator approves them.
- Q Branch: bounded loadout catalogs, Mission-scoped secret leases, Claude MCP
  configuration and bubblewrap argument translation.
- Station identities (`station-tls` feature): persistent certificates, SHA-256
  fingerprints, pinned-peer or CA mutual TLS and a waiting/accepted peer store, on the shared
  `coqui-peer-tls` and `coqui-peer` crates. Stations pass the modern policy (TLS 1.3, SHA-2
  pins); the waiting list is bounded per source address, in total and by re-record time, a peer
  is listed only after it proved its key, and `ai6 peer waiting` shows each source address.
- Access kinds: Authenticator, Directory, Authorizer and Accounts as Guatiao kinds from the shared
  `coqui-access` crate, the first-match `RoleAuthorizer` from `coqui-roles`, and the providers
  `coqui_access_password`, `_key`, `_ldap`, `_proxy`, `_mtls` and `coqui_roles`, loaded as plugin
  libraries from `--plugin-path`.
- Universal Exports limits login tries: 5 a minute per client address and 10 in ten minutes per
  account name by default, refused with `429` and `Retry-After` before any Authenticator is
  asked. `--login-tries-per-address`, `--login-tries-per-name` and `--client-address-header`
  (or `AI6_EXPORTS_LOGIN_TRIES_PER_ADDRESS`, `_PER_NAME`, `AI6_EXPORTS_CLIENT_ADDRESS_HEADER`)
  change them; `LoginLimits` and `GatewayConfig::with_login_limits` do the same in code.
- Agent handlers `ai6-agent-claude` (Claude Code stream-json) and `ai6-agent-codex` (Codex
  app-server), and the `ai6-terminal-pty` terminal provider (openpty on Unix, ConPTY with
  Job Objects on Windows).
- `universal-exports`: the authenticated public API gateway: login through an
  Authenticator or a trusted reverse-proxy identity, revocable user tokens shared through
  the Registry, per-Operation authorization, Station, Mission and Session views, Mission
  creation and proposal review, role administration, Station capacity settings,
  metadata-only audit, attach grants with read-first WebSocket terminals and expiring
  write leases. Configured with `AI6_EXPORTS_*` variables.
- Sources: the `Source` Guatiao kind (`ai6_source`) polls a tracker or CI system for work
  and posts each Mission's outcome (the CX report) back. The Station holding the
  Headquarters lease polls each `sources.<provider>` of every Operation on an interval,
  keeps a cursor per Operation and provider in the Registry, and queues items as briefs
  keyed `source_<provider>--<item>`: a changed item updates its queued brief, and a claimed
  or finished one is never queued again. Tracker text is fenced in the brief as untrusted
  data. Reports are worded by the Operation's cover policy.
- Sleepers: standing orders under `operation.<id>.sleepers.<name>` (a five-field UTC cron
  `schedule`, a `title` and a `prompt`) that queue a brief per scheduled window. A sleeper
  fires only after `ai6 sleeper authorize <operation> <name>` approves its exact definition
  (editing it withdraws the approval), and the brief's key is derived from the window, so
  a Headquarters failover cannot queue it twice. `ai6 sleeper list|authorize|revoke`.
- Source providers `ai6-source-github` (labeled issues and pull requests, comment and
  label back) and `ai6-source-jira` (JQL on Cloud or Server/Data Center, comment and
  workflow transition back).
- `ai6-diptel`: the native and WebAssembly wire contract for Session lifecycle, terminal
  bytes and resize frames, with test vectors.
- `ai6ctl`: a read-only operator command for health, Stations, Agent roles, Missions and
  Sessions.
- Outer Office: the Flutter desktop and web operator app, with Stations and the
  Headquarters Station, the Operation → Mission → Session board, Mission briefs, live
  terminals, administration, audit and an operator menu.
- `examples/config`, the documentation site with the Rust API reference, public API
  snapshots, and test, docs and release workflows.

- The Station's scheduler makes its Registry calls (check-in, lease renewals, election,
  intake) on Tokio's blocking pool, so a slow Registry does not stall the async workers.
- The Registry's operations are traits, one per record family (`BriefStore`,
  `StationStore`, `AccessTokenStore`, `CableStore`, `AuditStore`, `AgentRoleStore`,
  `ApprovalStore`, `QuarantineStore`, `SessionStore`, `SleeperStore`, `SourceStore`,
  `TimelineStore`, `UsageStore`), together `RegistryBackend`; `FileRegistry` implements
  them, and calling them on it needs `use ai6::directorates::registry::backend::*`. The
  Station, its Cable relay and `universal_exports::Gateway::{with_registry, with_access}`
  take `Arc<dyn RegistryBackend>`; `ServeConfig::with_registry` sets the Station's.
  `submit_brief`, `submit_mission_proposal` and `record_audit` return `()`, and `finish`
  returns whether it filed the outcome.
- A Station's roster comes from a `ConfigSource` (`load`, `changes_since` with a
  `ConfigRevision`): `TomlConfigDir` (the configuration directory, the default) or
  `MemoryConfigSource`, chosen with `ServeConfig::with_config_source`.
  `Roster::from_parts` and `Roster::builder` build a roster from typed records, with
  `Operation::new`, `Operation::validate`, `Agent::new`, `AgentRole::new`, `Cover::new`
  and its `with_*` settings, and `Covers::insert`. Projects are configured as Operations in
  `operations.toml`, Agents and roles in `agents.toml`.
- The detached wrapper passes a harness's environment through a FIFO, so nothing it
  carries is written on the Theater.
- The `daemon` feature brings `ureq`, `subtle` and `futures-util` (the runner's client,
  token checks and Cable relay); `publisher` adds only `url` and `ai6-diptel` on top of it.
- `AgentStart`, `AgentResume`, `AgentMessage`, `AgentEvent`, `UsageLimit` and `TokenUsage`
  are serde `Serialize` and `Deserialize`.
- A provider whose settings all have defaults is built with them when no configuration is
  given, so the `claude` and `codex` handlers load without one.
- The `ssh` transport has the host listen again for its open reverse forwards, on the same
  ports, when it reconnects.
- Access details: `Attempt::headers` is an ordered `Vec<(String, String)>`;
  `ai6::role_authorizer_from_toml` and `load_role_authorizer` read `access.toml`; the
  `coqui_roles` provider takes `scope_kinds`, `roles` and `rules`. `coqui_access_password`,
  `coqui_access_key` and `coqui_access_mtls` are configured with
  `{"source": {"file": {"path": P, "format": "toml"}}}` (or `json`) over an `accounts`, `keys` or
  `peers` table;
  a key's `hash` is labelled (`sha256:<hex>`), the key `prefix` is configurable, and a peer's
  `certificate` may be in any fingerprint spelling.
- Station TLS details: `ai6::station::identity` re-exports `coqui-peer-tls`'s `Identity`,
  `PeerId`, `TrustStore` and `Trust` (none at the crate root); `client_config` and
  `server_config` take a `Policy` and return `Built<..>`. Handshakes are TLS 1.3 only unless
  the policy allows 1.2. Peer ids print as `sha256:<hex>` and are read in any spelling.
- Harnesses start on a Windows Station: the `pty` provider answers ConPTY's cursor position
  query (`ESC[6n`) and removes it from the output, on Windows only, from a thread of its own.
  The Claude Code and Codex handlers open their terminal 32767 columns wide and read it with
  `ai6::directorates::q::terminal::JsonLines`, which removes ConPTY's mode and title
  sequences, bounds OSC and CSI parsing, and rejoins a line ConPTY broke at the terminal's
  width.
- Codex answer-only and assistant threads start only after a tool check. Every enabled Codex
  feature but `ai6_agent_codex::KEPT_FEATURES` is switched off, as are agents
  (`agents.enabled`) and the skills catalog. `codex debug prompt-input` is rendered on every
  start and must show exactly the thread's MCP tools, else the thread is refused, as is output
  it cannot read exactly. The feature list is reused, keyed by the executable, its version,
  the settings, the mode, `CODEX_HOME`, the home directories and `PATH`.
  `AI6_CODEX_TOOL_CHECK=warn` in the Agent's environment starts the thread with a `weakened`
  event. Codex 0.164 offers MCP tools only inside `functions.exec`, so Moneypenny is refused
  on it.
- A restricted Session (answer-only, assistant) that uses a tool outside its MCP servers is
  ended with a `failed` event naming the tool, in both handlers.
- The Codex handler declines a green ink approval read from a line the terminal rebuilt
  (`StreamLine::Json::rebuilt`) or with no earlier `item/started` for the same item and
  command, and records why as a `declined` event.
- A review refuses to start when the Operation's own `.ai6/agents.toml` sets `PATH`,
  `CODEX_HOME`, a `*_BASE_URL` or `AI6_CODEX_TOOL_CHECK` differently from the global roster.
- `AgentResume` carries `initial_context` (the Agent's context, its role's purpose and policy,
  Moneypenny's instructions), passed to Claude Code again as `--append-system-prompt` for a
  Session whose recorded prompt was compacted away. `AssistantJob` carries the conversation
  recap apart (`recap`), and a resume does not get it. Moneypenny's harness works in the same
  directory each time her conversation resumes on a Station, since Claude Code finds a Session
  only from the directory that recorded it.
- Codex answer-only (Chief of Staff) and assistant threads run with command execution,
  local image attachment, web search, sub-agents and app connectors switched off
  (`features.shell_tool`, `features.unified_exec`, `tools.view_image`, `web_search`,
  `features.multi_agent`, `features.apps`) as well as in the read-only sandbox, which alone
  would let Codex's shell read anything the Station's user can.
- Moneypenny's tool token is bound to the Station that runs her harness and reused for later
  messages to it, and a harness left on a Station the conversation moved away from loses its
  tools at once (its Station closes it when its accept is refused). A person holds at most
  two conversations with a harness or an answer pending
  (`with_live_conversations_per_person`); views are at most 64 KiB, conversations and people
  have byte budgets (`with_memory_limits`) and `ready` sends the newest 100 entries; an
  accepted answer silent for 10 minutes is given up (`with_answer_deadline`). Proposals
  refuse hidden characters, and the app shows any in a request as `<U+XXXX>`.
- The Headquarters Station places a brief on the facts of the Station that would run it: a
  brief naming no Agent gets one chosen per Station from that Station's handlers, and a
  Station's published capacity and running Sessions count, not the Headquarters Station's
  own.

### Fixed

- The `jira` Source reports a refused credential or a project it cannot see. Jira Cloud answers
  such a search with status 200 and no issues, so a revoked token used to look like no work, for
  as long as it stayed revoked. A poll that finds nothing now makes one more request to tell them
  apart. Flattened descriptions keep emoji, status lozenges and dates, a rejected comment or
  transition no longer blames the JQL, and a blank report is refused before any request, on
  `github` too. Found by running both providers against real services; their test fixtures are now
  recorded from that traffic ([Sources](https://jose-pr.github.io/ai6/missions/#sources)).
- A restricted Session over ACP now ends when an agent runs a tool it was refused, not only one
  it never asked about, and an agent cannot make a restricted tool pass by claiming another kind
  when it asks.
- A PostgreSQL connection now sets a keepalive interval, a tenth of its idle, unless its location
  gives one. Without it Windows sent probes 0 ms apart and reset any connection idle for 10
  seconds on a link slow enough that the answer had not arrived.
- The Stations view shows a Station to anyone holding `station.read` on it, even with no
  Operation's checkout. A control Station holds none, so the board said no Station had checked in.
- A Station's input poll no longer aborts every two seconds: the gateway holds it for `wait_ms`
  (`[publisher] input_wait`, 20 seconds by default, bounded by `max_poll_wait`) and answers `204`
  when nothing came.
- Idle Stations no longer poll Universal Exports in a loop while Moneypenny is off. The gateway
  holds the job poll for its wait (`[assistant.gateway] max_wait` bounds it), and a Station
  leaves at least `[assistant.desk] job_retry` between polls when the gateway answers early.

[Unreleased]: https://github.com/jose-pr/ai6/commits/main
