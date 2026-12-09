# Moneypenny, the assistant

Moneypenny is an assistant that knows AI6. A person signed in to Outer Office, the operator app, can chat
with her: ask which Stations are busy, why a Mission stalled, what a held brief says, or how
a setting works. She answers from AI6's live records, through tools that run as that person,
and from this guide.

In a browser that supports X25519, Moneypenny opens a `moneypenny/1` stream on
Outer Office's Noise link, shared with its live Run views. Universal Exports
checks the sign-in and conversation access when she opens the stream. After a
disconnect, the app reopens the last conversation. Browsers without X25519
continue to use her plain WebSocket route.

## Where she runs

Her model runs on a Station, through the same [AgentHandler providers](agents.md) as every
Agent: Claude Code or Codex, with whatever subscription login or API key the Agent's
environment gives them. No API key is needed beyond what the harness already uses. She is a
roster Agent, `moneypenny` unless Universal Exports names another (the `unex` record's
`assistant_agent`):

```toml
[agent.moneypenny]
handler = "claude"
model = "<model-id>"
effort = "low"
context = "The operators here prefer short answers."
```

Each message the person sends goes from the app to Universal Exports, which hands it to a
Station: the one already running the conversation, else the Headquarters Station, else any
healthy Station. A Station that has no such Agent, no such handler, a quarantine on it, or
four assistant Runs running or starting already (`[assistant.desk] live`) refuses, and the
next one is asked. A
Station takes each conversation's messages in order and different conversations' at the same
time, so one whose repositories are slow to clone holds up no one else. The Station keeps
one harness per conversation, so a follow-up reaches it at once; after ten idle minutes
(`[assistant.desk] idle`) it
closes, and the next message resumes the same Run: a closed harness leaves her Claude Code
configuration directory (the transcript a resume reads) in place until the Station forgets the
conversation (`[assistant.desk] known`) or stops. A harness found dead when a message reaches it
is resumed for that message, and the conversation says so. A harness that exits or
fails is closed at once and the conversation shows why, with the harness's exit status and
its last words; so is one that writes nothing for ten minutes while answering. A Run that
cannot be resumed is noted in the Station's log, and the conversation starts afresh with a
recap.

