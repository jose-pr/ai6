# `ai6-agent-acp` — API header

Header-file-style reference for the `ai6-agent-acp` crate. It ships inside the package and is
self-contained. Development documentation lives at <https://github.com/jose-pr/ai6>.

No features. MSRV: Rust 1.89. Depends on `ai6` (features `acp`, `gate`), `coqui-acp`, the Agent
Client Protocol SDK (`agent-client-protocol`), `futures`, `serde`, `serde_json` and `toml`.
Contains no `unsafe` code. Also builds the test binary `ai6-acp-fake-agent`.

```rust
// Every field is schema section `agent`: an Agent's `handler_settings` may set them all.
// The provider's Guatiao `config` (Schema, FromValue, ToValue; unknown keys refused): the `station`
// record's `[providers.acp]` and an Agent's `handler_settings`.
pub struct AcpSettings {
    pub command: Option<String>, pub args: Vec<String>, pub env: BTreeMap<String, String>,
    pub meta: Map<String, Value>, pub model_option: Option<String>, pub effort_option: Option<String>,
    pub protocol: String,                       // "v1" only
    pub initialize_timeout_ms: u64,             // 20000
    pub request_timeout_ms: u64,                // 30000
    pub start_timeout_ms: u64,                  // 60000
    pub close_grace_ms: u64,                    // 2000
    pub abort_wait_ms: u64,                     // 5000
    pub diagnostic_lines: usize,                // 20
    pub exit_wait_ms: i64,                      // 1000
    pub poll_ms: i64,                           // 200
    pub unconfined_desk: bool,                  // false
    pub client_tools: bool,                     // false: the agent works through the client's fs/terminal requests; a Run on a remote Theater starts only with it
    pub limit_phrases: Vec<String>,             // "rate limited", "rate limit exceeded", "usage-exhausted", "usage limit", "quota exceeded", "spending-limit", "run out of credits", "402 payment required"
    pub text_flush_bytes: usize,                // 65536: agent text delivered mid-message
    pub max_tool_kinds: usize,                  // 4096: tool calls whose kind is kept
    pub describe_options: usize,                // 64: options `models` keeps of the agent's answer
    pub describe_values: usize,                 // 1024: values per option
    pub describe_modes: usize,                  // 64: modes
    pub describe_runs: usize,               // 500: runs, across pages
    pub describe_text_bytes: usize,             // 4096: identifier and text bytes
    pub describe_pages: usize,                  // 10: run list pages (coqui_acp DescribeLimits; any value)
}
pub struct AcpHandler;                           // AgentHandler provider id "acp"; stdio() = Json (pipe);
                                                 // program() = the settings' `command`, None without settings
```

- `TryFrom<AcpSettings>`: settings with no `command` build a handler whose `start` fails naming
  `handler_settings` (`args`, `env`, `meta` or `unconfined_desk` without one are refused, as are an
  empty `command` and a `protocol` other than `v1`).
- `start`/`resume` spawn `command args` through the given terminal with the settings' `env` under
  the Run's environment, then `AcpRun::connect` (see `ai6::directorates::section_00::acp`).
  The first prompt is `initial_context`, a read-only notice for answer-only/assistant Runs,
  and the task; `resume` uses `session/resume`, else `session/load`, else fails.
- MCP servers: `AI6_CABLE_MCP_{URL,TOKEN}` and an assistant's `<prefix>_{URL,TOKEN}` become HTTP
  `mcpServers`; `AI6_THEATER_MCP_URL` (remote hands with Theater tools) is refused, so `AI6_THEATER_MCP_TIMEOUT_MS` is never used.
- Remote Theater: the Station sets `AI6_THEATER_SERVED` and wraps the agent's terminal in `ai6::station::served::ServedTerminal`, which answers the agent's `fs/*` and `terminal/*` requests from the Theater. Without `client_tools = true` such a Run is refused (`GUATIAO_ERR_UNSUPPORTED`) before the agent starts; `weakenings` names the opt-in.
- Permissions: `GateDecider` (green ink); restricted Runs refuse all but reading and the tools
  of their own MCP servers. A tool the agent runs without asking is out of reach of this: on Grok
  an agent profile takes those away (`docs/acp.md`).
- Clearance: a Mission's `start` or `resume` at a clearance `ai6::clearance_runs_commands` denies
  (`desk`, anything else) fails with `GUATIAO_ERR_UNSUPPORTED`, before the agent starts, unless
  `unconfined_desk` is set; answer-only and assistant Runs are not refused. `weakenings` answers
  one line when `unconfined_desk` is set, whatever the Agent's clearance.
- `clearance_refusal` answers why a clearance `clearance_runs_commands` denies is refused, unless
  `unconfined_desk` is set, so a route of this handler is passed over before a Run starts.
