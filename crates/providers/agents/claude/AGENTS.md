# `ai6-agent-claude` — API header

Header-file-style reference for the `ai6-agent-claude` crate: every public item with its
signature, contract and gotchas, so a consuming agent skips the source. It ships inside
the package and is self-contained. Development documentation lives with the source at
<https://github.com/jose-pr/ai6>.

No features. MSRV: Rust 1.89. The crate depends on `ai6`, `coqui-acp-claude` (Claude Code's session: its process, stream-json
parsing, control requests and exit), `serde`, `serde_json` and `toml`.
It exposes `ClaudeHandler` and `ClaudeConfig` from the root. The crate contains no
`unsafe` code.

## `ClaudeConfig`

Every key is optional; each default is the value the handler used before it was a key. Counts
and bytes are plain numbers (a large number takes the bound away); a key ending `_ms` is
milliseconds.

| Key | Default | What |
| --- | --- | --- |
| `executable` | `claude` | Executable visible to the terminal environment |
| `json_line_bytes` | 67108864 | Bytes of one line of Claude Code's output held before what there is is handed over |
| `csi_bytes` | 64 | Bytes of one terminal control sequence before it is dropped |
| `tail_lines` | 8 | Non-JSON lines a failed Run quotes |
| `tail_line_bytes` | 512 | Bytes of each of those lines |
| `close_wait_ms` | 2000 | How long `close` waits for Claude Code to have exited |
| `exit_wait_ms` | 1000 | How long the end of the output waits for the exit status |
| `initialize_wait_ms` | 30000 | How long a starting Run waits for Claude Code to answer `initialize`, which it does after its `SessionStart` hooks have run |
| `allowed_tools` | empty | Permission rules added to the allow list; an Agent sets them in `handler_settings` |
| `denied_tools` | empty | Rules added to the deny list; a deny rule beats an allow rule |

Only `allowed_tools` and `denied_tools` (schema section `agent`) may be set in an Agent's
`handler_settings`; every other key, `executable` among them, is refused there as a Station setting.
A Station sets them all in `[providers.claude]` of its `station` record. `allowed_tools` and `denied_tools`
are lists of Claude Code permission rules; an unknown key is refused by the configuration schema,
naming `claude` and the key, and a rule that does not start with a letter makes the build fail
with `GUATIAO_ERR_BAD_VALUE`.

## `ClaudeHandler`