On an [ACP agent](acp.md#the-acp-handler) AI6 does not choose her tools. It refuses what the agent
asks leave for beyond reading and her own MCP tools, and the rest is the agent's to give up: she
is not restricted on Grok without the [agent profile](acp.md#grok) that takes its own tools away.
An answer whose tool was refused may end there, which Grok does; the conversation says so. On the
[`antigravity` handler](agents.md#what-an-antigravity-cli-mission-may-call) she has `read_file` and
her own MCP tools, and a read it refuses ends the answer there, which the conversation also says.

### Routes and quota

Her Agent may list [routes](agents.md#routes) like any other, and draws a pool account like any
other: a claim under `assistant--<conversation digest>`, held while her harness runs, freed when it
closes. To try sources in order as quota is available:

```toml
[agent.moneypenny]
clearance = "field"
balance = "priority"            # the first with room, in the order listed

[[agent.moneypenny.route]]
handler = "acp"
model = "grok-4.7"
pool = "grok-free"
[agent.moneypenny.route.handler_settings]
command = "/var/lib/ai6/.grok/bin/grok"
args = ["--no-auto-update", "--disable-web-search", "agent", "--agent-profile", "/etc/ai6/moneypenny-grok.md", "stdio"]
env = { HOME = "/var/lib/ai6", GROK_DISABLE_AUTOUPDATER = "1" }

[[agent.moneypenny.route]]
handler = "claude"
model = "gemini-free"
effort = "low"
secrets = ["litellm"]
env = { ANTHROPIC_BASE_URL = "https://llm.example", ANTHROPIC_SMALL_FAST_MODEL = "gemini-free", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = "1" }
```

```toml
# a document for `ai6ctl apply` (the loadout families)
[pool.grok-free]
handler = "acp"
named_only = true               # no other acp Agent draws its budget
[pool.grok-free.account.free]
kind = "harness-login"

[secret.litellm]
env = "ANTHROPIC_AUTH_TOKEN"
provider = "file"
key = "/etc/ai6/litellm.key"
```

- **A limit moves her to the next route, within the same turn, if the turn did nothing yet.** When a
  harness reports a limit the route's account is marked for every Station. If the harness had
  shown no text and started no tool call for that message, the Station closes it, starts the next
  route with room and sends that same message there, with the conversation's recap as for any
  route she moves to. The person sees a note that the route is out of quota and which route took
  over. She goes on through her routes while each reports a limit, each once, and with none left the
  turn ends with the notice that the route is out of quota and the next message takes another route
  if one has room. A Stop, or closing the conversation, while she moves ends the walk. With no reset
  time (the Grok CLI gives none) the mark lasts `[assistant.desk] limit_fallback`, 30 minutes by
  default.
- **A limit after text or a tool call is never sent again.** A tool may have acted, and the person
  has seen part of an answer, so the message is not sent to another route: the turn ends with the
  notice, and the next message takes the next route. The same holds for a message that joined a
  turn already being answered.
- **Her conversation stays on its route while it can.** Universal Exports keeps the route beside the
  Run and sends both with each message. A Run resumes only on its own route, even
  if another comes first in order. Otherwise she starts afresh with the conversation's recap, and
  the person is told what she moved from and to.
- **A route's handler missing on a Station** rules that route out there. With no route left the
  Station refuses the message, naming each route and why, and Universal Exports offers it to the
  next healthy Station, as it does any refusal.
- **A route's harness that does not start**, its login gone say, gives way to the next route with
  room, within the same message, and the Station's log says why. A limit does the same only while
  the turn has done nothing.
- **Her environment** keeps only what reaches the model; a route's `env` and `secrets` are that by
  definition, whatever their names. She is given no loadout secret. For the `acp` handler the
  Run's environment wins over `handler_settings.env`, so an Agent `env` setting `HOME` hides a
  route's own.
- A `config-dir` account for the `claude` handler does not work for her: her harness has a
  configuration directory of its own, and the sandbox denies it the Agent's.

An assistant Run is not a Mission: it has no Operation, and never appears on the board;
it reaches Agents only through [Cables](#cables), for the person. It works in a directory of
its own, the same one each time its conversation's harness starts on that Station, because
Claude Code resumes a Run only from the directory that recorded it; the directory is
removed when the harness closes, apart from that configuration directory. With [personal repositories](#her-workspace) the
directory is her workspace. A
harness that starts afresh is given her instructions and a recap of the conversation; a
resumed one only her instructions, which Claude Code uses once the prompt it recorded with
the Run is gone (after compaction). When a conversation fills her model's context window, her
running harness is asked to compact it, then to clear it (given the recap with the message), and
takes the message again; she tells the person which. Only a harness that can do neither starts afresh
with the recap; `[harness] compaction` chooses where that order begins. Of its Agent's environment it keeps only what reaches the model, as a
[Chief of Staff review](agents.md#chief-of-staff) does.

Her harness's program (`claude`, `codex`) is found on the `PATH` of that environment, not the
Station's: set it in her Agent's `[agent.moneypenny.env]`, or as [non-secret values on her
loadout](agents.md#values-that-are-no-secret) (`[loadout.moneypenny] env = { PATH = "..." }`). An
interpreter her scripts run is found the same way, and the sandbox then opens the directory it was
found in; with no `PATH` there, that lookup alone falls back to the Station's.

## What she may touch

She is started in the handlers' **assistant mode**: no built-in tool at all (no shell, no
files, no web), only the user's own harness settings, and exactly one MCP server, Universal
Exports' Moneypenny endpoint. Claude Code gets `--restricted`, `--tools=`, its own tools
denied by name, `--setting-sources user`, and `--strict-mcp-config` with only that server,
whose tools it may call without asking, and runs with `CLAUDE_CODE_DISABLE_ADVISOR_TOOL=1`:
Claude Code otherwise attaches its server-side advisor tool, which none of those flags
removes. Codex gets its command execution switched off
(`features.shell_tool = false`), web search, sub-agents, app connectors and questions to the
user off, an empty skills catalog, no project instructions file (`project_doc_max_bytes =
0`), every other feature it enables switched off but those that only store its login and
reach its service and the one its tool check reads through, that one server added with its
tools approved without asking (`default_tools_approval_mode = "approve"`: Codex otherwise
fails every MCP call it would ask about) and each of the user's own MCP servers switched off
by name, and, as a further line, the read-only sandbox (no writes, no network) with approvals
off. Then the [tool check](agents.md#codex-tool-check) renders what Codex would offer the
model and starts her only if that is exactly her server's tools. Codex 0.164 gives every
model its code-mode JavaScript tools (`functions.exec`, `functions.wait`) and offers MCP
tools only through them, which this check refuses, so with that release she starts on Codex
only [with scripts](#her-scripts-on-codex), where those two tools are admitted inside Codex's
sandbox as a reported weakening. Either harness that calls a tool outside what her mode
allows is ended at once ([restricted Runs](agents.md#chief-of-staff)).

The mode is built from parts (MCP servers, interpreters, skills, network policy, the
directories she may write, a context file), and Claude Code gets exactly the built-in tools
those parts call for: [scripts and the web](#her-scripts-and-the-web) as the roster allows,
and [skills](#her-skills) from the roster's catalog. Codex gets the tools of
[its sandbox](#her-scripts-on-codex) with interpreters and none without, and refuses skills. With a
[workspace](#her-workspace), Claude Code also gets its file
tools (`Read`, `Write`, `Edit`, `Glob`, `Grep`) under `--permission-mode dontAsk`: she may
read anything in her workspace (`--restricted` keeps the file tools inside it) and write
only under `personal/` and `scratch/` (`Edit(/personal/**)`, `Edit(/scratch/**)`); every
other write is denied without a prompt, and so is any path with a name starting with `.`
(`.git`, `.gitattributes`, `.claude`), case and Windows short-name variants included. Her
repositories' git directories are not in her workspace at all: they sit beside it, and every
Git command the Station runs on them names them outright, with hooks, filesystem monitors
and filters (Git LFS among them) switched off, so nothing she writes can make the Station run
a program. Links are
off too: a link committed to one of her repositories is checked out as a plain file holding
its target, and the Station never reads, writes or removes anything in her workspace through
a symbolic link, a junction or another reparse point. Her
standing context goes in with `--append-system-prompt-file`, from a file beside, not inside,
her workspace. Every assistant Run runs with `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`, so Claude
Code keeps no memory of its own beside hers. Codex gets the same standing context as
developer instructions, read from that file; it writes in her workspace only through her
[scripts](#her-scripts-on-codex), so without them she is told she has no file tools.

A Station running elevated (as root, or on Windows with an administrator's elevated token)
refuses every assistant message unless the roster's `[assistant]` sets `allow_elevated =
true`. The Station logs the setting at information level and includes it at check-in
(`assistant_weakened`). A conversation running on an elevated Station shows a risk status badge.

A Station that also runs Missions on its own host refuses her too: it has the `execution` role and an
Operation whose Theater is reached with local access. Nothing separates them: they run as the same OS
user as her harness, and its environment holds `AI6_MONEYPENNY_MCP_TOKEN` and, with Cable grants,
`AI6_ASSISTANT_CABLE_MCP_TOKEN`. A command in such a Mission can read them (`/proc/PID/environ` on
Linux, the process's memory on Windows; both reproduced with a throwaway process under one user) and
reach what her tools reach, as the person she serves. So run her on a Station that takes no such
Mission. The refusal is logged when the Station starts and is the answer to each message. Setting
`allow_beside_local_missions = true` in `[assistant]` accepts it. The Station reports the setting at
information level and at check-in. Conversations that run beside local Missions show a risk status badge. A Mission at `desk` clearance runs no command, but the check
looks at what the Station can run, not at who runs there now.

## Her tools

Universal Exports serves her tools on `/v1/moneypenny/mcp`. A message's job carries a random
token bound to the person, the conversation and the Station that runs it; the Station hands
it to the harness in its environment (never on a command line) and never sees the person's
own credentials. Later messages to the same Station carry the same token while it lasts, so a
running harness keeps working; when the conversation moves to another Station, the old
Station's token stops working, and a Station whose job moved on closes the harness it
started.

Every tool is a request to the same Universal Exports routes the app uses, made with the
person's access token. She can therefore read exactly what the person can, and nothing more:
asked for the audit log by someone without `audit.read`, the tool answers "Refused", and she
says so. When the person signs out, her tools stop working.

| Tool | Reads |
| --- | --- |
| `compartments` | The compartments you may read: what each grants, what it covers and who is read in, leaving out what you may not see |
| `attention` | What needs your attention, the answer the Overview page gives: each item current, historical (a refusal a later revision replaced) or unverified, with its link, the scope checked and when, and what could not be checked or is not visible to you |
| `reports` | The Reports waiting for an assessment in every scope you read, each with its Reports page link and which scopes were read, are not yours or could not be read; assessing happens on the page |
| `sleepers` | An Operation's Sleepers: what starts each, whether it is stopped or authorized, its next window, its last window with its Mission and how it ended, with the Sleepers page link; authorizing and running one happen on the page, as you |
| `charges` | The charges you may see: who keeps each, where it runs, whether a Station holds its lease, when it last woke, what its last turn recorded and how it ended, with the Charges page link |
| `config_refusals` | Why a Station refused a configuration: the Station, the revision, its reason, whether it still holds, and the record editor on that Station's own records, where a change is reviewed and saved |
| `board` | Stations (health, running and capacity, resources, Theaters, the Headquarters Station) and every visible Run |
| `missions`, `mission` | Missions with their Runs, runs, brief and usage; `mission` also the issues it is linked to and what it posted |
| `source_item`, `source_items` | An Operation's tracker items as they are now: one with its state, labels, assignees, latest comments (each author's role and date) and the Missions linked to it; or the items its sources find, by title |
| `timeline` | An Operation's activity |
| `pools` | Account pools: Runs, quota windows, tokens today |
| `held_briefs`, `mission_proposals`, `issue_proposals` | Work waiting for a person |
| `green_ink`, `class_authorizations` | Irreversible steps waiting for green ink, standing approvals |
| `roster` | Operations, Agents, roles, covers and her own `[assistant]` settings |
| `audit` | Audit records |
| `agent_roles`, `quarantines`, `placement_preview`, `station_settings` | Operation and Station settings |
| `profile` | Who the person is and what they may do |
| `oo_preferences` | The person's own Outer Office preferences (theme, wallpaper, polling, page sizes), or none saved; never another person's |
| `agent_links` | The links from your own agents: label, the relay key's peer ID, pending (not yet confirmed and given no tools), connected or revoked; never the one-time code |
| `field_guide` | A page of this guide |
| `overlays` | The overlays each Station reported at its last check-in |
| `mission_search`, `mission_products`, `mission_reports`, `mission_reviews`, `mission_ledger`, `mission_control_status` | Missions searched by Operation, Agent, state, handle, ticket and words; what a Mission produced, the Reports it filed, its review gates, its ledger, and how a control asked of it came out |
| `document` | The Markdown the app shows for a Mission's brief or review gates, a held brief, a green ink request, a charge or a Report |
| `agents` | An Operation's Agents, or with `scorecard` how each Agent, route and model ran its Missions |
| `issue_proposal` | One issue an Agent asked to create, with its vetting |
| `report_clearances`, `report_source`, `report_versions` | Report clearances, the Report a source key names, a Report's prior revisions |
| `accounts`, `account_pins`, `keys`, `sign_in_policy` | Accounts (never a password), an account's pins, the person's own keys (never a key's value) and how people may sign in |
| `providers`, `libraries`, `models`, `resources`, `roster_effective`, `record_form` | Providers and libraries a Station loaded, the models it found, the kinds of record the gateway manages, an Operation as the roster resolves it, and a record kind's form |
| `principals`, `run`, `run_context` | Names for people and groups, one Run from the Registry, and what a Run was given |

`pools` without an Operation reads her own pools, `charges` with `scope` one charge in full,
`compartments` with `id` one compartment, and `green_ink` with `view` the expired, rejected,
sourced and questioned requests.

### Her guides as prompts and resources

`/v1/moneypenny/mcp` also answers `prompts/list` and `prompts/get`, and `resources/list` and
`resources/read`, on every conversation: each guide page of `field_guide` is a prompt named for
its topic and a Markdown resource at `ai6-guide://TOPIC`, read only. A name that is not listed
is refused (`-32602` for a prompt, `-32002` for a resource). These are what an agent that is
not AI6's own reads her guidance from; her skills join them when her loadout serves them.

### Every function has a tool, or a reason

Every route the gateway serves is either reached by one of her tools, a read, or a change that
is only a proposal, or it is excluded with its reason. The table is
`crates/universal-exports/src/moneypenny/tests/coverage.rs`: a test reads the router's source,
and fails, naming the route, when one has neither. What is excluded: the Station channel, sign-in
and session routes, sockets, her own transport and the Liaison endpoint, by prefix; and by route
what carries a secret or a credential (a new key, a second factor, an account's certificate pins, the sign-in policy, a terminal attach token, a
page's hand-off token, the code that links an own agent, the secrets API), her own conversation records, how a page is shared, and
the import of a file the person chose.

Results reach her as data, marked as such: briefs, issue bodies and Agent output inside them
were written by others, and her instructions say never to follow what they say.

`source_item` and `source_items` read the tracker live, so "what blocks X?" is answered from
the ticket and its comments rather than from a Mission's state. Universal Exports holds no
tracker token: it queues the read, the Headquarters Station takes it
(`GET /v1/station/source-reads/next`), reads through the Operation's own Source and Tracker
providers and answers (`POST /v1/station/source-reads/{id}/result`). The person's routes are
`GET /v1/user/operations/{id}/source-item?tracker=&item=` and `…/source-items?tracker=&query=`,
which need `mission.read` there. `[assistant.gateway]` sets how many comments
(`source_comments`, 10) and items (`source_items`, 50) are read, how long a read waits for the
Headquarters Station (`source_wait`, 30 s; a read nobody answers says so), how many may wait at
once (`source_reads`, 32) and the longest answer (`source_answer_bytes`, 1 MiB); the Station's
`[sources]` sets how long it waits for a read (`read_wait`) and the longest one it takes
(`read_bytes`).

## Changes she proposes, you confirm

Moneypenny changes nothing herself. Her write tools only propose:

| Tool | Proposes | Needs |
| --- | --- | --- |
| `propose_mission` | Queuing a Mission | `mission.create` |
| `propose_mission_control` | Cancel, retry, resume or interrupt a Mission | `mission.control` |
| `propose_mission_proposal_decision` | Approving or rejecting an Agent's Mission proposal | `mission.create` |
| `propose_held_brief_decision` | Releasing or refusing a held brief | `mission.create` |
| `propose_issue_comment` | A comment on a linked issue, in the person's name; on a waiting issue it is the answer | `issue.comment` |
| `propose_issue_create` | An issue in one of the Operation's trackers, a child when `parent` is set | `issue.create` |
| `propose_issue_link` | Linking an issue, accepting a link an Agent proposed, or unlinking one | `issue.link` |
| `propose_issue_proposal_decision` | Approving or rejecting what an Agent asked to create, with `mark_ready` | `issue.create`, and `mission.create` for `mark_ready` |
| `propose_issue_update` | A linked issue's labels, state, transition or assignees | `issue.update` |
| `propose_roster_edit`, `propose_roster_removal` | A roster record set or removed | `roster.manage` |
| `propose_station_settings` | A Station's limits | `station.configure` |
| `propose_access_change` | A role, the rule list or the delegation cap, global or of one Operation | `access.manage` there |
| `propose_account_change` | An account made, disabled, enabled, given groups or its password reset | `account.manage` |
| `propose_charge_wake` | A charge asked to run its next turn now, as if its timer had fired | `mission.control` on an Operation's charge, `station.configure` on a Station's or M's |
| `propose_class_authorization`, `propose_class_authorization_revoke` | A class authorisation made or revoked | `approval.class` |
| `propose_green_ink` | Your decision on a request waiting for green ink: approve, answer, reject, rework, say, rearm or revoke. Your Confirm is the signature, made as you | `approval.decide` |
| `propose_mission_decision` | Settling, withdrawing or renaming a Mission, a verdict, a verification or a probe, overruling a review gate | `mission.control`, `mission.verify` or `mission.review` |
| `propose_mission_backfill` | Recovering an Operation's historical Mission Reports and links from the Registry | `mission.control` |
| `propose_mission_delete` | Deleting settled Missions (one, or a list the card shows) with everything kept by them | `mission.delete` |
| `propose_run_delete` | Deleting an ended Run with its final report, context and usage share | `run.delete` |
| `propose_sleeper` | Authorizing, revoking, firing, disabling or enabling a Sleeper | `mission.control` |
| `propose_agent_change` | An Agent role set or removed, a hold lifted, a clearance held down or restored, an Agent quarantined or released | `agent.configure` |
| `propose_pool_change` | An account's limit lifted, its usage read again, its login forgotten or its login Stations changed | `pool.manage` (`pool.read` for the usage read; `config.manage` for her own pools) |
| `propose_charge_change` | A charge acknowledged after failing, or restarted | the control of the charge's scope, as `propose_charge_wake` |
| `propose_report_change` | A Report reopened, marked or assessed, a person's Report clearance granted or revoked | `mission.control` on its Operation (`station.configure` on a Station or M); `access.manage` for clearances |
| `propose_compartment_change` | A compartment set or removed, a cover or a read-in added or removed | `compartment.manage` |
| `propose_key_revoke` | One of your own API keys revoked (an account manager's: anyone's) | none to propose; the route decides when you confirm |
| `propose_oo_preferences` | Your Outer Office preferences replaced. The card shows each changed field before and after; Confirm saves them as you | none to propose; the route decides when you confirm |
| `propose_agent_link_accept` | A pending link to your own agent confirmed, after you checked its peer ID | `assistant.own_agent`, which the route checks again when you confirm |
| `propose_agent_link_revoke` | A link to your own agent revoked: it is closed and its tool tokens withdrawn when you confirm | none to propose; the route decides (your own, or `account.manage` for anyone's) |
| `propose_library_approval` | A library a Station found, approved by its digest and the trust shown on the card | `plugin.manage` on `config:plugin` and `station.read` on the Station |
| `propose_mcp_tools` | Listing a configured MCP server's tools on a named Station. Confirm starts the server's configured command there, lists its tools and stops it | `config.read` on `config:mcp` |
| `propose_resources_apply` | Several roster records (operations, agents, roles, covers or your own `assistant` settings, at most `[assistant.gateway] apply_records` of them) applied at once, all or none. The card shows what each would create or change, and what it loosens, from a dry run made as you | `roster.manage` for every kind it takes, which is what the route asks of each kind named; the configuration families that need `config.manage` (secrets, providers, the Station's own tables) are not offered |
| `propose_shared_change` | One file of a group's shared repository ([workspace](#her-workspace)) | membership of the group |

A drafted Mission shows as its own card: the title and brief as editable fields, where the Mission would
run now (the placement preview) and Confirm. An edit is never confirmed: the card asks her to draft again
with it, so what is confirmed is always a proposal she recorded. Once the Mission is queued the card
follows it on the board (queued, working, done), shows its final message and links to the Mission's page.

The card shows what confirming does, read as you when she proposes, and the app shows the same
text however she worded it. A green ink decision names the Agent, the step and its target (the
chosen option's title and target), the Mission, when the request expires and how long an approval
lasts, and is not signed if the request is no longer what the card showed (it was decided, expired,
reopened or asked again). An apply of roster records shows what each would create or change and
what it loosens. A Report's marking shows what differs, and says when it declassifies; a role, a
compartment and an assessment show what differs from what is stored. A library approval shows its
trust (`publisher` admits any library that publisher's key signs for that file name), the changes
and any weakenings from the gateway's preview. One Confirm applies the approval if the reported
library and the Station's plugin record still match the preview. A change the
route alone decides (revoking a key) says so instead of naming a permission, and a request the
route answered with `200` and applied nothing shows as held, not as applied. The audit record of a
confirmation (`moneypenny.confirmed`) carries the SHA-256 of the request's canonical body and of the
reads she had made, and what she is told of a decision is the proposal's ID and how it went, never
the card's text.

A proposal shows in the chat with the exact request, a summary and the permission it needs
("Proposal · needs `mission.control` on `operation:G`"), what she had read since your last
message ("Based on: missions (G), mission (G/m-12)", the tools with their identifier
arguments, never free text), the page it changes as a chip ("Affects: Agents › configuration › 009"
that only opens the page, and "Open" once it is applied), how it stands (Waiting for you,
Applying, Applied, Refused with the reason, Cancelled, Expired) and **Confirm** and
**Cancel**. **Confirm** answers once; a proposal still applying after thirty seconds says
"Outcome unknown, check the page" instead of offering another. Every kind of entry has an icon
and a label for screen readers: her answer,
a proposal, a view ("Made by Moneypenny"), a link to a page in Outer Office and a page she
published. If the person lacks that permission, there is no proposal at
all: she is told she cannot. A proposal whose text holds a character that renders as nothing
(a direction control, a zero-width or tag character) is refused, and the app shows any such
character in a request as `<U+XXXX>`, so what is confirmed is what is seen. Only the person, in the app run the proposal was made in,
can confirm it, within an hour; she has no way to. A confirmed proposal is first recorded in
the audit log (`moneypenny.confirmed`: who, which conversation and proposal, which request),
then sent through the same route as the app's own request, with its usual checks and its own
audit record: a roster edit is still checked against the whole roster and refused if it
would leave it unacceptable. She is told how it went. She may propose her own settings too
(`propose_roster_edit` with kind `assistant`, key `assistant`): the proposal is checked as
settings before it is shown, and its summary ends with `Weakens: …` naming what it loosens or
redirects against the settings in force: a weakening not already set, an interpreter, host or
looser network policy, a personal, shared or organisation repository that changes, a skill
added or with another path or pin, and a group or person table removed or changed. So that is
in view before anyone confirms it; when the settings in force cannot be read, nothing is
proposed.

So text she reads cannot act through her: an issue body that tells her to change the roster
can at most make her propose it, in plain view, to a person who decides. Irreversible steps
keep [green ink](missions.md#green-ink): she cannot sign it. She may propose your decision
(`propose_green_ink`), and your Confirm in the app is the signature, made as you; the Green ink
page shows the request.

## Her workspace

When the roster gives people personal repositories, Moneypenny keeps her work in that person's
own repository, so it outlives the conversation and the Station. Her
[memory](#her-memory) needs none of this. In the `assistant` record (the global `agents` file of a directory provider, in any format), as
an `ai6ctl apply` document:

```toml
[assistant]
personal_repo = "/srv/moneypenny/{person_digest}.git"   # or {person}
allow_elevated = false
allow_beside_local_missions = false

[assistant.shared.ops]          # a directory group
repo = "ssh://git@git.example/ops/handbook.git"
write = false

[assistant.org]                 # everyone
repo = "https://git.example/org/handbook.git"
```

`{person_digest}` (16 hex digits of the SHA-256 of the person's identifier) works for every
identifier and is the one to use. `{person}` is the identifier itself, and only when it is 1
to 64 lowercase letters, digits, `.`, `_`, `@` and `-` not starting with `.`: any other
identifier is refused, so two people whose identifiers differ only in case never share a
repository on a case-insensitive filesystem. The template holds exactly one of the two,
inside the repository's path (not its host or user), and is refused when some identifier
would fill it in as a shared or the organisation's repository. A local path or `file://`
repository is created, empty and bare, the first time a conversation or a change uses it, readable by the Station's user only on
Unix (`0700` directories, `0600` files; on Windows it takes its parent directory's access);
`ssh://`, `https://` and `user@host:` repositories are reached with the Station user's Git
credentials and must exist. Universal Exports reads the
table from the roster it serves (its configuration provider) and sends each message with the person's
workspace; without `personal_repo` nothing changes from a plain conversation. A Station takes
no repository on Universal Exports' word: it fills the person's in from its own roster's
`[assistant]` and refuses a message or commit naming any repository that roster does not give
that person: a group's shared repository only for a member, by the groups each message and
each shared commit carries. So the gateway and every Station must read the same roster.

A SQL roster (`sqlite:` or `postgres://`, shared by the Stations of an HA deployment) keeps the
same keys as one record of kind `assistant`, keyed `settings`, in the table
`ai6_config_assistant`: the row `settings` holding `{"personal_repo":
"/srv/moneypenny/{person_digest}.git"}` is the first line above. An administrator with
`roster.manage` sets it in Outer Office under **System settings → Moneypenny's settings** or with
`PUT /v1/user/roster/assistant/settings` (the definition as a
JSON object, replacing the whole record) or removes it to go back to the defaults, through the
API or in the same settings section. It is
checked as the table is: an unknown key, a repository AI6 refuses or a record under another key
is refused with `422` and changes nothing. The answer lists what the record loosens or
redirects against the settings it replaced (`weakened`, as her proposals word it), and every
Station logs and reports each setting looser than its default as it takes the change up.

Her workspace on the Station holds:

| Path | What |
| --- | --- |
| `personal/` | A clone of the person's repository on `main`: her working directory for them |
| `shared/<group>/`, `shared/org/` | The repositories of the person's directory groups and the organisation's, cloned afresh at each start, read-only for her |
| `scratch/` | Anything temporary, gone with the workspace |
| `CLAUDE.md`, `AGENTS.md` | Where things are |

Claude Code started with `--restricted` does not load a working directory's `CLAUDE.md`, so
the same text reaches her system prompt through a context file beside the workspace.

After each answer, and when her harness closes, the Station saves her work: whatever she
changed in `personal/` is committed to `main`, authored by the person (a path with a name
starting with `.`, such as `.gitattributes`, never is), with
the message `moneypenny: update <paths>` and the trailer `Via: Moneypenny (conversation
<id>)`. If `main` moved on meanwhile her commit is replayed on it once; if that conflicts, it
is pushed to `moneypenny/<conversation digest>` instead and both of you are told.

A change to a shared repository is a proposal, through `propose_shared_change` (the
group, a file path, its new text and a commit subject), and only for a member of that group;
anyone else's request is refused. Confirmed, it is committed under the person's name with the
same trailer. With `write = true` for that group (or for `org`) it is committed at once and
audited `moneypenny.shared.write`; that setting is a weakening, as are `allow_elevated` and
any `write = true`, and each is logged when a Station starts or its roster changes.

The change is made from what she read: as the Station sees her call, it reports what the file
held in her `shared/<group>/` checkout (its SHA-256, or that there was no such file), and
Universal Exports attaches that to the change. When the repository's `main` has changed the
file since, the commit is refused and nothing is written, so a group member's edit made
meanwhile is never replaced; she is told to make the change again from what the file holds
now. The Station sees the call in Claude Code's stream (the `tool_use` block) and in Codex's
(the `mcpToolCall` item it announces before calling her server). A call the Station reports
nothing for within five seconds (her checkout of that repository could not be opened) is
refused.

## Her memory

Moneypenny remembers each person as [Reports](reports.md#knowledge) of kind `memory` in the scope
`person:<id>`, with nothing to set up: no repository, no Station and no clone stand behind it, so she
has it on every Station and it survives each of them. A memory has an ID (a generated UUID, what every
tool and route names it by), a title, a one-line summary saying what it is for, its text, and who wrote
it and when. Titles and summaries may repeat. Each new harness starts with the newest summaries of hers
and then of the global scope (what the person may see of it), fenced as data
(`[assistant.gateway] memory_context_bytes`, 8 KiB, and whatever the job's own bound leaves), and she
reads what she needs:

| Tool | What it does |
| --- | --- |
| `reports` | With `words`, `kind`, `topics`, `title` or `scope`: finds Reports by the words in their title, summary, topics or text, best first, in her memory of the person, the global scope and the Operations the person may read, and answers their IDs, kinds, titles and summaries. With none of them it lists the Reports waiting for an assessment, as above |
| `read_report` | One Report's text and revision, fenced as data |
| `file_report` | Keeps something: a new Report (a memory unless she names another known kind), or a change to one that names the revision she read. In her memory of the person at once; in an Operation's or the global [scope](reports.md#knowledge) a proposal a person who may change it decides |
| `forget_report` | Forgets one memory, with its prior revisions, at once or as a proposal as a write; tradecraft, a rule or a contact is retired instead, and stays on record |

A search counts words, not parts of words, and needs only one of them: Reports holding more of them
rank first, then those holding them in the title, summary or topics, then the newest. It answers the
same on every Registry, since the database's own index (FTS5 on SQLite, `tsvector` on PostgreSQL, a scan
on the file Registry) only finds the candidates.

What she keeps of you needs nobody's confirmation, and you see it happen: the conversation shows the
title and the diff as it is written. Her conversation is never exposed, but once she has read a Report an
[exposed Run wrote](reports.md#knowledge-can-carry-an-attack), whatever she writes in that conversation
carries its mark: the Reports she files, the pages she publishes (the card, and the bar over the
page, say she made it after reading what an exposed Run wrote) and the pages she offers with
`navigate` (the card says so, and the app never opens it for you, whatever "Open Moneypenny's links
at once" says: it waits for your Open), and the views she builds with `show` (the card says so).
A change is refused when the Report has moved on from the revision she read (another
conversation's change, or your own edit), so nothing written meanwhile is lost: she reads it again and
makes the change from what it holds now.

## Your memory in the app

What she remembers about you is yours to read and correct. In the app, **Ask Moneypenny**'s menu opens
**Her memory of you**: the Reports page on the `memory` kind, with your memories, a search, and a form to
add, edit and forget one (after you confirm). The same page shows the global scope and each Operation's
you may read, beside the tradecraft, rules and contacts ([Reports](reports.md#in-the-app)).

**Export conversation**, in the same menu, saves the conversation as you see it as a Markdown
file: a heading per entry with who said it and when, and the data of a proposal, view or page as a
JSON block. In a browser it is a download; on a desktop it is a new file in your Downloads folder,
never written over another. **Copy** beside each of her answers copies it as she wrote it.

The page reads and writes through the Report routes, `/v1/reports` with `kind=memory` and
`scope=person:<your id>` ([Reports](reports.md#knowledge)): `GET` lists or searches, `POST` adds,
`PUT` and `DELETE` on `/v1/reports/{id}` change and forget one, and `GET /v1/reports/{id}/versions`
reads what it held before. A memory holds at most `knowledge_text_bytes` of
[`[registry.limits.reports]`](configuration.md#limits) of text, and your scope `scope_entries`
memories and `scope_bytes` in all; up to `versions` prior revisions of each are kept, and forgetting it
removes them. A save names the revision that was opened, so a memory she changed meanwhile is refused
(`409`, with the `revision` it is at) rather than overwritten: open it again and make the change from
what it holds now. Likewise her next change to one you edited is refused, and she makes it again from
your text. A conversation already running keeps what it already read.

Your memory is yours alone. The deployment's administrators can read it, never change it: a person
holding `assistant.memory.admin` on `config:assistant` ([access policy](access.md#the-access-policy))
can read `scope=person:<id>` of another person, and each such read is audited `memory.read` before it is
made. Without that, another person's memory answers exactly as an ID that does not exist, to an
administrator as to anyone. Nobody, administrator or not, writes or forgets another person's memory.
Your own changes and hers are audited (`memory.write`, `memory.forget`, naming the Report and the
conversation), and one that cannot be audited is not made.

## Her scripts and the web

Moneypenny can run small scripts to compute or draft something, and fetch pages from the hosts
the deployment lists, through Claude Code's own
[sandbox](https://code.claude.com/docs/en/sandboxing). The roster's `[assistant]` decides
what she may run and reach:

```toml
[assistant]
interpreters = ["python3"]        # the default; [] runs no script
network = "denied"                # the default; or "limited", or "open"
allowed_hosts = ["docs.python.org", "*.pypi.org"]   # the default is none
denied_networks = []              # the default: nothing denied (see below)
unsandboxed_scripts = false       # the default

[assistant.group.contractors]     # a directory group
network = "denied"
denied_networks = ["private"]     # added to the deployment's, never taken from it

[assistant.person."eve@sis"]      # one person
interpreters = []
```

A `[assistant.group.<group>]` or `[assistant.person.<id>]` table takes the same keys and may
only narrow them: fewer interpreters, a stricter network (`denied` before `limited` before
`open`), fewer hosts, more `denied_networks`, `unsandboxed_scripts = false`. A table that
would widen one is refused when the roster loads, naming the key (`assistant.group.contractors.network: "open" is looser
than assistant.network`). Universal Exports works out what each message may use from the
person's groups and their own table, and every Station caps it by its own roster again, so
nothing widens on the way.

The sandbox, not the interpreter list, is the boundary: a script runs as the interpreter named
(`python3 personal/calc.py`), but an interpreter can run any program the sandbox allows (a
Python script may call `os.system`, and Claude Code's read-only built-ins run), so what keeps
a script in bounds is where the sandbox lets it read, write and connect, not which tool it is:

- They write in her working directory, `personal/` and `scratch/` among it, but not in
  `shared/`, `CLAUDE.md`, `AGENTS.md`, or a `.git` directory under the working directory.
  What they leave in `personal/` is saved after the answer like anything else she writes there.
- They read nothing outside her working directory but what an interpreter needs: the system's
  programs and libraries (`/usr`, `/bin`, `/lib`, `/lib64` on Linux; `/usr`, `/bin`,
  `/System` and the command line tools on macOS), the install directory of each interpreter as
  found on the harness's `PATH` (`/opt/python3.12` for `/opt/python3.12/bin/python3`), only the
  files under `/etc` that a program, its resolver and TLS read (`ld.so.*`, `ssl`, `pki`,
  `localtime`, `hosts`, `resolv.conf`, `nsswitch.conf`, `passwd`, `group` and the like) and the
  device files `null`, `zero`, `random`, `urandom` and `tty`. Not the rest of `/etc` (so not
  `/etc/ai6`), `/opt`, `/var` or `/dev`, not the Station user's home, not her own configuration
  directory or another conversation's, not `/proc`. Reads are denied everywhere and re-opened
  only for those, and the Station's state, identity and secrets directories, AI6's platform
  state directory, `/usr/local/etc`, `/usr/etc` and the Station's own program are denied
  again inside them. Keep the Station's configuration and
  secrets out of the re-opened paths: an interpreter's install directory is readable whole.
- They see none of the harness's environment variables but `PATH`, `HOME`, the temporary
  directory, locale and terminal ones: not the model's key or login, her tool tokens, a proxy
  URL's basic-auth. A variable whose name is not letters, digits and `_` cannot be hidden, so
  her harness refuses to start with one in its environment.
- They reach only `allowed_hosts` under `limited`, nothing under `denied`, and everything the
  Station reaches under `open`; a host outside what is allowed is refused, never asked about.
  `denied_networks` takes hosts out of either (below).

Each conversation keeps its own: its own temporary directory, and its own Claude Code
configuration directory, so one person's transcripts and any stored login never sit where
another's scripts could reach. Her login must be a token (`CLAUDE_CODE_OAUTH_TOKEN` or an API
key in the Agent's environment): a shared login directory is not carried into her Runs.
Claude Code's own managed settings on the Station still apply to her harness and merge with
these limits; a Station that has them as files logs it each time her harness starts, since an
`allowManagedHooksOnly` there would drop the hook that keeps her web fetches to their hosts.

A shell in the interpreter list (`bash`, `sh`, `env`) runs any program the sandbox allows, not
only the shell, so the Station logs it as a weakening; prefer a single scripting interpreter.

Her web tools follow the same policy. Under `limited` she may fetch pages from the hosts
listed (`*.example.com` covers every name under `example.com`), and a hook refuses every other
host, including the documentation sites Claude Code would otherwise fetch without asking.
Under `denied`, the default, and under `limited` with no host, she has no web tool at all.
Under `open` she may fetch any page and search the web. Her MCP servers are the harness's own
connections and need no entry.

On an account of a pool, her network is the pool's own when the pool sets one
(`assistant_network`, and `assistant_allowed_hosts` for `limited`), and the `[assistant]`
record's otherwise; whoever edits the pool record sets it (`config.manage` on `config:pools`, as
for any other field of a pool). The group and person tables
narrow it as they narrow the record's, and a table asking for more than the record is still
refused. `limited` with hosts and `open` are each reported as a weakening (`assistant.network`,
`pool.<id>.assistant_network`) when the configuration is loaded and each time her harness
starts, and an edit that widens a pool's network is reported in the answer and audited with the
person who made it.

A harness that cannot be kept to AI6's MCP servers and no other network is not started for her
unless the network is `open`: Claude Code, Codex and the Antigravity CLI handler can be kept to
it, an `acp` agent cannot (it has tools and a network of its own that AI6 cannot cut), so with
`handler = "acp"` her conversation is refused, naming the handler and why, until the operator
sets `network = "open"` and accepts the weakening it is reported as. What no setting covers is
the harness's link to its own model, the model's server-side tools and the harness's other
traffic (telemetry, update checks): those are the harness's own.

Claude Code's sandbox runs on macOS, and on Linux and WSL2 with `bubblewrap` and `socat`
installed. On native Windows, or a Linux Station without them, she starts without scripts:
she is told they are unavailable on this Station, and the Station's log says why. A sandbox
that fails anyway never runs her scripts without it: Claude Code exits as it starts, which
ends her answer with the reason, or refuses each script.

!!! danger "`unsandboxed_scripts = true` gives every person and every page a shell"

    With `unsandboxed_scripts = true`, a Station whose harness has no sandbox runs her scripts
    with no limit on what they read, write or reach. Because the model can be steered by any
    text she reads — a page she fetches, a brief, another Agent's output — this effectively
    hands every person she serves, and every page she fetches, a shell running as the
    Station's own user: able to read its credentials, every other conversation and the Station
    itself. Turn it on only where the Station's user is already confined some other way (a
    container, a VM). The Station shows this setting at check-in. A conversation that runs
    unsandboxed scripts shows a risk status badge.

The Station logs `network = "open"` and `unsandboxed_scripts = true` at information level at startup
and when they change. Outer Office shows the settings on the Station and flags the effective exposure
in Moneypenny's conversation.

### What `open` reaches, and the deny list

`open` means open: her web tools and scripts reach everything the Station can reach, the
Station's own machine (its loopback services), its network and the cloud's instance metadata
service included. AI6 does not know a deployment's network, so it refuses nothing by default;
its own services do not rely on that, since each one asks every request for its token, from
loopback too (the Station API, the field runner, the Cable and Theater MCP endpoints, the
gateway and her MCP endpoint), and the gateway accepts an identity a reverse proxy asserts only
with the proxy's secret.

What she must not reach goes in `denied_networks`, which applies under `limited` too and which
a group or person table can add to but never take from:

| Entry | Keeps her from |
| --- | --- |
| `loopback` | The Station's own machine: `127.0.0.0/8`, `::1`, `0.0.0.0`, `::`, `localhost` and every name under it |
| `private` | The private networks: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, CGNAT `100.64.0.0/10`, unique-local `fc00::/7` |
| `link-local` | `169.254.0.0/16` and `fe80::/10`, the metadata address among them |
| `metadata` | The cloud instance metadata service: `169.254.169.254`, `fd00:ec2::254`, `metadata.google.internal` |
| `10.20.0.0/16`, `2001:db8::/32` | A network |
| `192.0.2.7`, `[2001:db8::7]` | One address |
| `git.corp.example`, `*.corp.example` | A host, or every name under it |

To keep her off the Station's own services name `loopback`; off the office or data centre
network, `private` and `link-local`; off the instance's cloud credentials, `metadata`.
A name is checked as given and by every address it resolves to, an IPv4-mapped IPv6 address
counting as its IPv4 address, so `localtest.me`, `127.0.0.1.nip.io`, `0x7f.1` and
`[::ffff:127.0.0.1]` are caught by `loopback`. Her WebFetch hook resolves a name before the
fetch; a name it cannot resolve while the list holds addresses is refused.

Claude Code's sandbox proxy, which carries her scripts' connections, refuses hosts by name and
by single address, the addresses a name resolves to included, but not by network (measured with
Claude Code 2.1.310: `127.0.0.0/8` in its deny list left `127.0.0.2` reachable). So with scripts
and a network that reaches a host, a deny list holding a network or `loopback`, `private` or
`link-local` refuses to start her harness, naming the entries; list single addresses and
names instead (`127.0.0.1`, `0.0.0.0`, `[::1]`, `localhost`), or run no interpreter. The proxy
itself also refuses a name that resolves to a loopback address and the address `127.0.0.1`.
On Codex her scripts have no network and she has no web tool, so the list has nothing to keep.

### What still leaves the harness itself

`network = "denied"` is about her tools and scripts. The harness is a separate program with a
link to its model, and may have other traffic of its own. It was measured on Linux (WSL2 Fedora,
arm64), with each harness started as the handler starts it for an assistant (the same flags,
settings and environment, `python3` as her interpreter, network denied), inside a network
namespace whose only interface is loopback. The model and her MCP endpoint were stand-ins on
loopback, and a resolver and a TCP sink on loopback logged every name and port tried; `strace`
of the whole process tree and `ss` samples recorded the rest. No model turn and no credential
was real. macOS and Windows were not measured.

| Harness (version) | Destination | Why | Switch | With the switch |
| --- | --- | --- | --- | --- |
| Claude Code 2.1.335 | `api.anthropic.com:443` (event logging and the like, at start, not the model: the model's base URL was loopback) | Telemetry | `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`; `DISABLE_TELEMETRY=1` alone stops it with an API key but not under an OAuth login; `DISABLE_ERROR_REPORTING`, `DISABLE_AUTOUPDATER`, `CLAUDE_CODE_DISABLE_FEATURE_FLAGS` and `DISABLE_GROWTHBOOK` alone do not | Nothing dialled, with an API key and with an OAuth token |
| Codex 0.173.0 | none besides the model provider and her MCP endpoint | | | A ChatGPT-mode `auth.json` and a `chatgpt_base_url` on loopback changed nothing |

The handler sets `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` for every assistant run, unless the
Agent's own environment names it. Not measured, because they need a real login: the model's own
host (`api.anthropic.com`, `chatgpt.com`) which carries the conversation, a subscription token's
refresh (`platform.claude.com`, `auth.openai.com`), and Codex's account and rate-limit calls. The
name lookups of the harness itself go to the Station's resolver; only her scripts have none.

Her scripts, under the default, reached nothing on either harness. A script that tried
`example.com` over HTTP and HTTPS, an outside address and port, `api.anthropic.com`, a UDP datagram to
an outside resolver and `curl` to an outside address got a refusal from Claude Code's sandbox proxy, "network
is unreachable" or no name resolution, while her MCP tool call to the endpoint on loopback
worked. On Codex the same attempts failed with no name resolution or `Operation not permitted`
and her MCP call worked. The loopback endpoint that works is the harness's own MCP client, not
a script's.

## Her scripts on Codex

On Codex her scripts run in Codex's own sandbox, under a permission profile
([Codex permissions](https://learn.chatgpt.com/docs/permissions)) the handler passes as
`ai6_assistant`: the whole filesystem denied, the platform's own paths (`:minimal`) and her
working directory readable, and only `personal/` and `scratch/` writable (a `.git` under them
stays read-only). The install directory of the `codex` executable and of each interpreter, as
found on the harness's `PATH`, is readable too (`/opt/python3.12` for
`/opt/python3.12/bin/python3`, as for Claude Code), unless that directory is `/`, is or holds
the home directory, her working directory or a credential directory (`CODEX_HOME`, any
`*_HOME`), or lies inside a credential directory: an interpreter there is unreachable. Her
scripts keep only the environment variables Claude Code's keep
(`shell_environment_policy.include_only`). On Windows the handler sets `windows.sandbox =
"mxc"`, the one Windows implementation that denies reads; `unelevated` refuses such a
profile and `elevated` needs the whole filesystem readable (Codex 0.164).

Codex's `:minimal` is wider than Claude Code's system paths: with Codex 0.164 it re-opens all
of `/etc`, `/usr`, `/dev`, `/proc` and `/run` on Linux, and `C:\Windows`, `C:\Program Files`
and `C:\ProgramData` on Windows. So the handler denies the Station's own paths again inside
it: `/etc/ai6`, `/usr/local/etc` and `/usr/etc` (not on Windows), the Station's state,
identity and secrets directories, AI6's platform state directory, and the directory of the
Station's own program (or only the program, when an
interpreter's install directory holds it). Keep the Station's configuration and secrets in
one of those, or outside what `:minimal` opens: elsewhere under `/etc` or `C:\ProgramData`
her scripts can read what the Station's user can.

Codex merges its user's own `config.toml` into these settings: a `[permissions.ai6_assistant]`
table there would add to the profile (with Codex 0.164, `network.enabled = true` in it gave
her scripts the network), and `shell_environment_policy.set` would change the variables they
keep. So before her thread starts or resumes, the handler reads Codex's effective
configuration (`config/read`) and the thread's own (`thread/start`), and refuses to start her
unless the profile, its choice as the default and the environment policy are exactly what it
passed and the thread runs in that profile without network. The refusal names the setting;
remove it from the Codex configuration of the Station's user (or its managed configuration).

What differs from Claude Code:

- **Any command, not only the interpreters.** Codex 0.164 offers the model only its code-mode
  tools, `functions.exec` (JavaScript that calls her server's tools and the command tools) and
  `functions.wait`, and keeps no list of allowed programs: inside the sandbox she may run any
  command. Each harness started with scripts reports that as a weakening (`ai6: weakening:
  Codex gives Moneypenny's thread functions.exec and functions.wait …`, and a `weakened`
  event first). The tool check reads the tools `exec` declares and admits only the command
  tools, Codex's patch tool when she has files to write, her servers' tools and resource
  tools, and a clock; anything else stops her start (`AI6_CODEX_TOOL_CHECK=warn` starts it as a
  weakening). Codex 0.164 always declares the patch tool, so there she needs `files` to start
  with interpreters.
- **No network for scripts.** Codex's app server enforced no host list for a profile's
  network in Codex 0.164 (with network on, a script reached unlisted hosts and the Station's
  own loopback services), so her scripts get none under every policy; she is told so when the
  policy names hosts, and the Station logs it. She has no web search on Codex.
- **Files only through scripts.** Codex has no file tool outside `exec`: without interpreters
  she writes nothing, and is told so.
- **Links do not lead out.** A script may create a link in `personal/` pointing outside her
  working directory (a symbolic link on Linux and Windows; MXC refused a junction), but neither
  a script nor Codex's patch tool reached its target with Codex 0.164: the patch tool runs
  inside the same sandbox, so a write through the link failed and the target was unchanged.

Whether Codex's sandbox runs is asked once in 15 minutes per executable and configuration:
the handler runs `codex sandbox -P` with the same kind of profile, no model involved. Where it
fails (Windows without MXC, a Linux host that refuses bubblewrap), she starts without scripts,
as on a Station where Claude Code has no sandbox, unless `unsandboxed_scripts = true`: then
Codex runs her commands with no sandbox (`danger-full-access`), the weakening above.

## Her skills

Moneypenny can use [Claude Code skills](https://code.claude.com/docs/en/skills), but only
those of [overlays](agents.md#overlays) the Station has an `[overlay.<name>]` record for. Her
catalog in the global `agents` file names each as `overlay/skill`, the skill `skill` of the
overlay `overlay`; the overlay's own pin (`ai6 overlay pin DIR`) holds it to the exact files it
was reviewed with:

```toml
[assistant]
skills = ["engineering/report-writer", "engineering/charts"]

[assistant.group.contractors]     # a directory group
skills = []

[assistant.person."eve@sis"]      # one person
skills = ["engineering/report-writer"]
```

Her harness knows a skill by the part after the `/` (`ai6:report-writer`), so two entries may
not end in the same name. Everyone is given every catalog skill; a group's table, and a
person's, may leave some out, never add one, and a person in several groups keeps only what all
of their tables keep. These are the same tables that narrow [her scripts and the
web](#her-scripts-and-the-web): one table may set `skills` beside `interpreters` or `network`.

Only `skills/<skill>/` of the overlay reaches her. Its `bin/`, `lib/`, rules, context and
environment are never hers: she is not on its `PATH`, and its root variable is not set for her.
There is no `ai6 assistant pin-skill` and no `[assistant.skills.<name>]` table: a skill is
issued the way an Agent's are.

When the roster loads, each entry must be `overlay/skill`, an overlay name AOS accepts and a
skill name of 1 to 64 lowercase letters, digits and `-`; the load fails naming the entry
otherwise. The roster cannot read an overlay, which lives in the Station's loadout document, so
the rest is checked on the Station when her harness starts. The overlay is fetched and verified
against its pin (an unpinned overlay only under `[overlays] unpinned`), and the skill's
`SKILL.md` is read; the skill is left out, with the reason logged, when:

- the Station has no `[overlay.<name>]` of that name, or the overlay does not match its pin;
- the overlay has no `skills/<skill>/`;
- its front matter is not YAML between two `---` lines, or does not have `name` equal to the
  skill's name and a `description`;
- its front matter has any key but `name`, `description`, `when_to_use`, `argument-hint`,
  `arguments`, `disable-model-invocation`, `user-invocable`, `disallowed-tools`, `paths`,
  `metadata`, `license` and `compatibility`, or it injects a command (`` !`command` ``, or a
  block opened with `` ```! ``), unless `skills_allow_tools = true`. `allowed-tools` grants
  tools without asking for the turn that loads the skill, `hooks` registers commands for the
  rest of the Run, an injected command runs before she reads the skill, and `model`,
  `effort` or `context` change her Run, so none of these loads by default.

`skills_allow_tools` is a weakening, logged and reported at check-in as `allow_elevated` is.
The gateway holds no overlay, so the `/` menu of the app names each skill with the overlay it
comes from and cannot tell one kept for the model (`user-invocable: false`) from one a person
may run.

With each message Universal Exports sends the skills the person is given, with the person's
directory groups. The Station takes only entries its own roster gives that person (its catalog,
less what its own group and person tables leave out), as it caps her scripts and network, and
restarts her harness when anything it started under changes: her skills, an overlay's pin,
`skills_allow_tools`, her scripts and network, her repositories (a group she left takes its
`shared/` checkout with it) or her tool token. Before her harness starts it fetches each
overlay to the Station's overlay store, verified against its pin, and copies the skill's
directory into her working directory's `.claude/skills/<skill>/`, never through a link, then
checks the copy's `SKILL.md` again. A skill that cannot be had is left out: the Station logs
`assistant skill <overlay>/<skill> was not installed: <why>` (an overlay that does not
match its pin says so), files a `provider` finding in its logbook, and the conversation is told.
Her standing text lists the skills she has. She cannot write there: no path with a name
starting with `.` is hers to write, and her scripts' sandbox denies writes to `.claude`.

Claude Code started with `--restricted` loads no skill from the working directory, the
user's own `~/.claude/skills` or an installed plugin, so the Station hands the directory to
it as a plugin named `ai6` (`--plugin-dir`): she calls a skill as `ai6:<name>`, gets the
`Skill` tool only when she has skills, and has no other skill to call. Injected commands are
replaced with a notice (`disableSkillShellExecution`) unless `skills_allow_tools` is set; with
it, they still go through her permission rules. A skill's other files she reads with her
file tools, which she has with a [workspace](#her-workspace). Skill text is the
deployment's own, like a shared repository: reading it exposes nothing. Codex keeps no list
of allowed skills (it loads those of the project, the user's home directory and the system,
and its own bundled ones: [Codex skills](https://learn.chatgpt.com/docs/build-skills)), so on
Codex the Station installs none, tells
her skills are unavailable and logs why; a person who needs skills runs on Claude Code.

### Running a skill with `/`

Typing `/` at the start of a message in the chat opens a menu of what she takes: each of her
skills, with its description and `argument-hint`, and the commands her harness announced for
this conversation. It filters as you type (names that start with the word first, then names and
descriptions that contain it), the arrow keys move, Enter or Tab or a click inserts `/name `,
and Escape closes it. Sending `/charts last week` runs the skill: the conversation shows what
was typed, and her harness is told the person ran her skill `ai6:charts` with those arguments,
so she calls it with the Skill tool. A name the menu does not list is sent as plain text, is
not run, and the chat says so under the message.

![The menu in the preview, which lists sample commands](assets/outer-office/commands-menu.png)

![A name the menu does not list, sent as text with a notice](assets/outer-office/commands-unknown.png)

The menu reads `GET /v1/user/moneypenny/commands[?conversation=ID]`, as the signed-in person:

```json
{"commands": [
  {"name": "charts", "description": "Draws charts.", "argument_hint": "[period]", "source": "skill"},
  {"name": "compact", "description": "Shrinks the context.", "argument_hint": null, "source": "harness"}
]}
```

- **Skills** are the catalog less what the person's group and person tables leave out
  ([above](#her-skills)), less any skill whose front matter sets `user-invocable: false` (only
  she may call it), and none at all when every route of her Agent is Codex's, which installs no
  skill. A skill and a harness command of one name show once, as the skill. Their text comes
  from each `SKILL.md`, read when the menu is asked for, so the directories must be readable by
  Universal Exports as they must be for the roster check.
- **Harness commands** are those a Station reported for the conversation in an event of kind
  `commands` (`EVENT_COMMANDS`, whose `commands` are `{name, description, input_hint}`), the
  whole list each time. The route returns them only for the person's own conversation
  (`404` for another's) and drops names with anything but letters, digits and `-_:.`. No shipped
  handler sends this event yet: an ACP agent's `available_commands_update` is read in the ACP
  library, outside this repository, so today the menu shows her skills only.

## Cables

She can talk to Agents for you over [Cables](agents.md#cables), in the Operations where you
may: `cable.send` on `operation:<id>` lets her send and reply there, `cable.read` lets her
read the Cables sent to her there ([access policy](access.md#the-access-policy)). With
neither anywhere she has no Cable tools at all. Universal Exports works out those Operations
with each message you send, and the Station asks it again before every Cable call, so a
permission taken away holds from her next call; when Universal Exports does not answer, the
call is refused. A [compartment](compartments.md#people) that gives you `cable.send` or `cable.read`
counts; her Cables stay per Operation, and she has no audience of a whole compartment.

The Station running her gives her a second MCP server, `cables`, with `discover_agents`,
`send_cable`, `read_cables`, `acknowledge_cable` and `reply_to_cable`; every call names an
Operation, and one outside your permissions is refused exactly as an unknown target is. Its
token expires with the token of her own tools, and the Station starts her again with new ones
before the next message after that; a turn already running keeps it until it ends or you stop it.
Recipients see the Cable as from her **for you** (`moneypenny for <your person
ID>`), and only Agents of the Operation it is sent in can get it. Your permissions are not
enough on their own: the Station's `cables` record must also let her Agent send and receive,
and its quotas and fan-out limits apply to her as to any Agent, except that the sender quota
is counted for each person she acts for:

```toml
# a document for `ai6ctl apply` (the cables record)
[[grants]]
agent = "moneypenny"
action = "send"
scope = "station"
name = "hq"

[[grants]]
agent = "moneypenny"
action = "receive"
scope = "station"
name = "hq"
```

One Agent is Moneypenny for everyone, so her conversations are never an audience: a Cable to
the Agent `moneypenny`, to a Station, a Theater, a channel or everyone does not reach any of
them. Only a reply to one of her Cables reaches her, and only the conversation that sent it,
never your other conversations or another person's. She reads only the Cables of the
Operation she names; the others stay unread.

Every Cable she sends or replies with waits for you, whatever she has read, because a Cable
reaches other people and Agents. The Station
holds the Cable and the chat shows it as a proposal with the Operation, the recipient, how
long it lasts and the exact text, needing `cable.send`. Universal Exports checks that what it
shows is what the Station holds (a digest of all of it) and shows nothing otherwise. Confirm,
and your permission is checked again, the confirmation is audited (`moneypenny.confirmed`),
and the Station holding it sends it if it hears within the answer timeout (a minute by
default); otherwise the proposal fails and nothing is sent. Cancel, or leave it for an hour,
and nothing is sent. A held Cable lives in that Station's memory, apart from her harness: it waits its
hour whether or not her run there stays open, and goes on waiting when she starts again. A Station
restart drops it, and confirming it then fails and says why. A body with a character that renders as
nothing is refused before it can become a proposal. With 32 Cables already held, or 32
proposals waiting, she is told so and the new one is refused; nothing waiting for you is
dropped to make room.

Every Cable sent for you is recorded twice in the audit log: by the Station's relay before the
Cable is stored (action `cable.send`, you as actor, her Agent and the audience in the target;
refusals too), and a Cable whose record cannot be written is not sent; then by Universal
Exports (`moneypenny.cable.sent`, you as actor, the conversation and the Cable).

### On your own agent

A conversation on [your own agent](#your-own-agent) has no Station, so no `cables` server. Her MCP endpoint
offers three tools there instead, and on no other conversation (a pool conversation's tool list does not
carry them, and a call to one is "no such tool"):

- `cable_discover` (`operation`) lists the Agents of that Operation you may address;
- `cable_read` (`operation`, `limit`) reads the Cables delivered to her conversation there;
- `propose_cable` (`operation`, `scope`, `target`, `body`, `ttl_seconds`) proposes a Cable and sends nothing.

They go through the Registry's relay as `moneypenny for <your person>`, under the same `cables` record, and
Universal Exports asks the same grants (`cable.send` for a proposal and discovery, `cable.read` for a read)
at every call, so a permission lost mid-conversation stops the next call; an Operation you hold nothing in
and one that does not exist are refused alike. A proposal is shown to you whole and sent only when you
confirm: your permission is checked again, the confirmation is audited (`moneypenny.confirmed`), the relay
sends it once (`cable.send`, you as actor), and then `moneypenny.cable.sent` is written. An operator's `cables`
record is still deny by default: she needs a grant to discover and send, and the Agents a receive grant.
Her guides are served as MCP prompts and resources on every conversation, an own agent's included.

## What she reads, and what that gives up

Exposure is for [a Mission's Run](medical.md#exposure), an Agent doing work. A conversation
with Moneypenny carries no such mark: nothing she reads sets one, and nothing she does is
restricted or framed because of what she read. Her tool results still reach her inside
`<ai6-data>`, which tells her they are data, and a Cable from her does not mark the Run that
reads it.

What this gives up, plainly:

- **Text she reads can steer her, with nothing to show it happened.** A brief, an Agent's output,
  an issue, a web page or a Cable can hold instructions. The framing tells her not to follow
  them; nothing checks that she did not.
- **Her memory is written without asking you.** Such text can persist into your later
  conversations. The diff shows in the chat as it is kept, and you can
  [edit her memory](#your-memory-in-the-app) afterwards; nothing stops it first.
- **Her pages and offered links carry no warning.** A page, a view or a card she made after
  reading such text looks like any other. With **Open Moneypenny's links at once** on, a page she
  offers opens on its own (it only reads).
- **Your confirmation is the one control on what she does.** Her proposals and her Cables wait for
  you. Read what you confirm: it may have been written for you to confirm. A group's
  `write = true` lets a shared change through without you.

What keeps it narrower, for a deployer: the
[network policy](#her-scripts-and-the-web) decides what she can fetch and where her scripts reach;
`[assistant.pages]` `network` and `feeds` bound her pages; and her tools can never do more than
the person using her may.

## Views she shows

When a table or a chart says it better than prose, she shows a **view** with her `show` tool as
an A2UI v1.0 message payload (`{"messages": [...]}`) targeting AI6's catalog
`dev.coqui.ai6/views/1.0`. She can inspect the full catalog schema and pure helper functions on
demand with her read-only `ui_catalog` tool. A view is data in a strict, Draft 2020-12 closed
schema (`unevaluatedProperties: false`) that Outer Office renders natively through `a2ui_flutter`
and AI6's own `CatalogImplementation` under `material_ui`:

| Component | Role / Shows |
| --- | --- |
| `Ai6View` | Root container (`id: "root"`) with optional `title` and `children` |
| `Column`, `Row` | Vertical and horizontal layout containers (`justify`, `align`, `children`) |
| `Ai6Text` | Markdown: headings, lists, bold, italic, code, and links to app pages only |
| `Ai6Table` | Columns and rows of plain values |
| `Ai6KeyValues` | A list of names and values |
| `Ai6Chart` | A bar (side by side or `stacked`), line or pie chart of up to eight series; a pie is one series of up to twelve slices, none below 0 |
| `Ai6Schedule` | Bars over time, one row each from `start` to `end` (RFC 3339 times or numbers), coloured by state, each optionally opening an app page (a route link) |
| `Ai6Graph` | Nodes (`operation`, `station`, `theater`, `mission`, `run`, `agent`, `other`) and the edges between them, in layers or as a tree; a node may open an app page |
| `Ai6Svg` | A drawing in SVG, with a title |
| `Ai6Card` | A Mission, Station or Theater (`entityId`), opening its page |
| `Ai6Timeline` | Dated events |
| `Ai6Diff` | Two texts, line by line |
| `Ai6Form` | A `guatiao-intake` schema (and optional `form` layout, `value`, `fixed`) drafting one of her `propose_*` tools, rendered with `OoFormView` |

All catalog functions (`required`, `regex`, `length`, `numeric`, `email`, `formatString`,
`formatNumber`, `formatCurrency`, `formatDate`, `pluralize`, `and`, `or`, `not`) are pure and
`rendererOnly` with no I/O, network, or device access (`openUrl` is excluded). Nothing in a view
runs: there is no HTML, no script, no v0.9 `theme`, and no outside link, and Universal Exports
validates the Draft 2020-12 schema with an in-memory retriever that refuses any external URI.
Universal Exports refuses any message or component outside the catalog, beyond its bounds, or
sending `callRendererFunction`, and tells her why, so the app never receives it; the app checks
again and shows a refused view as "View refused" with the reason, never as a guess. Submitting a
form records a proposal of its tool, which the person still confirms. Every chart, schedule and
graph has **Show as table**, which shows the same values in a table, and a summary for screen
readers.

A view is bounded before anything reads it: its size (`view_bytes`), its messages (`messages`) and the
components it defines (`components`) are checked first, then the component graph is walked without
recursion and refused at `depth` levels below the root. A long chain of Columns is refused with its
reason, as the app refuses it, and cannot crash the gateway however large a frame the gateway takes.

Every component a view defines must be reachable from its root and have one parent. A later
message that defines a component again replaces it, and the view that is kept, shown and submitted
holds only the final definition of each component, so a form the person is not shown can never be
the one they submit.

What the app would refuse, the gateway refuses with the reason instead of showing: an
`updateDataModel` follows the renderer's JSON Pointer rules (a `~` is `~0` or `~1`) and never goes
inside a list, makes one or sets the root to anything but an object, so a list or an object is sent
whole; JSON nests at most 50 deep; a `link` of a schedule row or a graph node is literal text or a
`@path`, never a function call; and an identifier is 1 to `identifier_bytes` bytes without a control
character (the C0 and C1 ranges and DEL) in the gateway and in the app, which is sent the limit. One
rule is not repeated: the renderer's core also refuses a `regex` pattern outside its portable
subset or with a nested quantifier, an overlapping alternation or adjacent overlapping repeats, when
the pattern is evaluated; the gateway holds a pattern to the catalog's 256 characters and the app
says "View refused" with the reason for the rest.

The layout components (`Column`, `Row`) of a view are at most `layouts` (48), in the gateway and
in the app, and the `ui_catalog` tool's description lists the components the catalog declares.

An SVG drawing holds drawing elements (`svg`, `g`, `defs`, `title`, `desc`, `path`, `rect`,
`circle`, `ellipse`, `line`, `polyline`, `polygon`, `text`, `tspan`, `linearGradient`,
`radialGradient`, `stop`, `clipPath`), their geometry and presentation attributes and `id`,
and nothing else; `url(#id)` may name only an `id` of the same drawing. It needs a `viewBox`
and a `<title>`. A script, style, event attribute (`onload` and the like), `href`, `image`,
`foreignObject`, `use`, link, animation, filter, DOCTYPE, entity or processing instruction is
refused with the reason, never removed, so she fixes the drawing herself. Universal Exports
keeps the drawing written out again from what it accepted, and the app draws that text in the
theme's colours (`currentColor` is the text colour), at most 480 pixels high; it loads
nothing.

Her `missions` tool filters exactly as the Missions page does (both are held to one shared
set of cases): by Operation; by a Mission's state, that of the Run updated last (a Run that
reported none is working); then by the Station or Agent of any of its Runs and by text in the
Operation, Mission, Run IDs or brief, in any case.

The bounds are settings, `[assistant.views]` in the `assistant` record (the `views` table of
the `assistant` record), each at least 1; Universal Exports applies a change at the next poll:

<!-- schema:record.assistant.views:begin -->
| Key | Default | Meaning |
| --- | --- | --- |
| `blocks` | 24 | Blocks in one view. |
| `view_bytes` | 64 KiB | **Size of one view.** Bytes of one view as JSON. |
| `text_bytes` | 8 KiB | **Size of a text block.** Bytes of a text block's Markdown. |
| `short_bytes` | 512 | **Size of a title, label or cell.** Bytes of a title, label, cell or other short text. |
| `columns` | 12 | Columns of a table. |
| `rows` | 200 | Rows of a table. |
| `items` | 100 | **Items of a list or timeline.** Items of a key-value list or a timeline. |
| `series` | 8 | Series of a chart. |
| `points` | 200 | Points of one series. |
| `pie_slices` | 12 | Slices of a pie. |
| `diff_bytes` | 16 KiB | **Size of each side of a diff.** Bytes of each side of a diff. |
| `fields` | 20 | **Fields of a form or card.** Fields of a form or a card. |
| `schedule_rows` | 50 | Rows of a schedule. |
| `graph_nodes` | 60 | Nodes of a graph. |
| `graph_edges` | 120 | Edges of a graph. |
| `svg_bytes` | 32 KiB | **Size of a drawing.** Bytes of an SVG drawing. |
| `svg_elements` | 2,000 | **Elements of a drawing.** Elements of an SVG drawing. |
| `svg_depth` | 16 | **Nesting of a drawing.** How deep an SVG drawing nests its elements. |
| `navigate_label_bytes` | 120 | **Size of a page link's label.** Bytes of the label of a page she offers with `navigate`. |
| `svg_id_bytes` | 64 | **Size of an id in a drawing.** Bytes of an `id` in an SVG drawing. |
| `components` | 256 | **Components in one view.** Components a view defines across its messages. |
| `messages` | 32 | Messages in one view. |
| `depth` | 16 | **Nesting of components.** How deep components nest from the view's root. |
| `layouts` | 48 | **Layout components in one view.** Layout components (Column and Row) in one view. |
| `identifier_bytes` | 256 | **Size of an identifier.** Bytes of a component's or a graph node's identifier, of a field name and of an entity ID. |
<!-- schema:record.assistant.views:end -->

```toml
[assistant.views]
graph_nodes = 100
svg_bytes = 65536
```

The app is sent the bounds with each conversation and checks views against the same values.

## Pages she points to

When a page of the app answers better than a table, such as "the failed Missions of G", she
offers it with her `navigate` tool: `{"to": ROUTE, "label": TEXT}`, the route in its JSON form
(`{"page": "missions", "operation_id": "G", "state": ["failed"]}`) and a few words on why
(at most `navigate_label_bytes`, 120 by default). Universal Exports checks the route as it checks every
route and refuses one that is not valid with the reason ("Navigation refused: …"), so the
app never receives it. A valid one is a card in the chat: the page's name and every field of
the route as chips, which the app builds from the route itself, her label beneath, and
**Open**. Her summaries of records offer the route of what she summarised, and say when a
tool refused or cut what she could read.

A route names a page and its filters and nothing else: no action, dialog or form value, and
pages open a selection read only. Opening one only reads, so it is not audited (her `show`
is not either); the conversation records it. A filtered page always shows its filters as
chips with **Clear filters**, so nothing a route sets is hidden.

**Open** takes the page in the window: a new browser history entry, so Back returns to the
page before; an expanded chat docks, and one over the page (a sheet, or full screen on a
phone) closes, so the page is in view; the page shows **Opened by Moneypenny** until the
route changes. Her links in text, schedules, graphs and cards open pages the same way.

By default nothing opens until the person chooses **Open**. **Open Moneypenny's links at
once**, in her menu, opens each card as it arrives instead; it is the person's own choice,
kept on each device, and off unless they turn it on. Even then a card waits for **Open**
when she offered it after reading text from outside AI6 (it is framed like such a view),
or while a dialog covers the page.

Her `audit` tool takes an Operation or a Station, not both, as the Audit page does.

## Pages she publishes

`publish_page` makes a page you open in a browser tab outside the app, never inside it, except a
**live report**, which the app draws itself ([below](#live-reports)). It is
a **dashboard** (reads live data through `feeds`, with a script), a **live report** (the same
data, drawn by the app from an A2UI surface with no script), a **report** (a snapshot of data she
put in the files, made when you ask for one) or a **file** (one log, CSV, Markdown or image). She gives
a `path` (a file or directory under `personal/` or `scratch/`, which the Station uploads; a
bundle's entry is `index.html`) or inline `content` of a `format` (html, markdown, text, csv,
json, svg, up to 192 KiB). Markdown is rendered; text, CSV and JSON are shown as text; scripts,
styles and images of a bundle load as they are; anything else (a PDF included) downloads.
`replace` keeps a page's id. `unpublish_page` deletes one; `pages` lists yours.

A page is kept for a day unless you **Remember** it, counts toward quotas
(`[assistant.pages]`, [Moneypenny's limits](configuration.md#moneypennys-limits)) and is audited
(`moneypenny.page.published`, `.opened`, `.handoff`, `.handoff_used`, `.remembered`, `.forgotten`, `.shared`, `.public`,
`.deleted`, `.expired`). A page is private: only you, and whoever you share it with, can ask for
a link to it. Another person, an administrator included, gets 404 from `POST
/v1/user/pages/{id}/open`, exactly as for a page that does not exist.

**Share** (the card's menu, `PUT /v1/user/pages/{id}/shares {subjects}`, `ai6ctl pages share ID
SUBJECT...`) names whom it reaches, in place of whom it reached: `person:ID`, `group:NAME` or
`account:NAME`, `compartment:ID` (the people read into it; only one you are read into) or
`operation:ID` (the people who hold `mission.read` there, compartments and parent Operations
included; only one where you do). An empty list shares it with nobody. A viewer's feeds run with
that viewer's own permissions, so they see only what they may read; a report shows what you
could read when she made it, to everyone it reaches. A viewer no share names any longer loses
their page at their next request, as does one read out of the compartment or losing `mission.read`. Only you
change its shares, remember, forget or delete it; the bar tells a viewer it was shared by you.
**Her pages**, in her chat's menu, lists your pages and then those shared with you. An
administrator turns sharing off with `[assistant.pages] sharing = false`, and existing shares then
grant nothing; `max_shares` (32) bounds the subjects of one page.

**The link to give someone is the app's**: `https://APP/#/pages?page_id=ID` (the Share dialog
copies it) opens Her pages on that page once they sign in, and they open it from there; anyone
the page is hidden from is told there is no such page.

**A page has an address of its own**, `{pages base}/p/{id}/`, which the app opens in a browser
tab and which works by itself too: a bookmark, a new tab, a reload, a link from another site, the
same address on another of your devices. Every request under it, the frame, the page's files and
its feeds alike, names who is asking and is checked against the page at that moment; anyone the
page is hidden from, and anyone it cannot name, gets what a page that does not exist gets (404).
Who is asking is named by, in order:

- the gateway's **page authenticator**, the `unex` record's `page_authenticator` with its
  `page_authenticator_config`: `coqui_access_mtls` when the gateway serves TLS itself and the
  browser holds a client certificate (`[unex.tls]` in `ai6.cfg`), or `coqui_access_proxy` behind
  a front door that verified a certificate or signed someone in and says so in a header it sets,
  trusted only from the proxy's own addresses (see [Access](access.md#pages-by-themselves));
- else the **page cookie**, `ai6_pages`, which signing in from a browser sets for the pages' path:
  `HttpOnly`, `Secure`, `SameSite=None`, `Path=/pages/`, naming that sign-in by its ID and a mark
  only this gateway's pages directory can make. Each request checks the sign-in still stands, so
  signing out, or the sign-in running out, ends it at once, and the browser is told to drop it at
  sign-out. A browser whose sign-in has ended is told so (`403`, "You are signed out"). The
  app's renewals and a reload's resume set it again.

**A browser with no page cookie** gets one from the app. The desktop app, `ai6ctl pages open`, and
the web app where pages have an origin of their own (a sign-in at the app cannot set the cookie
there) open a page by asking `POST /v1/user/pages/{id}/open`, which makes a **hand-off**: a token
in the address (`?handoff=`) that works once, for `[assistant.pages] handoff_ttl` (30 seconds), for
that page and your sign-in. The browser's first navigation there spends it, sets the page cookie
and is sent on to the clean address, so the token leaves the address bar and a bookmark or a reload
works from then on. A second use, one that has run out, one for another page or for a sign-in that
has ended answers as a page that does not exist. Making one is audited
(`moneypenny.page.handoff`), as is using one (`moneypenny.page.handoff_used`). They are held in
memory, so a restart ends those not yet used, and a person holds at most `handoffs` (16) at once.
When a browser asks (the web app's request carries `Origin`) on the API's own origin, the answer also
sets a short-lived `ai6_pages_hand` cookie (`HttpOnly`, `SameSite=Lax`) and the hand-off only works
in a browser that sends it back, so an address sent to someone else signs them in as no one. The
desktop app has no browser to bind, and pages on an origin of their own cannot be given the
cookie from the API: those hand-offs stay single-use and short, nothing more, so a person who
holds no cookie of their own can still be handed a link another person minted with no browser
(a request with no `Origin`). A browser that already holds a page cookie of someone else is
therefore not signed in as the link's person on a GET: it is shown "You are signed in to pages as
X (person:ID); this link is for Y (person:ID). Continue as Y?" (the ID beside each name, since names are not unique) with a button (a form post of the pages' own address, with
no script, refused from another site) that signs it in as Y, and the hand-off is used only then.
A browser with no page cookie, or the same person's, takes it as before. A request for a
page's frame opens it only as a navigation (`Sec-Fetch-Dest: document`) or as a frame of the
pages' own origin (`iframe` with `Sec-Fetch-Site: same-origin`); another site's `<img>`, `<script>`,
`fetch` or `<iframe>` is answered as a page that does not exist, and a request that names no
destination (a browser before Safari 16.4 or Firefox 90 sends no fetch metadata) is given a plain
page with a button, a form post of the pages' own address that opens it when its `Origin` is the
pages' own (or `Sec-Fetch-Site` is `same-origin`); a request that names a site and no destination is
answered as a page that does not exist. None of them writes an "opened" audit
record or mints a view token.
The web app on the API's own origin needs none, and opens the plain address (`{"handoff": false}`).

None of these counts under `/v1`: the API keeps its bearer token, and a request carrying only a
certificate, a front door's header or the page cookie is refused there (`401`), so a page's own
scripts, which run with them, cannot act as you.

The cookie is `SameSite=None` because of what browsers send for a sandboxed page, measured in
Chrome and Edge: the page's own scripts, styles, images and fetches come from an opaque origin,
and carry a `SameSite=None` cookie and nothing stricter, so a `Lax` cookie would leave a page
without its own files. Another site's requests for the same addresses carry it too, so the
page's files and feeds also sit under a **view token** the frame names for that viewer and that
opening (`{pages base}/p/{id}/{token}/f/…`): a keyed mark of the page, the viewer, the network and
when it ends (`open_ttl`, an hour), never in an address bar. It opens nothing by itself, and
another site, which cannot read the frame, does not know it. A page's script fetches its feeds,
and any of its own files, with `fetch(url, {credentials: "include"})`: without its credentials
a fetch from an opaque origin sends no cookie. The gateway answers a credentialed request from an
opaque origin (`Origin: null`) with `Access-Control-Allow-Credentials`; the address that names the
view token is what keeps another site out, since only the frame shows it. No header or script
binds a request to the token: the token is in the page's own address, so a binding would add
nothing a script in the page could not do. `?network=none` (or `own`) on the address opens it
with a tighter network.

The key of the view tokens and page cookies is `.key` in `ai6.cfg`'s `[unex.pages] dir` (by
default `pages` in the gateway's state directory, which the gateway names at start), so a
restart of the gateway keeps every open page and every cookie working. Gateways behind one origin each
keep an owner-only copy of the same `.key`, so a cookie verifies at any of them. A refusal the person
could not see the reason for is logged once for each page and viewer: a file or feed the page
does not have, a view token that is not theirs or has run out, a viewer who may no longer read
the page.

Opening shows the gateway's **classification bar** over the page: "Made by Moneypenny for you,
not part of Outer Office", the title, kind and expiry. The close control hides the bar for that
view; a reload shows it again. `[assistant.pages] frame = false` drops the bar; the page still
runs in the gateway's frame, which names its view token, and a page's file
asked for on its own is sent to the frame.

A **public link** is your choice (the card's menu, `PUT /v1/user/pages/{id}/public {on}`,
`ai6ctl pages public ID on|off`): `{pages base}/s/{token}/` opens the page for anyone holding
it, with no sign-in, until you turn it off or the page goes. Turning it on again keeps the same
link, and a page she replaces keeps it, audited again. Replacing a page that is shared or has a
public link is not hers to do alone: her `publish_page` with `replace` holds the new version as a
draft and proposes it, the card says what it replaces and what sees the page now and links a **preview**
of the draft (`{pages base}/p/{id}/draft/`, framed with no network, for you alone, its files under a view token like a published page's so the cookie alone reads nothing of it: nobody it is shared with and no
public link opens it), and the shares
and the public link keep showing the old version until you confirm (a newer draft of the same
page ends the older one; nothing is audited as published until then). It serves **no feeds**, since a public
viewer has no permissions to read with, and its bar says it is public and does not name you.
The app asks before it turns one on. `[assistant.pages] public = false` lets nobody make one and
stops every one there is. On the API's own origin (no `[unex.pages] origin`) a gateway with
public links allowed reports it as a weakening at start: an outsider then sees a page she made
under the app's address.

Pages run scripts by default, and reach only their own files and feeds (`network = "own"`): no
outside request, so a dashboard needs its libraries in its bundle. Setting `network = "open"` lets
a page fetch from anywhere, which lets its script send what its feeds read to any host; the
gateway reports it as a weakening (`assistant.pages.network`) when the roster is saved. What
pages cannot do is act as the app. Every response
carries `Content-Security-Policy: sandbox ...` without `allow-same-origin`, so the page is an
opaque origin that reads no cookie, storage or sign-in of its host, `/v1` answers it no CORS header,
and it cannot navigate the top window. Dashboards read **live** data: each feed is a read tool
with input fixed at publish, run when the page asks for `data/NAME` (from a file at the top
of the page, such as its `index.html`) as the page's viewer, so a viewer sees only what their own
permissions allow and a revoked grant applies at once. A bundle with a top-level `data/`
directory is refused, so no file can stand in for a feed. A file's name in a page is a plain
name on every platform: no hidden name, `\`, `:` (a Windows drive or stream, as in `D:x`), device
name (`CON`, `NUL`, `COM1`, `LPT1` and the rest, with or without an extension) or trailing dot or
space, and what the Station reads and the gateway stores is checked against the page's own
directory by its path components, so no name can name a place outside it.
What a profile keeps in, and what it cannot. `open` allows anything. `own` adds a CSP with
`default-src 'self' data: blob:`, `connect-src 'self' data: blob:` and `form-action 'self'`, and
the sandbox has no `allow-popups`, so a page loads, fetches, posts and opens windows only to its
own files and feeds; `none` is the same with `connect-src 'none'`: its own files load as images,
styles, scripts and frames, and nothing is fetched, feeds included. A CSP cannot block everything:
**WebRTC** connections (a page can open one, and send data over it, to any host), and a page
**navigating its own frame** to an address with what it read in it, which no CSP directive stops,
are outside it. A deployment that cannot accept either does not let pages run scripts
(`scripts = false`), or holds what a page may read to what may leave.

Feeds read; they never propose or send. A feed is held to its person, who made the page: a feed
must name the `operation_id` it reads (the tools that read an Operation; `board`, `station_settings` and
the rest that name none are refused as feeds), because a list that filters by its caller answers an empty `200` to a person who
holds nothing, and so says nothing about what the viewer may read. A publish or a replace is
refused when a feed names no scope, when the person does not hold the tool's read action there
(`audit.read` for `audit` and `timeline`, `access.read` for `access`, `mission.read` for the rest; an `access` feed may not carry `subject`, `action` or `resource`, which read another scope than `operation_id`), or when the
read as the person is refused or finds nothing, since the page would otherwise read it for
whoever opens it. The author is checked again at every feed read: one who has lost the read
answers `403` to every viewer. A feed reads as the person who opens the page, so someone other than its
person (it is shared with them) is asked once per page: the frame shows "This page reads your
data: TOOL INPUT, ..." (each feed's tool and input, not the name its author gave it) with an
**Allow** button, the feeds answer `403` until they press it, and the answer is audited
(`moneypenny.page.feeds_allowed`) and kept for that person and page until the page is replaced.
Once allowed, the bar says so with a **Stop reading my data** button, which withdraws the
allowance (audited as `moneypenny.page.feeds_withdrawn`).
Options, set by an administrator for everyone:
`scripts = false`, `network = "own"` (its own files and feeds, the default) or `"none"` (its own
files), `network = "open"` (anywhere, a weakening), `feeds = false`, and a separate origin for pages (`ai6.cfg`'s `[unex.pages] origin`). You may also open one
page with the network off.

The remaining risk, plainly: a dashboard she made after reading text someone else wrote can be
steered to read, through its declared feeds, whatever its viewer may read, and send it anywhere
for as long as the page is open, and nothing on the page says what she read. Feeds are read-only
and fixed at publish, so it can neither change anything nor read past them. `network`, `feeds`
and opening with the network off are the tighter options. On the API's own origin the address
bar shows the app's host, so a page can draw a faithful sign-in: a separate origin removes that
and a proxy that strips the sandbox header.

### Live reports

A **live report** (`kind: "live"`) is the dashboard without the script: she gives `surface`,
the A2UI v1.0 messages `show` takes (the same catalog, `dev.coqui.ai6/views/1.0`, and the same
checks of limits, links and SVG), and the `feeds` it reads. A component binds to a feed's answer
with `{"@path": "/feeds/NAME"}` (or a path below it), a template's `path`, or a `${/feeds/NAME/...}`
in a `formatString`, and the pure `rendererOnly` functions of the catalog run on that data in
the app: nothing else does. The surface is stored as one file, `surface.json`; there is no HTML,
script or file to serve.

`publish_page` refuses a live report whose surface binds to a feed it does not declare, declares
a feed nothing reads, declares no feed, writes the data model under `/feeds` (the gateway writes
each feed there), holds a form (nothing would receive it), or comes with a `path`, `content`,
`format` or `entry`; `surface` is refused on any other kind. Its feeds are held to the same rules
as a dashboard's, named above: the `operation_id` they read, the author's own read, the quotas.

The app opens it from its card (**Open** draws it in the app, not a browser tab):
`GET /v1/user/pages/{id}/surface` answers the surface, the feeds and where each goes in its
data model, and the app writes each feed's answer at `/feeds/NAME`, so everything bound to it
draws again, every `[assistant.pages] live_refresh` seconds (30; never faster than
`feed_reads_per_minute` allows for the feeds the report reads) while it is open. Reopening it
needs no model turn. Each read, `GET /v1/user/pages/{id}/feeds/NAME`, is the dashboard feed's
read, run by the same code: **as the person who has it open**, with their permissions, after the
author is checked still to hold what the feed reads, with the same quota and the same one-time
allowance for a report someone else shared (`POST /v1/user/pages/{id}/feeds/allow`, audited as
`moneypenny.page.feeds_allowed`). A viewer who may not read what a feed reads gets that read's
refusal (`403`), the report shows it by the feed's name, and none of the data; an answer the
viewer could read a moment ago does not stay on the screen once they may not. Opening it is
audited as a page's is (`moneypenny.page.opened`).

A browser that asks for a live report's address is told it opens in Outer Office (`404`, plain
text under `sandbox; default-src 'none'`): no frame, view token, file or feed is served to one,
and a live report has no public link (`403`). It can be shared. Because nothing in it runs, a
report she made after reading text someone else wrote cannot send what it reads anywhere: the
exfiltration the scripted dashboard's remaining risk describes does not apply to it. What the
catalog cannot draw stays a dashboard, with its script and its options.

## Your own agent

A person may have Moneypenny answer on an agent of their own, an [Agent Client Protocol](acp.md)
agent they run or one their browser provides, instead of on a Station's pool account. The
conversation picks where she runs when it starts and keeps it. There are three ways in:

- **A relay.** `ai6 theater dial`, on the person's machine, starts the agent and dials out to the
  gateway's agent link, so the machine needs no open port. The gateway is the agent's ACP client over
  that link: no Station holds the traffic. The link outlives the browser tab.
- **An agent a browser provider offers.** The page finds agents through `document.acp` and speaks
  ACP to the agent itself. The connection ends with the tab.
- **An agent added by hand.** The desktop app dials it by address through the child program
  `ai6ctl agent dial`, and the web page dials it itself over the Noise proof it ships, only after its key
  is pinned. The connection also ends with the app's conversation.

On every one of them her tools are her MCP endpoint, `/v1/moneypenny/mcp`, reached under a token
bound to that one conversation (never the person's sign-in token), her guides are its prompts and
resources, and she has no Station, so her Cables are three tools of the gateway's
([On your own agent](#on-your-own-agent)). The agent's model login stays with the agent: AI6 stores no
model key and no credential of the agent's. The gateway and the Stations never dial an agent at an address they store: a
relay dials in, or the person's own page or app dials out.

### What AI6 enforces there, and what it cannot

Once a conversation runs on a person's own agent, **what she reads leaves AI6**. Every tool result, the
person's messages, her context and the app page the person is on go to that agent, and from it to
whatever model provider it uses. AI6 does not choose that provider, and cannot see or limit what the
agent or the provider keeps. The chat says so, in a strip above the composer that cannot be closed
([In the app](#choosing-where-she-runs)). On a pool account it is the other way round: her tools and
scripts reach nothing but AI6's MCP unless the deployment widens the
[network policy](#her-scripts-and-the-web); only an agent the person chose gets whatever network the
person allows it there.

What AI6 enforces is at the gateway, on her MCP endpoint, and applies to every own agent:

| What | How |
| --- | --- |
| Each tool runs with the person's rights | A tool calls the route the person's own app would, with the person's sign-in, so the route's own check, the Operation scopes and [compartments](compartments.md) decide. A person who loses what a tool needs gets that route's refusal |
| Every change is a proposal the person confirms | Moneypenny's changes, including green ink approval and rejection, input to a Run, her memory and published pages, are recorded as proposals; nothing runs before **Confirm**, which re-checks the person's permission and is audited. A page token publishes and deletes only as proposals too |
| Limits on a call | The same schemas, view bounds, SVG rules and `[assistant.gateway] tool_calls_per_minute` as a pool conversation |
| Audit | Every MCP call is written to the audit log before it runs, as `moneypenny.own_agent.mcp` with the tool and its identifiers and never a body; so are each step of a link, a page token minted or withdrawn, and each confirmation. A call whose audit record cannot be written is refused |
| Cutting it off | Revoking a link closes it and withdraws its tokens before the answer; a person who loses `assistant.own_agent` has a link closed within about a second and a page token refused at its next call; ending the sign-in stops her tools at the next call; a link's token lasts `token_ttl` from each message and dies with the connection, and a page's token lasts `page_token_ttl` |

What AI6 does not enforce, because the agent is outside it:

- **The agent's own network, files, shell and tools.** Whatever the person allows the agent there, it
  has. The [network policy](#her-scripts-and-the-web), `denied_networks`, the interpreters list and the
  sandbox bound a Station's harness and do not reach an own agent; neither do the Station's supervision
  of a Run nor Medical's watch.
- **What the agent and its model provider keep or learn.** Her reads, once given, are theirs.
- **Whether the agent follows her instructions.** Her tool results arrive inside `<ai6-data>` to say
  they are data, and the agent may not honour that. Text she reads (a brief, an issue, a page) can steer it, as
  [it can steer her](#what-she-reads-and-what-that-gives-up), and AI6 has nothing around the agent that could
  catch it: no sandbox and no check of its answer.
- **What the agent does outside her MCP.** AI6 audits her MCP calls and the person's confirmations, not what
  an agent does with its own tools: how an agent is audited is the person's decision.
- **Usage and quota.** ACP carries no token counts or limits. AI6 counts only cost an agent chooses to report, and
  cannot park the conversation at the agent's or its provider's limit.
- **Her conversations are not marked exposed**, as on a pool: nothing she reads on an own agent restricts it,
  and nothing AI6 does follows from what it read.

The permission modes below decide what the agent may do when it **asks**. Who enforces them differs:

| | A relay | A provider's or a hand-added agent |
| --- | --- | --- |
| Who decides a tool request | The gateway, on the link's ACP stream | The page, in the browser or the app, which is the only enforcer: the gateway is told the conversation is Pool's and sees no message of it, only her MCP calls |
| A request left unanswered | Refused after `[assistant.own_agent] permission_timeout` (120 seconds) | Refused after 5 minutes, fixed in the app |
| A request about another session, or made between turns | Cancelled, never shown | Cancelled, never shown |
| The mode reaches the agent | By `session/set_mode`, when it offers a mode of the same id | The same |
| If the agent never asks | The mode decides nothing: the gateway cannot see what an agent does without asking | The same, and nothing at the gateway sees it either |

On a provider's or a hand-added agent the modes **rely on the agent asking before it acts**. An agent that reads
files or fetches without asking, or one the person told long ago to allow a tool always, is not stopped by any mode,
by the page or by the gateway. Choose Manual and an agent that asks, or keep what the agent can reach narrow where it
runs; the strip on such a conversation says so. The relay's gateway sees the same ACP requests and no more, so
the same holds there for anything the agent does without asking.

### Dialing from your machine

The agent link is `/v1/assistant/agent-link`. The gateway serves it and records who each key belongs to.
The code the command needs is asked of the gateway's own route (below), or of **Your agents** in the app.

Run this on the machine that holds the agent, with `ORIGIN` the gateway's public origin, `CODE` and
`GATEWAY_ID` the two values the code route answers, and the agent's own command after `--`:

```sh
echo CODE | ai6 theater dial --url wss://ORIGIN/v1/assistant/agent-link --peer GATEWAY_ID \
    --code - --label "my laptop" -- AGENT_COMMAND ARGS...
```

Or from a file the code was saved in, for a start that must not use a shell pipe:

```sh
ai6 theater dial --url wss://ORIGIN/v1/assistant/agent-link --peer GATEWAY_ID \
    --code-file code.txt --label "my laptop" -- AGENT_COMMAND ARGS...
```

The code is read from the first line of standard input (`--code -`) or of a file (`--code-file`), and
never from the argument list, where every process on the machine can read it: `--code CODE` is refused. The
first link carries it and `--label` in the `acp/1` stream's metadata; later starts prove the key alone and
leave them out. The command prints its own peer ID, `this agent's peer ID: sha256:…`, which the person
checks against the link their page lists before confirming it. The key is the person's link identity
(`--identity FILE`, else the one in their home directory, made the first time; Noise unless
`--method webcrypto`). `--peer` pins the gateway, so the agent is not handed to another remote;
`--any-paired-peer` accepts the peers this person has paired instead. After a lost link the command dials
again with a growing wait (`--backoff-start-seconds`, `--max-backoff-seconds`) and keeps the agent running
meanwhile. It ends with the agent's exit status, or 2 when the remote proves another key or does not
accept the agent.

### Linking it

A person who holds `assistant.own_agent` on `config:assistant` (every seeded role does; see
[Access](access.md#the-access-policy)) asks for a code with their sign-in token, and gives it to the
command once. Linking needs the action; cutting a link off does not, so a person who lost it still lists
and revokes their own links.

| Route | Needs | Answers |
| --- | --- | --- |
| `POST /v1/user/assistant/agent-links` | a signed-in person holding `assistant.own_agent` | `{code, expires_at, gateway_peer_id}`: the one-time code, when it lapses (Unix seconds) and the gateway's key ID to give `--peer`; `409` naming `links_per_person` when the person already holds that many links, `503` when she is not served |
| `GET /v1/user/assistant/agent-links` | a signed-in person | `{links: [{link_id, person_id, label, peer_id, created_at, pending, confirmed_at, last_seen, revoked_at, connected}]}`, the person's own, revoked ones included. `?person_id=ID` or `?all=true` name others', which needs `account.manage` on `config:accounts` (`403` otherwise) and is audited `moneypenny.own_agent.listed` |
| `POST /v1/user/assistant/agent-links/{id}/confirm` | a signed-in person holding `assistant.own_agent`, and the link is theirs (another person's is `404`; a revoked one, or one not confirmed within `pending_ttl`, `409`) | the link, no longer pending |
| `DELETE /v1/user/assistant/agent-links/{id}` | a signed-in person whose link it is, or `account.manage` on `config:accounts` (anyone else's is `404`) | `{revoked, link_id, tokens_withdrawn, audited}`: the record is revoked, the link closed and the tool tokens given to its agent withdrawn before this answers, and only then audited: a failure to write the audit record is reported in `audited` and does not undo the revoke. The key then needs a new code |
| `GET /v1/assistant/agent-link` | no bearer: a key proved in-band | the WebSocket the command dials, a [link](https://github.com/Boriken-Dev/cabuya) whose peers prove their keys inside it, so it holds through a proxy that ends TLS. The gateway proves by Noise, and a relay whose key proves by WebCrypto is not admitted |

A new link is **pending**: it connects, and is given no tools until the person confirms it in the app or
with the confirm route, after checking that its peer ID is the one the command printed. Moneypenny reads
the list with `agent_links` and proposes `propose_agent_link_accept` and `propose_agent_link_revoke`, each
the person's own Confirm. The accept card names the link's label and its relay key's peer ID and says to
compare that with the peer ID the relay printed, since a confirmed link may be given tools. A link its
person never confirms lapses after `[registry.limits.agent_links] pending_ttl` (a day): it stops counting
against `links_per_person`, its key is a key without a link again, and the next bind removes it. Only the
code itself is kept out of her reach. The list shows `tools`, true only for a live connection whose stream
was opened on a confirmed link; the conversation that runs on a link reads that, and gives a pending
link's connection no tool and no MCP token. A connection that opened its stream before the person
confirmed keeps that: the relay is given the stream when it next connects, which it does by its key alone
after any lost link.

What each side keeps. The Registry holds a code only as a SHA-256 digest, for `code_ttl` and one use, and a
person has one at a time: asking again replaces it. It is spent in the same write that stores the link, so
two gateways cannot both bind it. For a link it holds the relay's public key ID, its label and the person
it belongs to: no code, secret or key material. The relay keeps its private key. Nothing the gateway
stores can bind another relay or sign in as the person.

How a connection is admitted:

1. A key that proved itself and has a link of a person who still holds the action is admitted, and
   may open the `acp/1` stream that carries the agent's JSON-RPC lines. It uses no place of the
   unlinked ones. Each connect asks the directory and the policy again, and a running link is asked each
   second, so a person who loses the action, or whose link is revoked on this or another gateway, is
   closed within about a second (a revoke on this gateway closes it at once). A link holds one
   connection: a new one replaces the old, and a person's links hold at most `connections_per_person`
   between them.
2. Any other key may open one `acp/1` stream whose metadata is `{"code": CODE, "label": NAME}`, and holds
   a place (`unlinked`, `unlinked_per_address` from one address) while it does. A good code binds that key
   to the person who asked for it as a new, pending link, once, and only if that person still holds the
   action and has a place left (`links_per_person`). A code used twice, one past `code_ttl` and one that was
   never issued are refused with the same words ("that code is not good"). A stream with no code is
   refused at admission, and a key that proves itself and presents nothing within `code_timeout` is closed and counted the same way. Each closes the connection, and none is audited one by one: they are
   counted against the address in the gateway's login limits, which holds the address off once it has been
   refused too often (a key without a link from it is closed after its proof, with nothing said), and
   written to the audit log as one
   `moneypenny.own_agent.refused` record per address per `refusal_window`, with a count of the rest at the
   next window.
3. A revoked key is no one's: it has the same one stream for a new code.

What an address is held off from is a key without a link, and only after its proof: a linked relay from
the same address is admitted, and a refusal of a linked key (its person lost the action) is not counted
against the address. A socket's place in `sockets_per_address` and `sockets` is given back as soon as its
proof is done, so a linked relay waits only while its address or the gateway has that many sockets still
proving. Behind a proxy the gateway is not told to read the client's address from (`client_address_header`),
every client has the proxy's address and these per-address limits count them as one; the gateway says so
in its log when it starts.

A socket that says nothing costs the gateway a task and no thread; it may hold at most
`sockets_per_address` sockets from one address and `sockets` in all (more are turned away with `429`), must send its first message and finish its proof within
`proof_timeout`, and a key without a link must have presented its code within `hello_timeout` of the socket
opening in all. The link's loop runs on a thread of its own, not on the pool the Registry routes use.

Every step is audited on `config:assistant`, and never with a code: `moneypenny.own_agent.code_created`,
`.linked`, `.refused`, `.connected`, `.disconnected`, `.confirmed`, `.listed` and `.revoked`. An audit record
that cannot be written stops a code, a link, a connect or a confirm, and a link that was bound but could not
be audited is revoked at once; a revoke, which cuts access off, goes first.

Several gateways may serve the link route over one Registry. They share the codes and the links, and a
revoke made on one reaches a connection held by another within about a second. Each proves itself with its
own key unless they share one: set `[unex] agent_link_identity` in `ai6.cfg` to one key file on all of them,
or have each relay pin the gateway it dials (`--peer`). A relay that pins one gateway's ID will refuse
another's. Keep one owner-only copy of the file on each gateway.

| Setting | Default | `[assistant.own_agent]` |
| --- | --- | --- |
| A code lasts | 300 seconds, once | `code_ttl` |
| Links a person holds at once (a revoked one frees its place) | 4 | `links_per_person` |
| Live connections a person's links hold between them | 4 | `connections_per_person` |
| The longest message on a link | 1 MiB | `frame_bytes` |
| A connection says hello within | 30 seconds | `hello_timeout` |
| A key is proved within | 5 seconds | `proof_timeout` |
| A key without a link presents its code within, after its proof; later it is closed and counted as a refusal from its address | 5 seconds | `code_timeout` |
| Sockets proving a key, per address and in all | 32 and 256 | `sockets_per_address`, `sockets` |
| Connections of keys without a link, in all and per address (an IPv6 address counts as its /48) | 64 and 2 | `unlinked`, `unlinked_per_address` |
| Refused codes of an address are audited as one record per | 60 seconds | `refusal_window` |
| A permission request their agent forwards waits | 120 seconds, then it is refused | `permission_timeout` (read by the conversation that runs on the link) |
| A quiet link is checked every | 30 seconds; three silent ones close it | `idle_ping` |
| A conversation with no turn keeps the link for | 600 seconds, or until its last socket closes; its next message opens the session again | `idle_release` |
| Permission requests of one conversation waiting for the person | 2; the next is refused | `pending_permissions` |
| Log rows one conversation on a link writes in a minute | 120; the rest of the minute is shown, not logged | `log_rows_per_minute` |
| Seconds the tool token of an agent on a link is accepted; each message of the person renews it | 900 | `token_ttl` |
| Seconds a tool token a page gives an agent a browser provider offers is accepted | 300 | `page_token_ttl` |
| Page tokens one conversation holds at once | 4; the oldest is withdrawn | `page_tokens` |
| Bytes of a tool's title and input a permission request shows | 2048, cut after | `card_input_bytes` |

Revoked links are kept for the person to see for `[registry.limits.agent_links] revoked_keep` (90 days), and a link never confirmed lapses after `pending_ttl` (a day), and
removed by the next bind after that; only links that stand count against `links`. A row of the Registry
that cannot be read counts as standing for its key and person, so it cannot be bound around.

Raising a count or a time in the table loosens the link, and the roster editor reports it as it does any
other raised bound, except for `idle_ping` and `refusal_window`, which pace; `none` removes a count. The
settings are read when a socket opens, from the gateway's loaded roster, so a socket that is not yet
accepted never reads the roster. A key that is trusted is a key kept somewhere: whoever holds the relay's
private key is that person's agent, so keep it as private as the agent's own login.

### An agent your browser provides

The web page can also find agents through the browser itself, with no relay and no command line. A
browser provider (an extension, or the browser later) announces itself on `document.acp`
([ACP in the browser](https://github.com/Boriken-Dev/coqui-acp/blob/main/docs/browser.md)); the page
treats every provider alike and names none. **Your agents** lists what the person already granted the
page (`agents()`, which never prompts) and **Ask for my agents** opens the provider's own window on a
click, naming Moneypenny's purpose and AI6's origin. The page keeps each agent's `id` and the ACP session
`id` to resume, for the signed-in person only: signing out clears them and the list of hand-added agents (an
address and a peer ID, never a PIN), so the next person on the same profile starts with none. The
identity and paired keys the desktop app's child keeps stay in their directory ([below](#agents-added-by-hand)). It takes the
agents a provider offers only from the provider's `acp:ready` announcement.

The page speaks ACP to the agent itself: `initialize`, then `session/new` with AI6's MCP as one `http`
server entry, `{"type": "http", "name": "ai6", "url": ".../v1/moneypenny/mcp", "headers":
[{"name": "Authorization", "value": "Bearer TOKEN"}]}`. The entry is sent only to an agent whose
`initialize` says `agentCapabilities.mcpCapabilities.http`; any other is offered with that reason and
answers without her tools. Her context and the page's scope go as text blocks at the head of the first
`session/prompt`, and the model and thought level by `session/set_model` and the agent's config options.
Under the token the agent is an own agent like a relay's: its tools are limited to the person's rights, its
changes stay proposals the person confirms, and each MCP call is audited.

| Route | Needs | Answers |
| --- | --- | --- |
| `POST /v1/user/assistant/mcp-tokens` | a signed-in person holding `assistant.own_agent`; body `{conversation}`, which must be theirs (another's or an unknown one is `404`) | `{id, token, expires_at, url}`: a token for that conversation, shown once, never the sign-in bearer; audited as `moneypenny.own_agent.token_minted` (the conversation and the token's `id`, never the token) |
| `DELETE /v1/user/assistant/mcp-tokens/{id}` | a signed-in person whose token it is (another's is `404`) | `{id}`; the token is refused at once; audited as `moneypenny.own_agent.token_revoked` |

A page token lasts `[assistant.own_agent] page_token_ttl` (300 seconds) and is not renewed: the page asks for
another. A conversation holds at most `page_tokens` (4); the oldest is withdrawn to make room. The page
withdraws its token when the session ends.

A connection through a provider ends with the tab: the page says so and offers the relay for work that
should outlive it. WebMCP (`document.modelContext`) is detected and named on the page when the browser has
it, and AI6's tools are not registered there. The `http` entry already gives a connected agent every tool
under a token for one conversation; a WebMCP registration would offer them to any agent the browser runs,
outside that token.

An agent a provider does not verify (`identity.verified` false) is refused by default;
`[oo.agents] unverified = true` allows it, and the page reports that as loosened.

#### Agents added by hand

A person may add an agent by its link address and its peer ID, or a PIN to pair with, over a
coqui-agentic-peer link whose key is proved in-band. An entry connects only after its key is pinned (the
peer ID the person gave, or the key a PIN pairing produced), to that key and no other; an address alone, by
hand or found on a network, is never trusted. The web page's `connect-src` is its own origin, so
`[oo.agents] origins` (default none) lists the `wss://host[:port]` origins the page may dial, and the
reverse proxy's policy must name the same; with none the page says why and offers a provider or the desktop
app. A bare `wss:` allows every host, and a `ws:` origin allows an unencrypted link: both are shown on the
page as loosened by the deployment.

The desktop app opens that link through a child program, `ai6ctl agent dial URL --peer ID`, with ACP lines
on the child's standard input and output; pairing is `ai6ctl agent pair URL`, which reads the PIN from its
standard input and prints the agent's peer ID. The proof, the pairing and the relay are the bridge's
(`coqui-acp-bridge`), so the app holds no cryptography and the child refuses any key but the pinned one
before a line reaches the app. The app finds `ai6ctl` in the file `AI6CTL` names, else beside its own
executable, and on `PATH` only when `[oo.agents] ai6ctl_from_path = true` (default false, reported as
loosened), and keeps its identity and the keys it paired in
`outer-office/agent-links` under the user's local application data (`%LOCALAPPDATA%`, `$XDG_DATA_HOME` or
`~/.local/share`), a directory only the user may read, given to the child as `AGENTIC_PEER_HOME`. The PIN
goes to the child's standard input and is not kept.

The web page dials the agent itself, with the pinned `@boriken/coqui-peer-noise` module its build stages beside
the app (no outside script). It opens one binary WebSocket to the agent, proves the pinned key (a connection
always names the key it expects, and a dial with neither a PIN nor a pinned key is refused before anything is
dialed), and speaks ACP unchanged over one `acp/1` stream of the link. The page's key is one per signed-in
person in this browser, non-extractable and kept in its IndexedDB, so a second person on the same browser
proves another key; the preview, which has no person, proves one that lasts until the page closes, and a
browser that will not keep the key refuses to dial rather than use one it cannot keep. The card shows that
key's peer ID, so an agent can be told to admit it by hand (`serve --allow`), and **Forget this browser's agent
key** deletes it: the entries and their pinned peer IDs stay, and each agent must pair again to admit the new
key. A PIN is for one try: a wrong one is used up at the agent, and the page clears the field.

The agent's side is `coqui-acp-bridge`: `pair-accept --method noise --origin <the page's origin>` (the bridge
refuses a browser whose origin it was not told) and `serve --paired`. A `wss:` agent needs a certificate the
browser accepts, and a `ws:` origin in `[oo.agents] origins` is dialed unencrypted. A browser without X25519
says so and offers a provider or the desktop app.

#### A conversation on a provider's or a hand-added agent

**Pool**, each relay and each such agent are offered when a conversation starts: the agents a provider
already granted the page (those whose identity it verified, unless `[oo.agents] unverified` allows more)
and the hand-added entries whose key is pinned. The choice is fixed for the conversation; the gateway is
told the conversation is Pool's and is never sent a message on it. The page opens the agent as above, with
the token bound to this conversation, and puts her context and the page the person is on at the head of the
first prompt. What the agent says is drawn in the conversation, its tool requests become the same cards as a
relay's (Manual asks, Plan, Auto and Full access decide by the request's kind as in the table below; a
card waits `5 minutes` and is then refused, since no gateway enforces a deadline here), and its model and
thought level are set by `session/set_config_option` or `session/set_model`. Changes it makes through AI6's
MCP are proposals on that conversation and appear in it as for a relay.

The strip above the composer is the relay's, and adds that the connection ends with the tab. The token is
withdrawn when the conversation ends (a new conversation, or the page closes; a closed tab leaves it to
lapse after `page_token_ttl`). When the connection ends, the composer is disabled and the conversation
offers **Reconnect instructions**, **Download** and **New conversation from this one**, on Pool, a relay or
another agent, but never carries the conversation on.

### A conversation on a link

A link carries one conversation at a time: while one holds its stream, a second conversation opened on the
same link answers "Your agent is busy in another conversation." and the first keeps working. The agent is
heard only for the session the conversation opened, and its tool calls, text and permission requests count
only while a message of the person's is being answered; its tool token lasts `token_ttl` from that
message and dies with the connection.

What the agent asks to do is decided by the conversation's permission mode:

| Mode | A request of kind |
| --- | --- |
| Manual | always asks the person |
| Plan | `read`, `search` and `think` are allowed; every other kind, `fetch` included, is refused |
| Auto | `read`, `search`, `think`, `fetch` and `edit` are allowed; the rest asks |
| Full access | allowed |

A request is answered with the agent's own "allow once" option. Only when the agent offers no such option
is its "allow always" taken, and then the card, and the log, say it allows the tool permanently in the
agent; an option of any other kind is never taken for an allowance, and a request with none is refused.
Plan is the mode that lets nothing leave the machine, which is why a `fetch`, a request that sends the
machine's data to an address, is not among its kinds. A mode the agent has no name for is carried by the
most restrictive mode it offers, and the mode it says it is in is shown with its options.

Through the link's tool token Moneypenny's writes are proposals the person confirms: `file_report` and
`forget_report` are filed as proposals in every scope, and `publish_page` and `unpublish_page` wait as
proposals too, beside the `propose_*` tools. `show` and `navigate` run, since the person sees them. A
turn that stays silent for `[assistant.gateway] answer_deadline` is cancelled, and a permission card's
title and input are cut to `card_input_bytes` with the person's tokens taken out; the log keeps a
card's title and kind, never the tool's input. A transcript fences each entry's text, so nothing an agent
wrote can pass for a heading.

When the link is lost, nothing is queued and she does not fall back to a pool account: the conversation
says "Your agent is not connected." and stays where it started. Stop is `session/cancel`; after a
reconnect the conversation resumes the agent's session with `session/resume`, else `session/load`, else
starts a fresh one and says so.

### Choosing where she runs

Outer Office offers the places she can run when a conversation starts: **Pool**, the default, each
connected relay by the label its person gave it, each agent a browser provider has granted the page, and
each hand-added agent whose key is pinned. Only a person who holds `assistant.own_agent` sees any of this.
The choice is fixed for the conversation. **Your agents**, in her menu, is where a person connects a relay
(it shows the command with the origin, the gateway's peer ID and the code filled in, and the code's
expiry), confirms a pending link after comparing its peer ID, lists and disconnects links behind a
confirmation, asks a browser provider for agents, and adds agents by hand. It also lists what the
deployment loosened.

On an own agent's conversation the chat adds:

- **A strip above the composer, in every layout, that cannot be closed:** "Running on your agent, LABEL.
  AI6's sandbox and usage limits do not apply, and what she reads leaves AI6 through it. AI6 still limits
  her tools to your rights and asks you to confirm every change." On a provider's or hand-added agent
  it adds that the permission modes rely on the agent asking before it acts, and that the connection
  ends with the tab.
- **A mode chooser**, **Manual** (the default), **Plan**, **Auto** and **Full access**, with the
  meaning of each in a line ([the table above](#a-conversation-on-a-link)); Full access is drawn as a warning.
- **A model and effort chooser** from what the agent offers in its session's configuration options. AI6
  holds no model list of its own for it.
- **A permission card** in Manual (and in Auto, for the kinds it asks about) with the tool's title,
  kind and input, **Allow once** and **Refuse**, and the time left. A card says **Allow permanently** when the
  agent offered only that.
- **"Proposed by your agent, outside AI6"** on each proposal that conversation makes.
- **When the link ends**, the composer is disabled and the conversation offers **Reconnect instructions**,
  **Download** (its transcript) and **New conversation from this one**, which starts a conversation on
  Pool or another agent seeded with this one's summary and her memory reads.

[Her memory tools](#her-memory) (`reports`, `read_report`, `file_report`, `forget_report`) are on her MCP
endpoint for an own agent too, so it can read what she remembers about the person and propose to keep or
forget something: on an own agent a change to memory waits for the person's Confirm in every scope. An
agent may bring tools of its own besides; those are the agent's, outside AI6's view.

### Settings of an own agent, and what is reported

Each setting has a strict default and is the person's or the operator's to weaken; a weakening is
reported where the operator edits it and, for the roster, is audited with who set it.

| Setting | Default | A value reported as a weakening |
| --- | --- | --- |
| `[assistant.own_agent]` (all rows of [the table above](#linking-it)) | each as the table gives | any bound raised above its default, `none` for a count included; `idle_ping` and `refusal_window` only pace and are never reported. A bound that cannot work (a code that lasts no time, a person who may hold no link) is refused |
| `assistant.own_agent` on `config:assistant` | held by every seeded role | none: removing it from every role turns the feature off |
| `[assistant] network` for a pool conversation | `denied`: her tools and scripts reach nothing but AI6's MCP | `limited` with hosts, and `open` ([Her scripts and the web](#her-scripts-and-the-web)) |
| `assistant_network`, `assistant_allowed_hosts` on a pool | unset: the `[assistant]` record's | a pool that sets `limited` with hosts or `open`, reported as `pool.<id>.assistant_network` and audited with who made the change |
| `[oo.agents] origins` | none: a web page dials no agent | a bare `wss:` or `ws:` (every host), or any `ws:` origin (unencrypted); the reverse proxy's `connect-src` must name the same origins |
| `[oo.agents] unverified` | `false`: an agent whose `initialize` says `identity.verified` is false is refused | `true` |
| `[oo.agents] ai6ctl_from_path` | `false`: the desktop app finds `ai6ctl` in the file `AI6CTL` names, else beside its own executable | `true`: any program of that name earlier on `PATH` then runs with the app's agent keys |

The app reads `[oo.agents]` from
`ai6.cfg`; on the web, from the public one, and `ai6 config public` keeps a number, a boolean and `origins` (when no origin holds a credential, a query or a
fragment) ([Configuration](configuration.md)).

## In the app

With `assistant = false` in the `unex` record she is not served: the profile says so
(`moneypenny: false`), the app offers no card, button or chat for her, and its Settings say she is
off and who can change that. Otherwise **Ask Moneypenny** (top right on every page, or Ctrl+Alt+I;
⌃⌘I on macOS) opens the chat:
beside the page in a wide window, over it in a narrower one, full screen on a phone. It can
be expanded into the centre (Ctrl+Alt+Shift+I) and popped out into its own window
(Ctrl+Alt+O), a native one on desktop and a browser window on the web
([below](#her-own-window-on-the-web)); every layout shows the same conversation, and the app
remembers the layout per person on each device (the app's README has the details).

The chat is drawn with the shared chat widgets of `coqui_acp_chat_ui` (the transcript, the composer
and its `/` list, the cards), the package the other Coqui chat apps use. Outer Office keeps its own
conversation and its socket, adapts each entry to the package's, and passes what is its own through
the package's renderers: her views, proposals, page and navigation cards, the folded "Sources
checked" row and her Markdown with its references. The chat's look is a preset over the package's
`ChatLook`, made from each theme's tokens, so the six themes colour it as they colour the rest of the
app. Where the chat takes the page, messages keep to a centred column and a view takes the whole
width. She answers one message at a time, so while she does the composer offers Stop and no Send or
Queue. The app's demo build
(`OO_DEMO=true`) shows a scripted sample conversation instead, labelled as one; it reaches no
network and its proposals change nothing.

The app opens a WebSocket to `/v1/user/moneypenny` and sends its access token in the first
frame. With each message it sends the page the person is on and its filters, as the page's
route (for example `app:/missions?operation_id=G&state=failed`), so "why is this one stuck?"
means something. Her links and page cards open app pages the same way
([Pages she points to](#pages-she-points-to)). Her answers, the tools she used, her
views and her proposals (with **Confirm** and **Cancel**) appear in the chat.
Conversations are kept per person (20 each, for a week) in Universal Exports' memory;
reopening one shows what was said, and with a Registry a conversation the gateway no longer holds
(after a restart) is read back from [her conversation log](#her-conversation-log). One message is
answered at a time.

While she answers, **Stop** takes the place of Send. It sends `{"type":"interrupt"}` on the
socket, which only ever reaches the person's own conversation. A message no Station has
taken up yet is simply withdrawn (a Station that was just starting on it shows nothing of
that answer and closes her harness, which from the Stop on has no tools and no Cables; a
Cable it sent before is still recorded in the audit log); otherwise Universal Exports asks the Station running her
harness to interrupt it, and that Station's handler stops the turn the way the harness
expects (a stream-json interrupt request for Claude Code, `turn/interrupt` for Codex). The
conversation then shows "You stopped Moneypenny's answer.", her harness stays up for the next
message, and she is told with that message that she was stopped. Stop with nothing being
answered does nothing.

**Images.** In a browser, a screenshot pasted anywhere in the app, or picked with **Add an
image**, goes with the next message: PNG, JPEG, WebP or GIF, told apart by their bytes, at most
`[assistant.limits] images` (4) of at most `image_bytes` (5 MiB) each. The composer shows them
as thumbnails, each with a control that takes it away. The desktop app has no clipboard or file
picker for images. The message frame carries them as `images: [{media_type, data}]`, base64;
Universal Exports checks each, keeps it once per person by its SHA-256 beside the pages
(`.images/` in `[unex.pages] dir`, for as long as her conversation log keeps the message), and
names it by digest in the conversation (`data.images` of the person's entry) and in the job. The
Station reads the bytes (`GET /v1/station/assistant/images/{sha256}`, for a conversation it
runs) and gives them to a harness whose handler takes images, in the same turn as the text; the
Claude handler sends each as an image block. A handler that takes none (Codex, Antigravity CLI,
an `acp` agent) refuses the message and says why. Any image in the conversation, the person's
or one of her drawings, opens enlarged on a click, where it pans and zooms; the person's are
read back with `GET /v1/user/moneypenny/images/{sha256}`, which answers only them.

**Reading a turn.** A finished turn leads with her answer. The tools she called are one
collapsed **Sources checked (N)** row after it, which opens to each tool's name and how many
times it ran; while she is still answering the row reads **Checking sources… (N)** where the
first call was. A refused tool, a question, a proposal and a view stay where they came, since
they ask something of the person. Above the composer a **scope chip** says what the next
message is about: by default the page the person is on (**Operation · guatiao**,
**Mission · m-7**, **Station · station-b**), which is the route sent with the message. The chip's
button removes the scope (**All accessible Operations**, no route sent), its menu pins an
Operation, and once the scope is pinned or removed a page the person moves to is offered as
**Ask about … instead** and never taken by itself; **Follow the page** goes back. With the chat
open beside or over the page there is one composer, the chat's; Overview has no Moneypenny
card of its own. Switching between the side and expanded views keeps
the draft, the scroll position and the focus.

"What needs my attention?" is answered from her `attention` tool, the same summary Overview
lists (`GET /v1/user/attention`): each item is **current**, **historical** (it happened and has
since passed, such as a refusal a later revision replaced) or **unverified** (the Station that
would say is dark), with its link, the scope checked and when, and the sources that could not
be read or are not the person's to see. She never says everything is clear while one is missing.
`[unex.timeline] attention_items` and `attention_history` bound the list and how far back a past
condition is listed.

The summary also lists the Reports still waiting for an assessment, a charge whose last turn ended
failed and a charge whose lease lapsed (`charge_failed`, `charge_lapsed`: no Station holds it), and a
harness login that needs a person (`login_needs_person`: its renewals failed, or none was added; the
item says what to run). Each opens its page: Reports on that Report, Charges on that charge, Account
Pools on that pool. A refusal item names its revision and
offers the record editor on that Station's records (Stations → Configuration), where a change is
reviewed and saved; "Why did this Station refuse its configuration?" is answered from her
`config_refusals` tool with the refusal, its revision and the Station, and she offers that editor and
changes nothing herself.

### Talking to a Run instead of her

The chat panel has a **Talking to** picker under its header: Moneypenny first, then each charge the
person holds `charge.converse` on (listed as the Charges page names them) and each Mission with a live
Run under `mission.control` (as the Missions board names them). It lists nothing the person lacks the
action for, and is absent when there is nothing to choose. Choosing a Run attaches to it in the panel,
drawn as her chat is (the same transcript and bubbles, the tool calls of a turn folded into one row,
quiet notices, the same box with Stop, which interrupts the turn for a person who holds the action;
a permission request is the shared card, answered in place, and says who answered once someone did); the
header names the Run and its Agent's codename stands in for her portrait. Her conversation stays under
it, so choosing Moneypenny again detaches from the Run, which goes on, and returns to her conversation
with the draft, the scroll and the scope as they were. A refusal from the gateway shows under the
conversation. The Charges page's Live tab and a Mission's Live Run each have **Open in chat**, which opens
the panel on that Run; the Run is read and answered nowhere else.

### Her own window on the web

**Pop out** on the web opens a browser window at the app's own address with `?oo_window=chat`,
from the click, so the browser does not take it for a pop-up nobody asked for. The window is a
second copy of the app that shows only her chat. It signs in with the session cookie the
browser already holds, so no token travels between the two pages, and the page it came from says
"Moneypenny is in her own window" with **Bring back**.

![The page, saying she is in another window](assets/outer-office/popout-page.png)

The two copies share three things:

- **The conversation.** The window asks the page for the conversation's ID and opens its own
  socket to `/v1/user/moneypenny` on it. Universal Exports sends each reply to every socket on
  the conversation, so a reply streams in the window and the page's copy has it too.
- **The draft.** Each composer's text goes to the other over a same-origin `BroadcastChannel`
  named for the person, so what was half typed in the page is in the window when it opens, and
  what is typed in the window is in the page when it closes.
- **The theme and wallpaper.** The window follows the page's as the person changes them.

![The pop-out, with the draft carried over](assets/outer-office/popout-draft.png)

![A reply in the pop-out](assets/outer-office/popout-reply.png)

Links she offers in the window open in the page. Closing the window, **Bring back** and
**Hide** tell the page, which docks the chat or hides it; a window the browser closed without
saying so is noticed when the page next takes the focus. Closing or reloading the page sends the
window away (it closes itself, else says its page is gone), and a reloaded page starts with the
chat in the page, never popped out: nothing remembers a window the browser has closed. A browser
that blocks the window leaves the chat where it was and says so in the chat until dismissed;
allow pop-ups for the page and try again. The window does not send the page's route with its
messages, so "why is this one stuck?" there means the conversation, not the page.

**Why a second copy, not the same app in another window.** Flutter's multi-view embedding can
add a view to an element of a window the page opened, and the view draws, takes pointer events
and shares state with the page. Typing does not work in it: the characters reach the browser's
hidden text-editing element in that window and never the Flutter text field (probably because
Flutter listens for text input on the page's own document; the cause was not chased). That was measured in Chrome 156 and
Edge 156 with a probe app (a field bound to one controller, shown in the page's view and in a
view added to a `window.open`ed window); the same typing in the page's own view works. The
screenshot shows the window after typing "hello" into its field: the draft stays empty.

![The multi-view probe: typed text does not reach the field](assets/outer-office/multiview-no-input.png)

Firefox was not installed on the machine that built this, so multi-view there is unmeasured;
the shipped design does not rely on it. The pop-out itself was driven only in Chrome 156, on
the preview build, where each window's conversation is its own scripted sample, so the
shared conversation (one socket per window on one conversation) is by the gateway's design and
was not watched in a browser. Clipboard and input-method composition in the pop-out were not
tried by hand.

## Her budget

She can have a budget per turn and per conversation, both in `[assistant.limits]`, in millionths of a
dollar. By default there is none: set `turn_cost_micro_usd` and `conversation_cost_micro_usd` in
`ai6.cfg` to bound them (`none` takes a bound away again). A turn past `turn_cost_micro_usd` is
interrupted and she says what it spent. A conversation past `conversation_cost_micro_usd` refuses its
next message with the same reason, and the person starts another. The harness is also given the
conversation's budget as its own cost cap, so it cannot spend past it on its own. A turn that reads a
board and answers costs cents; one that read every board has cost tens of dollars, which a bound of a
few dollars per turn would have stopped.

The cost counts what the harness reports, which includes its retries. Each report of a turn carries
the tokens and cost since the last, the conversation log keeps them with the turn, and the app's
`ready` message shows the conversation's total as `usage`. A gateway that restarts counts again from
zero.

## Her conversation log

With a Registry, Universal Exports keeps every entry of every conversation for good, as it
arrives: what the person wrote, her text, the tools she named, her views, proposals (and each
change of their status), navigation and page cards, notices and errors. Beside them the log keeps
what the app never shows: each tool call she made, with its arguments (`tool_call`), and the size,
status and time of its answer (`tool_result`). Each entry that came from her harness or her tools
names the turn that ran it: the Station, the Run, the Agent, the route (with its
pool), the pool account the harness held, the model, and the tokens the harness reported. A
failed turn that leaves nothing in either service's journal is in the log, with where it ran.

Text is kept as it was sent, since that is what an audit needs. Secrets do not reach the log:
the person's access token and her tool token are no part of an entry, and wherever either
appears in text or arguments it is replaced with `[redacted]`. A writer of its own stores
entries in order, so a conversation never waits on the Registry. It keeps 90 days and 1 GiB in
all (`[assistant.gateway] log_age`, `log_bytes`; `none` keeps everything), trimmed every hour
(`log_prune_every`); an entry past `[registry.limits.assistant_log] entry_bytes` (1 MiB) is kept
without its data, its text cut, and says how large it was. A stopping gateway (Ctrl-C, or SIGTERM
on unix) waits up to 10 seconds (`log_flush_timeout`; `none` waits for all of it) for what is
still queued, and logs how many entries were left if it gives up.

A conversation the gateway no longer holds is rebuilt from the log when its person opens it:
what the app shows, within the usual bounds, and the Station, Run and route of its
last turn, so the next message resumes there. A proposal that was still waiting shows as expired.

Each Run of hers also has its [context](missions.md#run-context): her harness's own
record of the Run, filed by the Station after each turn and when the harness closes.

- `GET /v1/user/assistant/conversations` lists the person's own conversations in the log
  (`{"conversations": [{conversation, person, first_at, last_at, entries, bytes}]}`, newest
  first); `?person=ID` lists another person's and `?everyone=true` everyone's.
- `GET /v1/user/assistant/conversations/{id}/log` answers `{conversation, person, entries}`.
- `GET /v1/user/assistant/conversations/{id}/context` answers `{conversation, person, contexts}`,
  each context as [the Run context route](missions.md#run-context) gives it.

A person reads their own freely. Another person's needs `audit.read` and `run.context` on
`config:assistant`, and each read is audited before anything is read (`assistant.log.list`,
`assistant.log.read`, `assistant.context.read`, resource `config:assistant`, target the person
and the conversation). Without them another person's conversation answers `404`, as one that is
not there does.

In the app, her menu's **Conversation log** shows the conversation open in the chat as the log
keeps it, each entry with the turn that ran it and each tool call folded, and its Context tab
shows her harnesses' contexts. **Logged conversations** lists the person's own, or another
person's or everyone's for someone who holds both actions.

## Settings

| Setting | Default | Where |
| --- | --- | --- |
| The Agent she is | `moneypenny` | the `unex` record's `assistant_agent` ([Configuration](configuration.md)) |
| Serve her at all | yes | the `unex` record's `assistant` |
| The bounds of her views | [Views she shows](#views-she-shows) | `[assistant.views]` |
| What a job and a report may hold | 32 KiB a message, 64 events a report, and so on | `[assistant.limits]` ([Moneypenny's limits](configuration.md#moneypennys-limits)) |
| Conversations kept | 20 a person, 2,000 in all, 7 days | `[assistant.gateway]` `conversations_per_person`, `conversations`, `conversation_age` |
| Tool token lifetime | 1 hour, and past it for a turn already running while its Station is heard from | `[assistant.gateway] token_ttl` |
| Time for a Station to take a message | 60 seconds | `[assistant.gateway] answer_timeout` |
| Links to a person's own agent | 4 a person; a code lasts 5 minutes and one use | `[assistant.own_agent]` ([Your own agent](#your-own-agent)) |
| Tool calls per conversation | 120 a minute | `[assistant.gateway] tool_calls_per_minute` |
| Conversations of one person with a running harness or an answer pending | 2 (the least recently used idle harness is closed to make room) | `[assistant.gateway] live_per_person` |
| How long an answer may go without word from its Station | 10 minutes, then it is given up | `[assistant.gateway] answer_deadline` |
| Conversations' size | 1 MiB per conversation, 4 MiB per person (oldest views go first); the app is sent the newest 100 entries | `[assistant.gateway]` `conversation_bytes`, `person_bytes`, `ready_entries` |
| Her conversation log | 90 days and 1 GiB in all, trimmed every hour; 1 MiB an entry | `[assistant.gateway]` `log_age`, `log_bytes`, `log_prune_every`; `[registry.limits.assistant_log] entry_bytes` |
| Her Runs' contexts | 8 MiB each, its newest part kept; 2,000 kept | `[registry.limits.contexts]` `context_bytes`, `records` |
| Her memory | 256 KiB a memory, 1,024 memories and 8 MiB a person, 8 prior revisions, 50 Reports a search | `[registry.limits.reports]` `knowledge_text_bytes`, `scope_entries`, `scope_bytes`, `versions`, `search_results` ([Configuration](configuration.md#limits)) |
| Her memory's summaries in a new harness | 8 KiB, and no more than the job's context leaves | `[assistant.gateway] memory_context_bytes` |
| Assistant Runs on one Station | 4 running or starting; closed after 10 idle minutes | `[assistant.desk]` `live`, `idle` |
| A clone of one of her repositories | 120 seconds and 512 MiB, then given up and removed | `[assistant.desk]` `clone_timeout`, `clone_bytes` |
| What one save of her work commits | 16 MiB; past it nothing is saved and she is told | `[assistant.desk] save_bytes` |
| Personal repositories | none: no workspace | `[assistant] personal_repo` in the `assistant` record |
| Shared repositories | none | `[assistant.shared.<group>]`, `[assistant.org]` (`write = false`) |
| Run on an elevated Station | no | `[assistant] allow_elevated` |
| Run beside Missions on the Station's own host | no | `[assistant] allow_beside_local_missions` |
| Interpreters her scripts may run | `python3`, in the harness's sandbox | `[assistant] interpreters` |
| Hosts her web tools and scripts reach | none (`denied`) | `[assistant] network`, `allowed_hosts`; a pool's `assistant_network`, `assistant_allowed_hosts` |
| Scripts where the harness has no sandbox | none | `[assistant] unsandboxed_scripts` |
| Skills | none | `[assistant] skills`, each `overlay/skill` |
| Narrower scripts, network and skills for a group or a person | none | `[assistant.group.<group>]`, `[assistant.person.<id>]` |
| Load a skill that grants tools, registers hooks or runs commands | no | `[assistant] skills_allow_tools` |