- A prompt whose error contains one of `limit_phrases`, without regard to case, ends as a limit
  event (`resets_at` and `window` unset), not `failed`. The error's text is its message and the
  agent's reason, from a string `data` or an object `data`'s `message` (Grok out of credits:
  `Internal error: API error (status 402 Payment Required): ...`). A lost connection is never a
  limit, whatever the agent last wrote.
- `start_options(environment)` starts `command args` itself, with exactly the settings' `env` under
  `environment`, asks what the agent offers before any Run (`coqui_acp`'s `describe`, bounded by
  the `describe_*` settings, under `initialize_timeout_ms` and `request_timeout_ms`), and ends it.
  Each part keeps the outcome the agent gave: `models` are the values of the option of category
  `model`, `efforts` those of `thought_level`, `config` every other option with its values, `modes`
  the agent's modes and `sessions` its `session/list` (with `incomplete` when the list stops
  short). An agent that does not advertise the options request has `models`, `efforts` and `config`
  `NotSupported`, one that advertises it and could not tell is `Unknown` with its words, and an
  agent that lists options but has no model (or effort) option is `Unknown` for that part with the
  reason. An agent that cannot be started is `Unknown` in every part.
- An overlay's skill (`AgentStart::overlays`) is a routing line naming its `SKILL.md` in the first
  prompt, after `initial_context`: an ACP agent is any program, and the protocol has no skills.
- `assistant_scripts` and `assistant_skills` keep the trait defaults (none).
- A failed open appends the agent's last non-protocol output lines to the error; a connection
  lost later is `failed` with the agent's exit status and those lines.
- An interrupted turn the agent answers `cancelled` is `completed`; one it cancels by itself is
  `cancelled` with the text `TURN_CANCELLED` (`coqui_acp_provider`'s).

## Session commands

`session_commands()` says `compact` and `clear`: what the handler may do. Which an agent carries out is known
only to its session, which refuses (`GUATIAO_ERR_UNSUPPORTED`, so the Station goes on to the next step) a
command the agent cannot. A message in `ai6::SessionCommand`'s form is never prompted as words.

- `compact`: carried out only if the agent advertised a `compact` command (`available_commands_update`;
  `coqui_acp`'s `Event::Commands`, a leading slash and case ignored). It is sent as the prompt `/compact`,
  with a focus only when the advertised command has an input hint. The agent reports nothing a host can read
  of a compaction, so the turn ending well is the `compacted` event (trigger `manual`, no token counts); a
  turn that fails is that failure.
- `clear`: `session/new` on the same connection (`coqui_acp`'s `Session::new_session`), so the agent's process
  stays; the `cleared` event carries the new session id and the Run reports it. An agent that refuses a second
  session refuses the clear.
- A facade (a handler's session reached over ACP) passes the form through to the handler.
- The fake agent (`FAKE_COMMANDS=compact`) advertises commands, answers `/compact` and numbers its sessions;
  the tests use it.
- Measured with no model turn (`initialize`, `session/new`, read `available_commands_update`): Grok 1.0 advertises
  `compact` among some sixty commands, names with no slash, the list sent twice at session start. Pi was not
  installed here and `agy acp` answered nothing to a plain handshake, so neither is claimed; an agent that
  does not advertise `compact` is refused it and the Station goes on to a clear.

## Grok's login kept in the Registry

Grok runs under this handler. A `harness-login` pool account with `files = [".grok/auth.json"]`. Measured on
1.0.70 with a fake login and a loopback stand-in, never a real one:

- The file is `$GROK_HOME/auth.json`, else `$HOME/.grok/`; a map keyed by issuer and client, with `key`,
  `refresh_token` and an RFC 3339 `expires_at`. `auth.json.lock` beside it holds `pid:time` and is no login.
- `grok models` renews with no model turn within `GROK_AUTH_EARLY_INVALIDATION_SECS` (default 300) of the
  end, and stores the rotated token. At 15 minutes left it does nothing. A round needs
  `renew_env = { GROK_AUTH_EARLY_INVALIDATION_SECS = "3600" }` at `renew_within`, kept well below a new
  token's life: with a window past it, one command refreshed five times, since each reader judged the fresh
  token near its end.
- A refused refresh removes `auth.json` and still exits 0, printing that it is not authenticated.
- A running harness keeps its token in memory: a rewritten file is ignored on its next request, despite the
  documented hot reload, and taken after a 401. So a Run rewritten in place goes on with its old access
  token until that is refused.
- Its guide gives 7-day tokens, 30 days where the server gives no end.
- Unmeasured: whether the provider rotates the refresh token, and whether an old access token stays good
  after a renewal, which is what sharing rests on. Keep `max_concurrent = 1` until the live run across two
  hosts says otherwise.