`ClaudeHandler` and `ClaudeConfig` implement the `ai6::directorates::section_00::agent::AgentHandler` Guatiao
kind. `ClaudeConfig` selects the executable and the handler's bounds; `ClaudeHandler` launches Claude Code through
the terminal instance supplied by AI6. Initial context becomes appended system
instructions (`--append-system-prompt-file`, a file in a directory of the Run's own, owner-only and removed when the Run is dropped, since a charge's logbook can pass the 32,767 characters a Windows command line holds) before the task prompt is written to the stream.
The model and the effort are each passed as one `--flag=VALUE` argument, so a value that
starts with `-` is never read as another option.
Claude's provider ID is returned from `run_id()` after the provider emits it
and is supplied unchanged to `resume`. Claude Code 2.1.310 records the system prompt with
the Run (`--system-prompt-snapshot`, on by default) and reuses it on resume until the
Run is compacted; after that it builds the prompt from the resuming launch, so resume
passes `AgentResume::initial_context` the same way too when it is not empty.
A restricted Run (`answer_only`, or `assistant`) whose `assistant` message calls a tool
not named `mcp__<server>__<tool>` for one of its servers (nor, for an assistant, one of the
built-in tools its mode offers: the file tools, `Bash`, `WebFetch`, `WebSearch`) is killed,
ends with a `failed`
event naming the tools, and nothing read after that becomes an event. The check is an
allow-list of content block types: `text`, `thinking`, `redacted_thinking` and a `tool_use`
of an allowed name pass; any other block trips it, named `TYPE` or `TYPE:NAME`
(`server_tool_use:advisor`, `mcp_tool_use:echo`, `web_search_tool_result`, `untyped`, or a
type Claude Code adds later): those the Messages API runs itself, outside every MCP server,
and their results, which a restricted Run never may have. Whether Claude Code's stream
carries such blocks is not documented; the block types are the Messages API's. A restricted Run also runs with
`CLAUDE_CODE_DISABLE_ADVISOR_TOOL=1` in its environment, overriding the Agent's: Claude Code
2.1.310 otherwise attaches its server-side `advisor` tool to model requests (seen with
`claude-opus-5-5`), and neither `--restricted`, `--tools=` nor a deny rule removes it. That
variable is the only documented switch (code.claude.com/docs/en/advisor and
`/docs/en/env-vars`); no setting, flag or permission rule turns server-side tools off as a
class. `--resume=<id>` finds a Run only from the directory that recorded
it (Claude Code 2.1.310: from another one it answers "No conversation found with run
ID"), so resume must be given that working directory. A Run is a `coqui_acp_claude::ClaudeSession` started through the Station's terminal
(`terminal.rs` adapts it as the driver's `Spawn`, keeping the terminal's output read through
`JsonLines` and dropping the echo of what was written). The driver starts Claude Code with the flags
it always passes (`-p --input-format=stream-json --output-format=stream-json --verbose
--replay-user-messages`, `--resume=ID` to resume) and this crate's flags after them, with
`--include-partial-messages` and `--permission-prompts` off, writes an `initialize` control
request, and waits up to 30 s for its answer, which Claude Code gives with no message written
(its stream's own initialization still comes only after a message), before the first message goes
out. A Claude Code that ends, or refuses `initialize`, before it answers still starts a Run, which
ends with one `failed` event naming how it ended. Every line Claude writes reaches this crate first,
through the driver's line hook, where the restricted Run's check and the Run's events are made from
it (`AgentEvent::data` is the line as the terminal wrote it). `run_id()` is `None` until Claude reports the
Run; a reported ID other than the one resumed makes `next_event` fail ("Claude resumed a
different Run than requested"), and a Run Claude cannot find ends with a `failed`
event quoting its message. The end of Claude's output is the terminal's
end-of-file, or Claude's exit while the terminal keeps the output open (the driver asks the
terminal's `exit_status` every 100 ms). After every line written before it, that emits one
`failed` event whose text names the exit (`exited with code N`, `was ended by signal N`, or
`closed its terminal` when the terminal cannot tell) and quotes the last eight lines Claude
wrote that were not JSON (512 bytes each); a read timeout otherwise returns `None`. `close`
kills the terminal and waits up to 2 s for its exit status, so the working directory is free
when it returns.

`program()` answers `executable`, which the Station looks up on the Run's own `PATH` before it
starts it. `stdio()` answers `HarnessStdio::Json`, so the Station starts Claude Code in a terminal
provider without a terminal (`pipe`) and refuses one that gives it a terminal: with `-p`,
Claude Code 2.1.310 exits at once when its standard input is a terminal ("Input must be
provided either through stdin or as a prompt argument when using --print").

`interrupt` writes one stream-json control request,
`{"type":"control_request","request_id":"ID","request":{"subtype":"interrupt"}}`
(`ID` is the driver's own, numbered per Run), the shape the Agent SDK sends; no `^C` byte is written,
since without a terminal it would reach Claude as data. Claude answers with a
`control_response` line, which `next_event` reads and drops, never an event; one whose
`response.subtype` is `error` is logged to standard error with its `error`. Claude Code
2.1.310 answers an interrupt with `success` and `{"still_queued":[]}` even when no turn is
running, and stays running (checked against that version over pipes, with no message sent).
Each message and request is one line the driver queues for a writer thread, so an interrupt sent
while a message is being written cannot land inside it, and a Claude Code that has stopped reading
holds up no caller.

The terminal is opened at `STREAM_COLS` (32767) columns and read with
`ai6::directorates::q::terminal::JsonLines`, so the controls ConPTY writes on Windows and a
line it breaks are read as the stream Claude wrote; a line that is not JSON becomes an event
of kind `output` with the line as text.

A usage or rate limit is emitted as an event of kind `limit` (`ai6::LIMIT_EVENT`) with
`AgentEvent::limit` set, never as `completed`. Two stream shapes are recognised: a
`rate_limit_event` whose `rate_limit_info.status` is `rejected` (reset time from `resetsAt`,
window from `rateLimitType`), and an error `result` whose text names the limit
(`usage limit`, `limit reached` or `hit your limit`). For the latter the reset time is the
number after a trailing `|` (`... usage limit reached|1790000000`); a limit stated only as a
local clock time ("resets 3pm") leaves `resets_at` as `None` rather than guessing a date.
Seconds and milliseconds are both accepted. Other `rate_limit_event` statuses pass through
unchanged. The limit carries its `kind` (`overage` is a credit, the plan's windows and Claude Code's
own words a usage quota, a bare 429 a rate limit, words of a context window a context window) and
`continuable`; a limit that is not continuable (a context window) does not follow the account, and
the Station starts the conversation over in a fresh session instead of waiting or rotating. Claude
Code's autocompact is left on. These shapes come from recorded protocol fixtures, not from a live account.

Every `rate_limit_event`, whatever its status, also sets `AgentEvent::report` to one
`Bucket`: its id from `rateLimitType` (`unknown` when absent), `status` (`allowed`, `allowed_warning`,
`rejected` as ok, warning, exhausted), a fixed window ending at `resetsAt`, and used thousandths of 1000
from `utilization` only when it is a fraction between 0 and 1. `usage_support` is `needs_turn`: Claude Code's
usage is read from turns alone. `utilization` is in the published `SDKRateLimitInfo` type of
`@anthropic-ai/claude-agent-sdk` (0.3.310) without a documented scale and has not been seen
from a live account, so another scale leaves `used_permille` as `None`. Other events carry
no quota.

A `result` with `is_error` true or an `error_*` subtype is an event of kind `failed`, never
`completed`, with its `result` text or its `errors`: Claude Code 2.1.316 writes such a result when no
login reached a model (`subtype: success`) and when a turn was interrupted
(`error_during_execution`), and stays running in both.

A `result` event also carries the report's `spend`: its `usage` block (`input_tokens`,
`output_tokens`, `cache_creation_input_tokens` as cache writes, `cache_read_input_tokens`) and
`total_cost_usd` in micro-dollars, running totals. Whether `usage` is per turn or per
process is not confirmed from a live account, so the daemon counts a decrease as a new
counter. An `assistant` message with tool-call blocks (above) becomes kind `tool` with
`AgentEvent::tools` set to their names. `AgentStart::max_cost_micro_usd` and
`AgentResume::max_cost_micro_usd` are passed as `--max-budget-usd`.

When AI6 supplies both `AI6_CABLE_MCP_URL` and `AI6_CABLE_MCP_TOKEN`, the handler adds
the authenticated Streamable HTTP Cable server through `--mcp-config`. The config contains
environment placeholders; the bearer token never appears in argv, and its tools are allowed by
server (`mcp__ai6-cables` in `--allowedTools`). If either variable is absent, no AI6 MCP
configuration is added.

When AI6 supplies `AI6_THEATER_MCP_URL` and `AI6_THEATER_MCP_TOKEN` the Run is in
remote-hands mode: its work is on a remote Theater, reached only through the Theater tools.
The handler then registers that server as `ai6-theater` (same placeholder scheme), allows its
tools (`mcp__ai6-theater`) and keeps Claude's own shell and file tools off (below) so nothing it
does lands on the Station. This applies to resume as well.
The handler also sets `MCP_TOOL_TIMEOUT` (milliseconds; Claude Code's default is 60 s) to the
Station's `AI6_THEATER_MCP_TIMEOUT_MS`, so a long `theater_run` is not cut off; a `MCP_TOOL_TIMEOUT` the
Agent's own environment sets stands.

With `AI6_THEATER_PLUGIN_DIR` the shell is taken over by the Station's hook plugin. `start` with an empty `prompt`
starts Claude Code and sends nothing: the Station holds the first message until the plugin's start hook has reported,
and sends it itself. `AI6_THEATER_PLUGIN_MIN_VERSION` names the oldest Claude Code whose hook refuses a call when it
fails; a Claude Code older than it, or one that reports no version, is refused at `start` and `resume`
(`GUATIAO_ERR_UNSUPPORTED`) before anything is sent.

A field Run, one neither answer-only nor an assistant, on start and resume gets, by
`AgentStart::clearance` or `AgentResume::clearance`, each variadic list closed by the next flag. At
`field` and `00`:

```text
--tools Read,Glob,Grep,Edit,Write,NotebookEdit,Bash,PowerShell,TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate[,the tool of each allowed_tools rule]
--permission-mode dontAsk
--disallowedTools WebFetch,WebSearch,Agent[,denied_tools]
--allowedTools [mcp__ai6-cables,][mcp__ai6-theater,]Read,Glob,Grep,Edit(/**),Bash,PowerShell,TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate[,allowed_tools]
```

At `desk` and any clearance that is not one of the three (`ai6::clearance_runs_commands`), an empty
one included:

```text
--tools Read,Glob,Grep,Edit,Write,NotebookEdit,TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate[,the tool of each allowed_tools rule]
--permission-mode dontAsk
--disallowedTools WebFetch,WebSearch,Agent,Bash,PowerShell[,denied_tools]
--allowedTools [mcp__ai6-cables,][mcp__ai6-theater,]Read,Glob,Grep,Edit(/**),TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate[,allowed_tools]
```

At `ai6::READ_CLEARANCE` (`read`, a Run held to reading until its plan passes) `--tools
Read,Glob,Grep`, `--permission-mode dontAsk`, the deny list of `desk` and all that writes or
runs, and `--allowedTools [mcp__ai6-cables,]Read(/**)`: a `Read` rule given as a flag is rooted at
the working directory and covers `Glob` and `Grep`. Measured with 2.1.326 against the loopback
stand-in: a file inside the working directory read, and `Read`, `Grep` and `Glob` of the directory
above it were denied, which the bare `Read,Glob,Grep` rules had allowed, and so were a symlink in the working directory to a file outside it and one to a directory (Windows). No setting of AI6 adds to it; the user's own settings file still loads (`--setting-sources user`).

An `allowed_tools` rule for a tool on the deny list takes that tool off it; an `mcp__` rule offers
nothing, since `--tools` is about built-in tools. In remote-hands mode the eight tools
`Bash,PowerShell,Edit,Write,NotebookEdit,Read,Glob,Grep` leave `--tools` and the default allow
rules and join the deny list, and `allowed_tools` cannot bring them back; at `desk` the deny list
also takes `mcp__ai6-theater__theater_run` and `mcp__ai6-theater__theater_write`, which a rule naming
one lifts. `AgentHandler::weakenings` answers one line per `allowed_tools` rule not denied by
`denied_tools` that is for `Bash`, `PowerShell` or one of those two tools (`allowed_tools adds RULE
to what its desk Runs may call`, whatever the Agent's configured clearance, since it can come to
work at `desk`), or that is not on the default allow list (`… its field Runs …`).

Measured at `desk` with 2.1.316 against the same stand-in, on Windows: `Bash` and `PowerShell`
answered `No such tool available`, with `CLAUDE_CODE_USE_POWERSHELL_TOOL=1` set and with a
`PreToolUse` hook that never saw a call, and nothing ran; `Write` inside the working directory,
`Read`, `Glob`, `Grep`, `TaskCreate` and a tool of `mcp__ai6-cables` ran; `Write` outside it, through
`..`, to `.git/x` and to `.claude/settings.json` was denied. With `allowed_tools = ["Bash"]` it ran,
through the hook, and `PowerShell` stayed out. A tool of an allowed server denied by name
(`mcp__ai6-cables__echo`) answered `No such tool available`. A Run started at `field` and resumed
with the `desk` flags was offered no `Bash` or `PowerShell`, and one started at `desk` and resumed
with the `field` flags was offered both: the flags of the launch decide.

`--tools` is there because `dontAsk` denies only what would prompt. Measured with 2.1.316 against a
loopback stand-in for the API (no model reached), on Windows and on Linux. With `dontAsk` and the
allow rules alone, on Windows, `Agent`, `CronCreate` and `SendMessage` ran, and `WebFetch` fetched
`docs.python.org`. With the flags above:

- `Write` inside the working directory and below it, `Bash`, `git add` and `git commit` through
  `Bash`, `Read`, `Glob`, `Grep`, `TaskCreate` and a tool of `mcp__ai6-cables` ran; so did
  `PowerShell` on Windows with `CLAUDE_CODE_USE_POWERSHELL_TOOL=1`, a variable without which Claude
  Code does not offer it (`No such tool available`, on Linux too, where naming it does no harm);
- `Write` outside the working directory, through `..`, and to `.git/x` and `.claude/settings.json`
  in it was denied under `dontAsk`, as was a tool of an MCP server no rule names, and each of those
  is in `result.permission_denials`;
- `WebFetch`, `WebSearch`, `Agent`, `Skill`, `CronCreate`, `RemoteTrigger`, `EnterWorktree`,
  `SendMessage` and `TodoWrite` answered `No such tool available`: that is a failed call the model
  sees, not a denial, and none is in `permission_denials`. `TodoWrite` is there only under
  `CLAUDE_CODE_ENABLE_TASKS=0`, in place of the `Task` tools;
- `Read` outside the working directory ran, as a bare `Read` rule says, and `Bash` wrote outside it
  with a redirect: the rules bind the file tools, not what a command does;
- a `PreToolUse` hook with the matcher `Bash|PowerShell` ran for each call of either tool, and a
  command it denied did not run, ended up in `permission_denials` as `Bash`, and left the turn a
  success.

MCP tools are offered directly under `--tools`: without `ToolSearch` Claude Code does not defer them.

`result.permission_denials` lists a turn's refused calls, per turn (a second turn in the same process
listed none). A `result` with any becomes two events: first one of kind `denied` (`DENIED_EVENT`)
whose text names each tool once, `Write, Bash`, with no `data` or `tools`, since the calls' input
may hold anything and they did not run; then its `completed` or `failed`.

With the Cable endpoint present, start and resume also pass `--settings` with the green ink
gate: `{"disableAllHooks": false, "hooks": {"PreToolUse": [{"matcher": "Bash|PowerShell",
"hooks": [{"type": "command", "command": PROGRAM, "args": ["green-ink", "gate",
"--cable-url", URL], "timeout": 60, "onFailure": "block"}]}]}}`. `URL` is the Run's
`AI6_CABLE_MCP_URL`, pinned in the hook so a project's settings (`env`) cannot point the gate
elsewhere; the token stays in the environment, out of every command line (a redirected token
only makes the gate hold). `PROGRAM` is `AI6_GREEN_INK_GATE` from the Run environment
(which only the Agent's roster can set) when not blank, else the executable hosting the
handler (`ai6` on a Station or field runner). The hook asks the Station whether a live green ink approval covers
each governed step of a shell command and denies the call otherwise
(`ai6::directorates::section_00::gate`). `onFailure` needs Claude Code 2.1.295 or later; a
hook that cannot start or times out then blocks the call. Seen with Claude Code 2.1.316 and a real
model turn: the gate refused a `git push` to a protected ref, the turn's `result` listed `Bash` under
`permission_denials`, and the same command ran after a person approved the step.

When `AgentStart::project_settings` (or `AgentResume::project_settings`) is `false`, the
default AI6 decides for an Operation, start and resume add `--setting-sources user`: Claude
Code loads its user setting source only. The `project` source is what loads the working
directory's `.claude/settings.json` and its hooks, project `CLAUDE.md` and `.claude/rules`,
and project skills, commands and subagents, and `local` loads `.claude/settings.local.json`
and `CLAUDE.local.md`, so none of those load (Agent SDK reference, "Control filesystem
settings with settingSources", which the CLI flag sets). Project instructions in `CLAUDE.md`
are therefore not read either. `--strict-mcp-config` is added unless both
`project_settings` and `project_mcp` are `true`, so `.mcp.json` servers connect only when
the Operation's pinned manifest holds that file or it loads project settings outright.
`--settings` (the green ink hook) sits above the setting files and applies in every mode.
These follow the Claude Code documentation; they are not exercised against a live Claude
Code.

When `AgentStart::answer_only` (or `AgentResume::answer_only`) is `true`, which AI6 sets for
a Chief of Staff review, start and resume add, in place of the project settings, MCP and gate
flags: `--restricted`, `--tools=`, `--disallowedTools
Bash,PowerShell,Edit,Write,NotebookEdit,Read,Glob,Grep,WebFetch,WebSearch,Task,Agent,TodoWrite,mcp__*`,
`--setting-sources user`, `--strict-mcp-config` and `--mcp-config {"mcpServers":{}}`, and the
environment variable `CLAUDE_CODE_DISABLE_CLAUDE_MDS=1`. Measured with 2.1.326 against the loopback
stand-in for the API (no model reached): with
`--setting-sources user` alone the user's own `CLAUDE.md` still reached the request, though the
checkout's `CLAUDE.md`, `AGENTS.md`, `CLAUDE.local.md` and `.claude/CLAUDE.md` and a parent
directory's did not; with `--restricted`, or with the variable, none reached it. An
assistant Run's list is the same with `Skill` in place of `mcp__*`. An assistant whose
mode names `files` instead gets `--tools Read,Write,Edit,Glob,Grep`, `--permission-mode
dontAsk`, `--disallowedTools Bash,PowerShell,NotebookEdit,WebFetch,WebSearch,Task,Agent,
TodoWrite,Skill,Edit(**/.*),Edit(**/.*/**)` (no path with a name starting with `.`) and `--allowedTools mcp__<server>,…,Read,Glob,Grep,Edit(/<dir>/**),…` (Edit
rules cover Write; `/` is the working directory), and its tripwire lets those five tools
through. Measured with 2.1.310 against a loopback stand-in for the API (no model reached):
Write and Edit under `personal/` ran; Write to another directory, to the working directory's
own `CLAUDE.md`, to `personal/.git/hooks` and to `personal/../x` were denied; `--restricted`
refused Read outside the working directory. With the dot-path rules, Write and Edit to
`.git/config`, `.GIT/config`, `.git./config`, `PERSONAL\.git\config`, `.gitattributes`,
`notes/.hidden` and `scratch/.x` were refused on Windows, and so were writes through 8.3
short names (`GIT~1\config`, `GITATT~1`) even after reading them. Under `--restricted` the working directory's
`CLAUDE.md` does not load, with or without `--setting-sources user,project`, so a mode's
`context_file` is joined to the standing context in that one file, which reached the request's
system prompt. Every assistant Run also has `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`.

An assistant's scripts and network (code.claude.com/docs/en/sandboxing, /permissions and
/settings-reference): `--tools` names exactly the built-in tools its parts call for, in the
order file tools, `Bash` (interpreters), `WebFetch` (a network that reaches a host),
`WebSearch` (`open` only, since a search takes no host list), under `--permission-mode
dontAsk`; `--disallowedTools` names every other one of its list, and `--allowedTools` adds
`Bash(<interpreter> *)` per interpreter, `WebFetch(domain:<host>)` per host of a `limited`
network, or `WebFetch(domain:*),WebSearch` for `open`. With interpreters, `--settings` holds
the sandbox: `enabled`, `failIfUnavailable: true`, `autoAllowBashIfSandboxed: false`,
`allowUnsandboxedCommands: false`, `filesystem` (`allowWrite` the mode's `files` under the
working directory; `denyWrite` its `read_only` paths, `.claude`, the working directory's
`.git` and each writable directory's `.git`, so a planted `.git/config` an unsandboxed git
could act on is refused; `denyRead` `["/"]` and `allowRead` the working directory, the
platform's paths an interpreter needs (Linux: `/usr`, `/bin`, `/sbin`, `/lib`, `/lib64`, the
`/etc` files `ld.so.cache`, `ld.so.conf`, `ld.so.conf.d`, `ssl`, `pki`, `crypto-policies`,
`ca-certificates`, `localtime`, `hosts`, `resolv.conf`, `nsswitch.conf`, `host.conf`,
`gai.conf`, `services`, `protocols`, `passwd`, `group`, `alternatives`, the devices `null`,
`zero`, `random`, `urandom`, `tty`, and the sandbox's own network relay sockets by name,
`/tmp/claude-http-*.sock`, `/tmp/srt-mux-*.sock`, or the same two under the Run's
`CLAUDE_CODE_TMPDIR` when it has one; macOS: `/usr`, `/bin`, `/sbin`, `/System`,
`/Library/Developer/CommandLineTools`, `/private/var/db/xcode_select_link`,
`/private/var/select`, the `/private/etc` files `ssl`, `hosts`, `resolv.conf`, `localtime`,
`passwd`, `group`, `services`, `protocols`, and the same devices) and each interpreter's install
directory (`ai6::directorates::section_00::programs::program_dirs`: its directory on the
harness's `PATH` with links followed, the one above when that is `bin`, unless it is `/`, holds
the home or working directory or a credential directory, or lies in one); `denyRead` also
`programs::station_paths` (`/etc/ai6`, `/usr/local/etc`, `/usr/etc`, AI6's platform state
directory, the Station's own directories in `AssistantMode::station_paths`, and the program
hosting the handler, its directory or the file alone when
an interpreter's directory holds it; none that holds the working directory): a `denyRead`
inside an `allowRead` wins, an `allowRead` inside a `denyRead` wins too, and the same path in
both is readable. So `/etc/ai6`, `/opt`, `/var`, the home directory,
AI6's files and IPC sockets, `/proc` and other conversations stay unreadable), `network`
(`allowedDomains` the hosts, `["*"]` for `open`, none for `denied`; `deniedDomains` the names
and single addresses of `network.denied`, categories expanded, an IPv6 one in brackets, and
nothing when it is empty, under `open` too; `strictAllowlist: true`), `credentials.envVars`
denying (`mode: "deny"`) every
variable of the Run's environment but `PATH`, `HOME`, `USERPROFILE`, `APPDATA`,
`LOCALAPPDATA`, `SYSTEMROOT`, `TEMP`, `TMP`, `TMPDIR`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TERM` and
`TZ` (the proxy variables among the denied, since a proxy URL may carry basic-auth), and always
`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `CLAUDE_CODE_OAUTH_TOKEN`;
`credentials.files` denying each directory a credential variable names (`CLAUDE_CONFIG_DIR`,
`CODEX_HOME`, any `*_HOME`); and `permissions.blockReadsOutsideWorkingDirectories: true`. The
start is refused (`GUATIAO_ERR_BAD_VALUE`) when the environment has a variable whose name is
not letters, digits and `_`, which `credentials.envVars` cannot name, and
(`GUATIAO_ERR_UNSUPPORTED`) when `network.denied` holds a network or a range category
(`loopback`, `private`, `link-local`) while the network reaches a host: the sandbox's proxy
matches names and single addresses only. A
mode with `unsandboxed` gets `{"sandbox":{"enabled":false},"permissions":{…}}` instead. Any
network but `denied` adds, in the same `--settings`, a `PreToolUse` hook on `WebFetch` running
`PROGRAM assistant web-gate [--hosts …] [--deny …]` (`PROGRAM` as for the green ink gate,
`timeout` 60, `onFailure: "block"`, `disableAllHooks: false`): `--hosts` is the `limited`
allow-list, `--deny` the entries of `network.denied` as given, which the gate checks by name
and by every address a name resolves to. A network
that reaches nothing adds `CLAUDE_CODE_DISABLE_WEB_FETCH=1` to the environment. The desk gives each conversation its own `CLAUDE_CONFIG_DIR`, so the Agent's
configuration directory (a shared login, every person's transcripts) stays out, and its own
`TMPDIR` and `CLAUDE_CODE_TMPDIR`, since Claude Code derives the sandbox's `$TMPDIR` from the
harness's `TMPDIR` and otherwise every conversation of the Station's user shares
`/tmp/claude-<uid>`. When Claude Code managed settings exist as files on the Station
(`/etc/claude-code`, `/Library/Application Support/ClaudeCode`, `C:\Program
Files\ClaudeCode`), each start logs `ai6: Claude Code managed settings at … apply to
Moneypenny's harness too: …`: they merge with AI6's sandbox and permissions, and
`allowManagedHooksOnly` would drop the WebFetch gate. Settings delivered by MDM or the claude.ai
console are not seen.

Measured with 2.1.310 against a loopback stand-in for the API (no model reached), on Linux
(WSL2 with `bwrap` and `socat`), with the settings above: `python3 -c …` and `python3
personal/calc.py` ran, `ssl`, `sqlite3`, `os.urandom` and HTTPS through the proxy worked, and
`/etc/passwd` was readable, while `/etc/ai6-probe/secrets/token`, `/etc/hostname` and
`/etc/shadow` were `No such file` (with `/etc` re-opened whole, as before, the secrets file was
read); `/usr/local/x` denied inside an allowed `/usr` was unreadable, and a path both allowed
and denied was readable; `sh -c` was denied; a script reading the home
directory, another conversation's directory, the context file or the configuration directory
got `No such file`; writes to `shared/`, `CLAUDE.md`, `<wd>/.git` and `personal/.git` failed
and left nothing on the host; no credential variable reached it; it saw only PIDs 1 to 3 (its
own PID namespace) and `/proc/1/environ` was refused; its own `getaddrinfo` failed (no
network or resolver in its namespace); with the per-conversation `TMPDIR` it could not read a
file another conversation left in `/tmp/claude-<uid>`, which it could without; a script
reached a listed host through the proxy (`502` on a name that does not resolve) and got `403`
for any other; under `open` it reached `example.com`. The proxy matches `deniedDomains`
entries by name and by the addresses a name resolves to (`localtest.me` and
`127.0.0.1.nip.io` "resolved to a deny-listed address" with `127.0.0.1` listed) and treats
`[::ffff:127.0.0.1]`, `2130706433` and `127.1` as `127.0.0.1`, but takes no network:
`127.0.0.0/8`, `10.0.0.0/8` and `169.254.0.0/16` listed left `127.0.0.2`, `127.5.5.5`,
`10.1.2.3.nip.io` and `169.254.169.254` reachable. With nothing listed it refused, on its own,
names that resolve to loopback and the address `127.0.0.1`, while `127.0.0.2` and `0.0.0.0`
reached a service listening on all addresses. `denyRead: ["/"]` without the relay
sockets re-opened cuts every script off from the proxy (`RemoteDisconnected`, even for a
listed host), and re-opening the whole temporary directory makes `bwrap` fail to start, hence
the two sockets by name. Without deny-all reads a script sees AI6's own IPC sockets in `/tmp`
(`guatiao-remote-shm-*.sock`); with it, only the two relay sockets. WebFetch fetched a listed
host and refused an unlisted one, and the hook refused `docs.python.org` and
`developer.mozilla.org` (documentation domains Claude Code fetches without a rule).
`WebFetch(domain:*)` in `--allowedTools` does not
open the sandbox to scripts, so `open` names `*` in `allowedDomains` itself. On native Windows
`sandbox.enabled` with `failIfUnavailable` makes Claude Code exit at start ("sandbox required
but unavailable"); with the sandbox off a script reached any host, and a command Claude Code
cannot trace (`python3 -c "…"`) was refused by `dontAsk`. Planted into the configuration
directory, a `settings.json` with `permissions.allow` `Bash(*)`, `defaultMode`
`bypassPermissions`, `sandbox.excludedCommands` `["*"]` and a `PreToolUse` hook did not take
effect under `--restricted` (the denied command stayed denied and the hook did not run), and
the desk's own per-conversation configuration directory holds no such file anyway.
`assistant_scripts` answers why the sandbox cannot run: native Windows, another platform than
macOS or Linux, or `bwrap` or `socat` missing from the environment's `PATH` (else the
Station's). WSL1 passes that check and is stopped by `failIfUnavailable`. `assistant_skills`
answers `None`: only the `--plugin-dir` plugin's skills load. `image_input` answers `None`: a
prompt or message in AI6's content form (`ai6::MessageContent`) is sent as one stream-json user
message whose content is a base64 `image` block per image, then the text. Inferred, not
measured: that a Linux host without `bwrap` makes Claude Code exit at start, as the settings
reference says; the macOS read roots and relay (macOS uses Seatbelt and was not available to
measure).

An assistant whose mode names `skills` (with `skills_dir`, refused with `BAD_VALUE` without
one) also gets `Skill` in `--tools`, last (`--tools Skill` alone without other parts), under
`dontAsk`, `Skill` left out of the deny list, `Skill(ai6:<name>)` per skill in
`--allowedTools`, `--plugin-dir <skills_dir>`, and, unless `skill_commands`,
`"disableSkillShellExecution": true` in the one `--settings` value beside the sandbox and the
WebFetch gate; its tripwire lets `Skill` through. The desk installs the plugin in the working
directory's `.claude`, which the sandbox's `denyWrite` keeps her scripts from changing. Measured with
2.1.311 on Windows against a loopback stand-in for the API, with this argv: under
`--restricted` no skill loaded from the working directory's `.claude/skills` (with
`--setting-sources user` or `user,project`), from an `--add-dir` directory, from
`$CLAUDE_CONFIG_DIR/skills` or `~/.claude/skills`, from a nested `.claude/skills`, or from a
plugin installed from a marketplace and enabled in user settings (each answered `Unknown
skill`; without `--restricted` the personal and installed ones loaded); the `--plugin-dir`
plugin's skills were listed and launched as `ai6:<name>` and as the bare name. A plugin skill
not named in `--allowedTools` still launched under `dontAsk`, so the allow rules do not keep
a skill out: only what is in the plugin directory loads. A skill's injected command failed
the whole skill on the Bash permission check; with `disableSkillShellExecution` it was
replaced by a notice and the skill loaded. A skill's other files were readable with `Read`
(the plugin is inside the working directory) and Write to them was denied by the dot-path
rule.

A Mission whose `AgentStart::overlays` or `AgentResume::overlays` has a skill with `native` set and a
`plugin_dir` gets, at every clearance, `Skill` last in `--tools`, `Skill(ai6:<name>)` per such skill in
`--allowedTools`, `--plugin-dir <plugin_dir>`, and `"disableSkillShellExecution": true` in the one
`--settings` value beside the green ink gate. A skill without `native` (its overlay's harness hint) is
a routing line after the standing context (`RunOverlays::routed_context`). Measured with 2.1.318 on
Windows against a loopback stand-in for the API, with this argv at `field` and `desk`: the request's
system prompt listed `ai6:<name>`, the skill launched as `ai6:<name>` and as the bare name, a name it
does not hold answered `Unknown skill`, `Read` of the plugin's files ran and `Write` to them was
denied; without `Skill` in `--tools` the call answered `No such tool available`. With `Skill` on,
what Claude Code ships and the user's own directory holds is listed beside the plugin's (seen:
`dataviz`), which is why injected commands stay off.

`MultiEdit` and `LS`
are not denied: Claude Code 2.1.310 warns that such a rule matches no known tool. `Task` is
the former name of `Agent`, which Claude Code still accepts. Taken
from `claude --help` (2.1.310) and the CLI reference: `--tools ""` turns every built-in tool
off but not MCP tools, hence the `mcp__*` denial and the empty strict MCP config;
`--restricted` (2.1.248 or later) removes the command and code tools and WebFetch and loads
only managed settings besides AI6's. Inferred, not checked against a live Claude Code: that
`--tools=` parses as the empty list, and that a stored login or `ANTHROPIC_API_KEY` still
authenticates under `--restricted`. A Claude Code that does not know a flag refuses to start,
which ends the review without an answer.

## Compacting and clearing a live Run

`session_commands()` reports `compact` and `clear`. A message in `ai6::SessionCommand`'s form
(`ai6::SESSION_COMMAND_PREFIX`) is written as the user turn `/compact [FOCUS]` or `/clear`, in the
process that holds the conversation; FOCUS has its whitespace collapsed to one line. A malformed form is
refused with `GUATIAO_ERR_BAD_VALUE` and nothing is written. Measured on Claude Code 2.1.326 with
stream-json input against a loopback stand-in (no model reached):

- `/compact` ends with `system/status` `compacting`, `system/status` with `compact_result` `success`,
  `system/compact_boundary` whose `compact_metadata` has `trigger`, `pre_tokens` and `post_tokens`
  (23879 to 2830 in the probe), and a `result` (`num_turns` 0). The boundary is the `compacted` event
  with `SessionChange` tokens; Claude Code's own autocompaction is the same line with trigger `auto`.
- A compaction that cannot run (`Not enough messages to compact.`, or the summary request refused) is a
  `system/status` with `compact_result` `failed` and `compact_error`, then a `result` that is still a
  success: it is the `compact_failed` event, the only sign the conversation is unchanged.
- `/clear` writes `conversation_reset` (`trigger` `clear`, `new_conversation_id`, which is NOT the
  session id), then a `system/init` with a NEW `session_id`, then a `result`. The process id is the same.
  The event is `cleared`, and `session_id()` answers the new id once its `init` is read; the Station
  records that id for a later resume. A RESUMED Run clears too: the handler's own check of the session a
  resume must report stops holding that id once a clear the Station asked for has been answered by its
  `conversation_reset`, and `coqui-acp-claude`'s session does the same; a different id with no clear asked
  for is still the wrong Run. A real resumed `/clear` was not run (stand-in lines only).
- Not run: either command against a real login (it would spend quota).

## What a Run can start with

`ClaudeHandler::start_options(environment)` answers `models` from the request below (each model with the
efforts it takes: `supportedEffortLevels`, or the command line's `low`, `medium`, `high`, `xhigh`, `max` for a
model that says only `supportsEffort`), `efforts` and `modes` as `Known` (the five efforts `--effort` takes and
`coqui_acp_harness::mode::Mode::ALL`, which `coqui-acp-claude` maps to Claude Code's permission modes), and
`config` and `sessions` as `NotSupported`: a Claude Code Run starts with a model and an effort and nothing else,
and the CLI has no command that lists its sessions. A Claude Code that cannot be asked leaves `models` `Unknown`
and the rest as declared.

## Listing models

`ClaudeHandler::start_options(environment)` starts `claude -p --input-format stream-json --output-format
stream-json --verbose` with exactly that environment, writes an `initialize` control request and reads
the `control_response`: `response.response.models[]` holds `value` (the id a roster names, such as
`opus` or `default`), `displayName`, `description` and `resolvedModel`. No model turn and no network
are involved. Measured with Claude Code 2.1.316 on Windows with an empty `CLAUDE_CONFIG_DIR`, a dummy
`ANTHROPIC_API_KEY` and a closed loopback `ANTHROPIC_BASE_URL`: it listed `default`, `opus`, `fable`
and the others the build knows. So the list follows the kind of login the environment gives (an
API key, a subscription, a gateway) and is not a check of the account's standing, and a gateway's own
model names (`gemini-free`) are not in it. The answer's `account` is never read. `models_wait_ms`
(30000) bounds the wait; a Claude Code that does not answer, or answers without `models`, has `models`
`Unknown` with the reason. `cargo test -p ai6-agent-claude -- --ignored live_` with
`AI6_TEST_LIVE_HARNESSES=1` runs it against the installed program.

## A login kept in the Registry

A `harness-login` pool account with `files = [".claude/.credentials.json"]`. Measured on 2.1.318 with a
fake login and a loopback stand-in, never a real one:

- The file is `$CLAUDE_CONFIG_DIR/.credentials.json`, else `$HOME/.claude/`. macOS's Keychain holds it
  unless that refuses. An account's Run gets `HOME`; `CLAUDE_CONFIG_DIR` is stripped.
- `claude auth status` renews with no model turn, only within 5 minutes of `expiresAt` (fixed in the
  program, no setting), and writes the rotated refresh token. Further from its end it does nothing, so
  `renew_every` must be under 5 minutes for a round to catch it, and that is the same window a Run's
  harness refreshes in: a round cannot get ahead of one.
- A refused refresh (`invalid_grant`) blanks `accessToken` and `refreshToken` and sets `expiresAt` to 0.
- A running harness reloads when the file's mtime moves and recovers from disk on a 401 (program text).
- Unmeasured: whether the provider rotates the refresh token (the owner reports it does), and whether an
  old access token stays good after a renewal. Keep `max_concurrent = 1`.
- The renewal round does not use a `renew_command` for this login: the Station asks `coqui-acp-claude`'s account
  provider, which runs `claude auth status` only inside that window and refuses a login that is blank or gone, and the
  load refuses a `renew_command` or `renew_env` on an account whose `files` name `.claude/.credentials.json`.

## Gotchas

The Claude executable must be available to the terminal environment. The gate is best
effort: a command that builds its arguments at run time, or a step taken through a tool
other than the shell, is not seen; leased credentials are the guarantee. Tests use protocol
fixtures and a process-backed fake CLI; no real Claude account is required.
