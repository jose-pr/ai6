# `ai6ctl` — command header

Reference for the `ai6ctl` binary: every command, its inputs, output contract and
gotchas, so it can be scripted without reading the source. Development documentation
lives at <https://github.com/jose-pr/ai6>.

## Build

No Cargo features. MSRV: Rust 1.89. Depends on clap, reqwest (rustls), tokio-tungstenite, tokio-rustls, serde and Tokio, and, for `liaison loopback`, `coqui-a2a` and the `agentic-peer` link crates, and for `agent dial` and `agent pair`, `coqui-acp-bridge`.
The crate has no library target.

## Commands

All commands accept `--server <ORIGIN>` (env `UNEX_URL`), `--config <PATH>`, `--ca-file <PATH>`
(env `UNEX_CA_FILE`) and `--timeout <SECONDS>`
(default 5, fractions allowed, `0` for no limit: the time one HTTP request may take). The origin
is `--server`, else `UNEX_URL`, else `[unex] url` of the `ai6.cfg` the `ai6` command would read
(`--config`, `AI6_CONFIG`, the user's then the system's configuration directory; nothing else
of it but `ca_file` is read), else `http://127.0.0.1:7082`. The origin must have no credentials or path; HTTP is accepted
only for loopback, HTTPS is required elsewhere. Redirects are not followed. The public roots are
trusted, and besides them the PEM authorities of `--ca-file`, else `UNEX_CA_FILE`, else `[unex]
ca_file` of that `ai6.cfg`; a file that cannot be read or holds no usable certificate is refused
before any request, naming the path. An `ai6.cfg` that cannot be read when `--server` gave the
origin leaves the public roots alone.

- `ai6ctl health` checks `GET /health` and prints `Universal Exports is healthy`.
- `ai6ctl stations` lists visible Station health, HQS status, running/capacity, roles,
  authorized Operations and last check-in from `GET /v1/stations`, then the host's
  resources: header `STATION\tHEALTH\tHQS\tRUNNING/CAPACITY\tROLES\tOPERATIONS\tSEEN_UNIX\t
  CPU_PERCENT\tCPUS\tLOAD_1M\tMEM_FREE_MB\tMEM_TOTAL_MB\tSAMPLED_UNIX` (one line, no
  spaces); a figure the Station did not report prints `unknown`.
- `ai6ctl stations pair [--station ID]` manages a Station's peer-pairing desk through Universal
  Exports. The default target is Headquarters. Requires `station.enroll`.
  `invite` prints a one-use link by default. `pin [--clear]` shows or withdraws a PIN.
  `pending` shows pairing status and PIN slots, and `pending CODE` inspects a device joiner.
  Use `approve CODE` or `deny CODE` after inspection, or `submit [SLOT] PIN` for a PIN slot.
- `ai6ctl station <STATION_ID>` prints one visible Station row (no header); exit `1` if absent.
- `ai6ctl agents --operation <OPERATION_ID>` prints `GET /v1/user/operations/{id}/agents`
  as tab-separated `AGENT POSTED DONE FAILED BLOWN ABANDONED STALLED LOST QUARANTINED BUDGET_STOPS
  GREEN_INK_REJECTED LAST_MISSION_UNIX MODEL RETIREMENT CLEARANCE PROMOTION HOLDS` (one header line):
  counts in that Operation (`LOST`: Runs lost with their Station or runner, never
  failures), `QUARANTINED` adding quarantines of every Operation, `LAST_MISSION_UNIX` `-`
  before any, `MODEL` the current occupant (`default` for the handler's own, `-` before any
  record), `RETIREMENT` `status:YYYY-MM-DD` (`retiring`, `desk_duty`, `retired`) or `-`,
  `CLEARANCE` the clearance it works at there (`field(configured:desk)` when a grant moved it,
  `-` unknown) and `PROMOTION` `REQUEST_ID:AGENT:CLEARANCE@OPERATION` while M's promotion
  request waits for green ink, else `-`. A refusal names `agent.read`.
- `HOLDS` of `ai6ctl agents` lists the holds that keep the Agent (`agent`) or a route
  (`HANDLER/MODEL/POOL`, `-` unset) out of use, each `WHAT:BY`, comma-separated; `-` for none. A
  route hold needs `roster.read` to be shown. `ai6ctl agents lift <AGENT> [--handler H [--model M]
  [--pool P]] --operation <ID>` deletes `.../agents/{agent}/hold` (the whole Agent's hold, or that
  route's) and prints `AGENT: hold by WHO lifted in ID: REASON` (`404`, no such hold, exits 1);
  needs `agent.configure`, audited as `agent.hold.lifted`.
- `ai6ctl models` prints `GET /v1/user/models` as one block per account or route (`STATION SOURCE (HANDLER)`,
  a `token cap:` line when it has one) with a line each for `models`, `efforts`, `modes`, `config` and `sessions`:
  `known: ...` with the ids, `unknown: <the handler's reason>` or `not supported`. Needs `roster.read`.
- `ai6ctl agents scorecard --operation <ID> [--window-days N] [--show JUDGMENT]` prints
  `GET .../agents/scorecard` as a `#` line (the window and small-sample line) and tab-separated
  `AGENT ROUTE JUDGED FAILURE_RATE SAMPLE` then one column per judgment (`DONE FAILED BLOWN STALLED
  WAITING_ON_PERSON BUDGET_STOP PARKED LOST HANDED_OFF WITHDRAWN RUNNING UNRECORDED`) and
  `REFUSED_TOOLS TOKENS COST_USD WALL_SECS`: per Agent (`ROUTE` `all`), per route (`HANDLER MODEL
  POOL`) and per model (`AGENT` `(model)`). `SAMPLE` is `SMALL` under the Operation's line. `--show`
  adds one line per run behind that judgment (`MISSION`, `RUN`). Needs `agent.read` and
  `roster.read`.
- `ai6ctl agents lower <AGENT> <CLEARANCE> --reason <TEXT> [--expires-in-secs N] --operation
  <ID>` puts `.../agents/{agent}/clearance` and prints `AGENT: held at CLEARANCE in ID`;
  `ai6ctl agents restore <AGENT> --operation <ID>` deletes it and prints `AGENT: grant to
  CLEARANCE removed; configured clearance applies in ID` (404, no grant, exits 1). Both need
  `agent.configure`. Raising a clearance is signing M's promotion request with `ai6ctl
  green-ink approve` (which then also needs `agent.configure`).
- `ai6ctl agent-roles --operation <OPERATION_ID>` lists role purpose, policy and whether
  the Operation overrides the Station definition (`agent.read` on that Operation). The
  Operation ID is encoded as one URL path segment.
- `ai6ctl pages list` prints `GET /v1/user/pages` as tab-separated `ID KIND BYTES EXPIRES_UNIX
  TITLE SHARED_BY` (`EXPIRES_UNIX` is `remembered` without an expiry; `SHARED_BY` is `-` for
  your own pages, else whose the shared page is);
  `pages open <ID> [--network none|own]` prints the address with a hand-off that
  `POST /v1/user/pages/{id}/open` gives (single-use, seconds long: open it at once in a browser);
  `pages remember <ID>` and `pages forget <ID>`
  post `.../remember`; `pages share <ID> [SUBJECT...]` puts `.../shares` (`person:`, `group:`,
  `account:`, `compartment:` or `operation:` and an ID; none shares with nobody) and prints
  `ID: shared with SUBJECT...` or `ID: shared with nobody`; `pages public <ID> on|off` puts
  `.../public` and prints `ID: public at URL` or `ID: no public link`; `pages rm <ID>` deletes. The ID is encoded as one path segment; 404 reads "no such page of yours" (another
  person's page too); a refusal with a reason prints the gateway's reason.
- `ai6ctl pools --operation <OPERATION_ID>` prints `GET /v1/user/operations/{id}/pools`
  as tab-separated `POOL ACCOUNT KIND RUNS WINDOWS READ_UNIX LIMITED_UNTIL_UNIX TOKENS_TODAY` (`READ_UNIX`: when the newest window was last read):
  `RUNS` is `active/max_concurrent` (or the count without a limit), `WINDOWS`
  `name=42.5%` per window (`name=?` without a figure) or `-`, `LIMITED_UNTIL_UNIX` `-`
  unless in the future; `RUNS` counts other Operations' Runs too. A refusal names
  `pool.read`.
- `ai6ctl pools usage <POOL> <ACCOUNT> --operation <OPERATION_ID>` posts `.../pools/{pool}/{account}/usage`, which asks a
  Station holding the account to read its usage from its provider now (a reading made a moment ago is reused), and prints the
  account's row and a `usage:` line (`read`, `reading from Ns ago`, `not read: why`, or that no Station has answered yet);
  403 names `pool.read`, 404 an account not declared for the Operation.
- `ai6ctl pools --assistant` gets `/v1/user/assistant/pools`, the board of accounts no Operation draws
  from (Moneypenny's routes), printed as `pools` is; `ai6ctl pools clear-limit <POOL> <ACCOUNT>
  --assistant` posts `/v1/user/assistant/pools/{pool}/{account}/clear-limit`. 403 names `config.read` or
  `config.manage` on `config:assistant`; 404 an account an Operation declares.
- `ai6ctl pools clear-limit <POOL> <ACCOUNT> --operation <OPERATION_ID>` posts
  `.../pools/{pool}/{account}/clear-limit` and prints `pool/account: limit cleared`; 403 names
  `pool.manage`, 404 an account not declared for the Operation.
- `ai6ctl pools add-station|remove-station <POOL> <ACCOUNT> <STATION> --operation <ID>` and
  `ai6ctl pools remove-login <POOL> <ACCOUNT> --operation <ID> [--sign-out]` change which Stations hold
  an account's sealed login, or forget it, through `.../pools/{pool}/{account}/login[/stations[/{station}]]`
  (`pool.manage`, audited first; 404 for an account not declared for the Operation or one that holds no
  login). A change that needs a Station holding the login is queued (202) and made at its next
  check-in. `ai6ctl pools` also lists the logins' standing after the table: Stations, end, renewal,
  lease holder, last result, changes waiting and what a person must run.
- `ai6ctl login --name NAME [--password-file FILE] [--recovery] [--output FILE]` signs in at `POST /v1/auth/login` and
  prints the token (the only thing on standard output). The password is `UNEX_PASSWORD`, the file's first line or the
  first line of standard input; on a `202` it asks for a code (`UNEX_CODE`, else the next line; `--recovery`
  presents a recovery code). `ai6ctl factors status|enrol|confirm CODE|reset PERSON` use `/v1/user/factors` and
  `DELETE /v1/user/access/factors/{person}` (`account.manage`); `enrol` prints the provisioning link and the
  recovery codes once.
- `ai6ctl missions [--operation <ID> [--subtree]]` lists visible Missions as `STATION MISSION
  RUNS NAME UID`: `MISSION` the handle (the ID when the gateway gives none), `NAME` the name
  beside it (`-` before a Station published one; an issue's title, as data) and `UID` the
  Mission's ID; `--operation` asks the gateway for that Operation's (`GET
  /v1/missions?operation=`), and `--subtree` also for every Operation under it
  (`&subtree=true`).
- Wherever a command takes a Mission (`<MISSION_ID>`, `<MISSION>`, `--mission`), it takes its UID
  or any handle it had, compared without case; the gateway looks it up (`GET
  /v1/missions?mission=`), so a handle from before a rename still finds it.
- `ai6ctl missions verdict <MISSION> <confirmed|disputed|failed-verification> [--note <TEXT>]
  [--operation <ID>]` (`mission.verify`) posts `.../verdict` and prints `MISSION run N: VERDICT by
  PERSON`; a refusal prints the gateway's words. `ai6ctl mission <ID>` also prints a `VERDICT` line under
  a run and, from the Mission's detail, a `FINAL REPORT`, the latest run's `DELIVERABLES` and its
  `EVIDENCE` (`DELIVERABLE RESULT DETAIL`).
- `ai6ctl missions probe <MISSION> [--wait <SECS>] [--operation <ID>]` (`mission.verify`, default wait
  60 s) posts `.../probe`, waits for the Station to answer (`probe_requested` clears in the Mission's
  detail) and prints the findings made since; at the end of the wait it says the Station has not
  answered. `ai6ctl missions verify <MISSION> <done|redispatch|failed> --reason <TEXT> [--amend <TEXT>]
  [--operation <ID>]` posts `.../verify` and prints `MISSION run N: DECISION by PERSON`; `--reason` is
  required, `--amend` only with `redispatch`; a `RECOMMENDED` line shows what an Operation charge at `desk` clearance advises. `ai6ctl missions create` takes `--deliverable KIND[:TARGET]`,
  repeatable.
- `ai6ctl reports show ID -o md` prints a Report's Markdown document; `reports export DIR (--scope|--words|...)` writes each
  Report the listing names as `DIR/KIND/ID.md` (Reports listed by their markings alone are counted, not written);
  `reports import FILE|DIR... [--dry-run]` and `apply -f FILE.md|DIR` post documents to `/v1/reports/import` and print
  `ID CHANGE TITLE`, stopping at the first the gateway refuses.
- `ai6ctl reports file|list|show|clearance` use the gateway's `/v1/reports` routes (see its page); `file` takes
  `--summary` and `--topics` (a known `--kind`: memory, tradecraft, rule or contact stands, or waits), `list` takes
  `--words`, `--topics`, `--title` and `--kind` to search, `revise ID --revision N`, `forget ID` and `versions ID`
  write, forget or retire, and read what a known Report held; `assess` takes `accepted`;
  `ai6ctl reports assess <REPORT> <mission|duplicate|related|no_action|awaiting|later|decision>
  --reason <TEXT> [--of <WHAT>] [--mission <ID>] [--question <TEXT>] [--ask <WHO>] [--via <MARK>]
  [--condition <TEXT>] [--wait-seconds <N>] [--credibility <1-6>] [--priority <P>] [--likelihood <WORDS>
  --confidence <high|moderate|low>]` (`mission.control` on the Operation, and reading the Report) puts
  `.../assessment` and prints `ID STATE VERDICT`. It assesses an open Report the Operation's charge has
  not (an Operation with no charge holds its Reports for this); `--of` is required for duplicate and
  related, `--question` for awaiting and decision, `--wait-seconds` for awaiting; a refusal prints the
  gateway's words and exits `1`. `ai6ctl reports reopen <REPORT> --reason <TEXT>` posts `.../reopen`
  and prints `ID STATE`; `ai6ctl reports source <KEY>` prints a source's reliability and tally, then
  the closed Reports behind it as `reports list` does.
- `ai6ctl missions rename <MISSION> <HANDLE> [--operation <ID>]` (`mission.control`) posts
  `.../missions/{mission}/rename` and prints `UID: OLD is now NEW`; a refusal prints the
  gateway's words and exits `1`. The Operation is looked up when not given.
- `ai6ctl missions delete <MISSION> [--operation <ID>] [--if-revision N]` (`mission.delete`) sends `DELETE
  .../missions/{mission}` (the Operation is looked up when not given) and prints `deleted HANDLE: KIND=N ...`;
  `ai6ctl missions delete --operation O --state done|failed [--no-runs] [--yes]` gets `/v1/missions/search`,
  prints `would delete<TAB>HANDLE<TAB>N runs<TAB>TITLE` per match (`--no-runs`: only those with no Run record) and
  deletes nothing without `--yes`; with it each is deleted on its own, one refused is reported on stderr and
  the command exits `1` after the rest. `ai6ctl runs delete <RUN> [--if-revision N]` (`run.delete`) sends
  `DELETE /v1/user/runs/{run}`.
- `ai6ctl missions purge --operation O [--dry-run] [--yes]` posts `{"dry_run": ...}` to `.../missions/purge` and prints
  `would delete<TAB>HANDLE<TAB>UID` per Mission the Operation's retention makes due, or with `--yes` `deleted HANDLE: ...`
  per Mission (a refused one on stderr, exit `1`); `--dry-run` and `--yes` conflict.
- `ai6ctl missions search [--operation O] [--agent A] [--state new|held|claimed|done|failed]
  [--handle H] [--ticket K] [--text WORDS] [--limit N]` gets `/v1/missions/search` and prints
  `HANDLE<TAB>STATE<TAB>OPERATION<TAB>TITLE` per Mission, then a line saying more matched.
- `ai6ctl missions backfill --operation ID` posts to `/v1/user/operations/ID/missions/backfill`
  under `mission.control` on that Operation. It prints counts for scanned Missions, new Reports,
  added links and unfilled records, followed by each unfilled Mission, Report and reason.
- `ai6ctl missions create --operation <ID> --title <T> --prompt <P> [--agent A] [--role R]
  [--tag T]... [--station S]... [--handle H | --issue TRACKER:ITEM | --create-issue TRACKER [--issue-title T]
  [--issue-body B]]` (`mission.create`; `--create-issue` also `issue.create`) posts
  `.../operations/{op}/missions` and prints `HANDLE (UID) queued`, or for `--create-issue`
  `waiting for its ticket: issue proposal ID`. `--issue` that is not `TRACKER:ITEM` is refused
  before anything is sent.
- `ai6ctl operations` reads `GET /v1/user/profile` and prints `OPERATION\tACTIONS`, each
  Operation indented two spaces under its `parent` (the nearest one the person may read; a
  hidden ancestor is never named), roots and siblings in ID order.
- `ai6ctl operations show <ID> [--effective]` prints `operation`, `parent` (`-` for none) and
  `actions`; `--effective` also reads `GET /v1/user/roster/operation/{id}/effective` (needs
  `roster.read`) and prints `lineage` (`A > B`), `inherit` and each written key as
  `key = <JSON value>\town` or `\tfrom <Operation>`. An Operation not in the profile is an
  error.
- `ai6ctl access show [--operation X]` prints the policy (`GET /v1/user/access` or the
  Operation's): `revision`, `role`, `rule N`, `delegable`, `chief stored`, `chief host` (and
  `inherited`, `binding`, `orphaned` for an Operation). `access role set NAME --actions a,b
  [--description T] [--operation X]` and `access role remove NAME` read the revision, then write
  with it. `access rules export FILE [-o cfg|toml|json|yaml]` writes the `revision` and the rules in the
  format `-o` names, else the one FILE's extension names; `access
  rules import FILE` reads FILE in the format its extension names and sends the whole list under that revision and fails when the policy changed
  since. `access sign-in show`, `access sign-in set [--provider ID] [--config FILE.json] [--revision R]` and
  `access sign-in clear [--revision R]` (R is sent as it is, so a change since is a `409`; without it the current one is read) read and change which methods a sign-in may use (`/v1/user/access/sign-in`,
  `access.manage` at `config:access`; a key holding it still works when the policy offers no
  sign-in). `access delegable set a,b`, `access chief set SUBJECT…` (chief only) and `access check
  SUBJECT ACTION RESOURCE` (prints `allowed|denied`, tier, rule and role). A refusal prints the
  gateway's reason and exits `1`.
- `ai6ctl overlays list|show NAME` (the overlay records with each Station's held digest, skills, `bin/` and Python: `/v1/user/roster/overlays` and `/v1/user/overlays`) and `ai6ctl mcp list|show NAME|tools NAME [--station ID]` (`/v1/user/roster/mcps`; `tools` is `POST /v1/user/mcp/{name}/tools`, the server's words printed with control characters replaced).
- `ai6ctl keys create --scope ACTION@SCOPE... [--expires 30d|never] [--name N] [--output FILE]`, `list [--all]` and `revoke ID` use `/v1/user/keys`; a created key's value is the only thing on standard output (or a new mode-600 file), shown once.
- `ai6ctl accounts [list]`, `create NAME [--groups g,h]`, `disable NAME`, `enable NAME`, `groups
  NAME g,h` and `reset-password NAME` use `/v1/user/accounts`; a generated password is printed
  once as `password\t…`, to stdout only. Accounts are never deleted through the API.
- `ai6ctl accounts pins NAME [--add PIN] [--remove PIN] [--map-add field=value] [--map-remove field=value]` shows an account's
  certificate pins and explicit map (`pin\t…`, `map\tfield=value`, `max\tN`), or changes them, removing first and then adding
  (`/v1/user/accounts/{name}/pins`, `account.manage`).
- `ai6ctl mission <MISSION_ID> [--operation <ID>]` shows a Mission (the `missions` row), its
  runs (`RUN STATUS ROUTE`, `RUN` the run's handle, else its UID) and its Runs
  (`RUN STATE REASON SEQUENCE EXPOSURE`; `REASON` is the lifecycle reason the Station
  published, such as `permission-denied`, or `-`); `--operation` disambiguates a Mission ID
  used by several Operations.
- `ai6ctl runs [--operation <ID>] [--mission <ID>] [--state <STATE>]` filters the
  authorized `GET /v1/board` response.
- `ai6ctl ledger context <MISSION_ID> --operation <ID> [--full]` prints the Run ledger's current context (a `summary	...` line when the ledger has a compaction summary, then the lines after it), `--full` every line; `ai6ctl ledger export <MISSION_ID> --operation <ID> -o <FILE>` writes the history file (the file must not exist). Needs `run.context` on the Operation.
- `ai6ctl run <RUN_ID>` prints one Run and, from the Mission's detail, its starts.
- `ai6ctl mission <ID>` prints a `START` line per start of each run, under it: `AT HANDLER STATION HISTORY
  PROMPT_CHARS PROMPT_SHA256 PROMPT` (`HISTORY` is `fresh`, `resumed PROVIDER_ID` or `hand-off RUN`; `PROMPT` is
  the excerpt, as data).

Run listings end with an `EXPOSURE` column: the untrusted input the Run read,
comma separated, or `-`. A Run state is free text from the board and includes
`queued`, `parked`, `quarantined` and `abandoned`.

Mission lists include only Missions with a Run registered at the gateway.

- `ai6ctl missions --compartment <ID>` keeps what that compartment covers;
  `ai6ctl missions products <MISSION_ID>` prints a Mission's outcome, CX report and refs.

### Records

The records of the configuration provider (`docs/configuration.md`), through the gateway's
`/v1/user/roster/{kind}` and `/v1/user/resources` routes. A KIND is a family's name or its
plural (`charge`, `agents`); every verb takes `--station ID` for a Station's own records.

- `ai6ctl api-resources` prints `KIND ROUTE READ MANAGE RESOURCE STATION SINGLETON LIVE ALLOWED`,
  one line per kind the gateway serves; ALLOWED is the actions you hold.
- `ai6ctl get KIND [KEY] [FIELD] [-o cfg|toml|json|yaml] [--revisions]` prints the records as a
  document `apply` reads (`[kind.KEY]` tables), or FIELD (dotted) of one record: a string or
  number on a line, a table or list in the format. `--revisions` prints `KEY<TAB>REVISION`.
  A singleton's key is `settings`.
- `ai6ctl apply -f FILE|DIR|- ... [--format toml|json|yaml] [--dry-run] [-y] [--station ID]`
  reads every document (a directory's, but `ai6.cfg`; `-` is standard input named `stdin.cfg`)
  with `ai6::config::parse_document`, sends them to `POST /v1/user/resources/apply` and prints
  `KIND/KEY created|changed|unchanged` (`would be` for a dry run), then `revision` and each
  `weakening`. All or none; exit 1 with `refused: REASON` when the configuration they would
  leave is not acceptable. A record that loosens what is in force is held: the weakenings are
  printed and the command asks `Store them? [y/N]` on a terminal, else refuses unless `-y`.
- `ai6ctl set KIND KEY FIELD=VALUE ...` changes fields of the stored record (made when there is
  none), a dotted FIELD for a nested table. VALUE is read as the field's type in the kind's
  `/schema` (`4`, `true`, `a,b` or JSON for a list, JSON for a table, `none` for an unbounded
  limit); a kind with no schema yet reads a number or `true`/`false` as written and anything
  else, a codename like `007` included, as text; a JSON string (`'"3"'`) forces text. A field the schema does not have is refused,
  listing the fields.
- `ai6ctl unset KIND KEY FIELD` removes a field so it has its default. `ai6ctl edit KIND KEY
  [-o cfg|toml|json|yaml]` writes the record to a temporary file, runs `$EDITOR` (else `$VISUAL`)
  on it and stores what it holds, or prints `unchanged`; the document must hold that one record.
- `set`, `unset` and `edit` write against the revision they read (`If-Match`) or `--if-revision
  REV`; a record changed meanwhile is refused (`the record changed meanwhile and is at revision
  X`). `ai6ctl delete KIND KEY [--force] [--if-revision REV]` is refused while other records
  name it, listing them; `--force` removes it and the audit record says what named it.
- Every write prints `KIND/KEY configured|deleted`, `revision` (the configuration revision) and
  any `weakening`. A person without the kind's action is refused naming the family
  (`the charge family needs config.manage on config:charge`).

### Compartments

- `ai6ctl reviews show --operation OP MISSION` prints each gate's review: `GATE POLICY STATUS iteration round sent back turns tokens`, then `why`, each seat (`seat N AGENT weight W [veto] MODEL`), each vote (`ITERATION.ROUND AGENT VOTE weight W MODEL REASONS`) and an overrule. `ai6ctl reviews overrule --operation OP MISSION [--gate output|plan] --decision pass|redo|refuse --reason TEXT` needs `mission.review`.
- `ai6ctl compartments` lists what the person may read: `COMPARTMENT ACTIONS COVERS READ_IN`.
- `ai6ctl compartments show <ID>`.
- `ai6ctl compartments set <ID> [--description TEXT] [--actions a,b] [--min-clearance LEVEL]
  [--max-fanout N|none]` makes one or changes it; what is not named stays.
- `ai6ctl compartments cover <ID> operation:<ID>|mission:<ID> [--no-propagate]`, `uncover`.
- `ai6ctl compartments read-in <ID> <SUBJECT> [--no-propagate]`, `read-out`.
- `ai6ctl compartments remove <ID>`.

A refusal prints the gateway's reason and exits 1.

### Controls

Each control needs `mission.control` on the Mission's Operation. It posts
`POST /v1/user/operations/{operation}/missions/{mission}/actions`, then polls the
control's status route every `--poll-interval` (0.5 s) until the Station reports or `--wait` runs out.

- `ai6ctl mission cancel <MISSION_ID>` stops the live Run, if any, and abandons the
  Mission; one no Station has taken yet is withdrawn, and one that already ended stays as it is, and
  the control comes back `applied`.
- `ai6ctl mission retry <MISSION_ID> [--agent <CODENAME>]` queues a stalled or finished
  Mission again as a new run, for `--agent` when given, else for the Agent the roster gives
  it now.
- `ai6ctl mission withdraw <MISSION_ID> [--note <TEXT>] [--operation <ID>]` posts
  `POST /v1/user/operations/{operation}/missions/{mission}/withdraw` and prints
  `MISSION STATE REASON`: a Mission whose brief is queued or held is filed as failed with who
  withdrew it and the note. HTTP 404 (none queued or held) and 409 (a Station took it, or it ended:
  use `mission cancel`) fail the command with that said.
- `ai6ctl mission settle <MISSION_ID> --reason <TEXT> [--operation <ID>]` files a claimed Mission's brief
  as failed with the reason when its Station no longer answers (HTTP 409 otherwise: use
  `mission cancel`); prints `MISSION STATION STATE`.
- `ai6ctl station queue list <STATION>` prints the Missions waiting in that Station's own queue
  (`MISSION OPERATION STATE FAILURES RETRY_IN AGENT WAITING`, as it last checked in);
  `ai6ctl station queue drop|reload <STATION> <ENTRY> [control options]` ask the Station to end an
  entry (a Mission waiting to start fails with a reason, one waiting to resume is abandoned) or to
  clear its retry wait, and print the control's outcome as `mission cancel` does.
- `ai6ctl sleeper list <OPERATION>` prints `SLEEPER TRIGGER ENABLED AUTHORIZATION NEXT LAST LAST_MISSION LAST_STATE`
  (`mission.read`). `ai6ctl sleeper authorize|revoke|disable|enable <OPERATION> <NAME>` and `ai6ctl sleeper fire
  <OPERATION> <NAME> [--supersede]` print `SLEEPER STATE WINDOW` (`mission.control`): authorize approves the roster's
  current definition, revoke withdraws it, disable and enable stop and resume it, fire runs it now outside
  its schedule. A refusal prints the gateway's words (409 for an unauthorized or edited Sleeper, or a standing one
  whose Run is in flight without `--supersede`).
- `ai6ctl mission resume <MISSION_ID> [--message <TEXT>]` resumes a parked, blocked or
  stalled Mission now, sending `--message` to the Agent.
- `ai6ctl charge acknowledge <SCOPE>` posts to `/v1/user/charges/{scope}/acknowledge` and prints `CHARGE	ACKNOWLEDGED` and the scope; exit 1 on a refusal.
- `ai6ctl charge wake <SCOPE>` (also `charges wake`) posts to `/v1/user/charges/{scope}/wake` and prints `CHARGE	WAKE` and `SCOPE<TAB>STATE`, `STATE` being `requested`, `pending` or `running`; exit 1 on a refusal.
- `ai6ctl charge attach <SCOPE> [OPTIONS]` and `ai6ctl mission attach <MISSION_ID> [--operation <ID>] [OPTIONS]`
  (`OPTIONS`: `--after <SEQ>`, `--connect-timeout <SECONDS>`, `--hello-timeout <SECONDS>`, `--leave-wait <SECONDS>`) attach to a live Run through the gateway's `GET /v1/socket/attach` WebSocket: a charge's
  standing Run (`SCOPE` is `m`, `operation:CODENAME` or `station:ID`; needs `charge.converse` on it) or a
  Mission's live Run (needs `mission.control` on its Operation; the Operation is looked up when not
  given, as for `mission cancel`). The Run's history is replayed, then what it shows follows, one
  line each on standard output: `attached as CLIENT` first, then `[SEQ] KIND: TEXT` (`SEQ` is `-` for a frame
  meant for this client alone). `KIND` is `text`, `tool`, `plan` or `completed` for what the Agent does
  (a tool call or a plan is shown as such), else `prompt from WHO`, `turn begun|ended by WHO`,
  `permission N: TOOL (DETAIL) options: ID (LABEL), ...`, `answered N by WHO: OPTION`, `PERSON attached|detached`,
  `interrupted by WHO`, `ready: busy B, attached N, last SEQ` (the replay is over), `closed: REASON`
  and `error: REASON`; a kind not known prints as `KIND: DATA`. Newlines in text show as `
`. `--after SEQ`
  replays only frames after that number. `--connect-timeout` (default 10; 0 for no limit) bounds the TCP
  connection, TLS and the WebSocket handshake each, `--hello-timeout` (default 15; 0 for no limit) the gateway's answer
  once attaching, and `--leave-wait` (default 2; 0 does not wait) the closing handshake after you leave; the
  global `--timeout` does not apply to an attachment, which lasts as long as you stay. An error code the printer
  does not know is shown as the gateway sent it. Lines read from standard input: text is a prompt to the
  Run (`//text` sends `/text`); `/answer N OPTION`, `/allow N`, `/refuse N` (options `allow`, `refuse`) answer
  permission request `N` (the first answer decides); `/interrupt` stops the turn under way (needs
  `mission.control`, or `station.configure` for a Station's charge, beyond attaching);
  `/detach` or the end of input leaves. A request the gateway refuses (`forbidden`, `bad_request`,
  `busy`, ...) prints `gateway: CODE: MESSAGE` on standard error and the attachment goes on, as does a
  mistyped `/` line. Leaving, by either way or by closing the connection, does not stop the Run. Exit `0`
  on leaving or when the Run closes; `1` with `ai6ctl: refused: CODE: MESSAGE` when the gateway refuses
  the attachment, and with a message when the connection fails or ends first. The token is sent in the first
  WebSocket frame only, never in the URL, and is printed nowhere. `https` gives `wss` with the same
  trust as the other commands (public roots and the CA file); `http` gives `ws`.
- `ai6ctl agent dial <URL> (--peer <ID>... | --trust-store <DIR>) [--identity <FILE>] [--method noise|webcrypto]
  [--dial-timeout-seconds <N>] [--proof-timeout-seconds <N>] [--max-line-bytes <N>]` (defaults 10 s, 15 s and
  16 MiB) connects to a person's own
  agent over a coqui-agentic-peer link and carries its ACP lines, one JSON-RPC message per line, on standard
  input and output until either ends. It reads no Universal Exports origin or token and needs no sign-in.
  The agent must prove a key named by `--peer` (repeatable) or accepted by the trust store `--trust-store`
  names, or the command exits `1` with `ai6ctl: the remote did not prove itself: ...` before anything of the
  agent reaches standard output; an address alone is never trusted. Standard error holds `this side's peer
  ID: ID`, `proving by METHOD` and, once the key is proved, `connected to ID`: a program that starts it waits
  for that line before it speaks. Standard output holds only the agent's lines. It does not reconnect; exit
  `0` when the caller closes standard input or the agent closes the link, `1` otherwise. The identity and
  the trust store are the home's the environment variable `AGENTIC_PEER_HOME` names, else this user's;
  `--identity` names a key file instead. The global `--ca-file` is the roots a `wss://` certificate must
  chain to (without it the in-band proof alone decides who the remote is).
- `ai6ctl agent pair <URL> [--identity <FILE>] [--store <DIR>] [--pin-file <FILE>] [--ca-file <FILE>]
  [--timeout-seconds <N>] [--method noise|webcrypto]` pairs with an agent's waiting `pair-accept` using the
  PIN it shows. The PIN is read from `--pin-file`, else from the first line of standard input, never from an
  argument, and is neither written nor printed. Prints the agent's peer ID on standard output and records its
  key in the trust store (`--store`, else the home's), so `agent dial` can then name it with `--peer`.
- `ai6ctl liaison loopback --url <URL> (--peer <ID>... | --any-paired-peer) [--identity <FILE>] [--listen <ADDR>]
  [--token-file <FILE> | --no-token] [--origin <ORIGIN>...] [--forward-header <NAME>...] [--answer-timeout <SECONDS>]`
  serves the standard A2A HTTP binding on a loopback address and carries it over a proven agentic-peer
  link to Liaison. It reads no Universal Exports origin or token and needs no sign-in. `--url` (env
  `COQUI_A2A_URL`) is the link, `ws://` or `wss://`; `--peer` pins the remote's id, repeatable (the gateway
  prints its id at start), and `--any-paired-peer` instead accepts every peer paired in the user's link trust
  store; `--identity` is this side's key file (default: the user's, in the link home); `--listen` (env
  `COQUI_A2A_LISTEN`) must be a loopback address, default `127.0.0.1:0`; the global `--ca-file` is the roots a
  `wss://` certificate must chain to (without it the in-band proof alone decides who the remote is). Every
  request must present the bearer token in `--token-file` (env `COQUI_A2A_TOKEN_FILE`; default
  `a2a-loopback.token` in the link home, made the first time, refused when other users can read it);
  `--no-token` serves without one. `--origin` (repeat) lets a page from that Origin use the endpoint,
  `--forward-header` (repeat) passes a header to the remote, `--answer-timeout` is how long the remote has to
  say anything to an operation (default: the library's). Standard output: the endpoint's URL, then the token
  file's path unless `--no-token`; it runs until stopped and dials again after the link ends. Timings, all in whole seconds with no floor or ceiling: `--dial-timeout-seconds` (default 10), `--proof-timeout-seconds` (15), `--heartbeat-seconds` (15) with `--heartbeat-misses` (3 intervals unheard, a count) after which the link is taken as lost, and the wait before dialing again, `--backoff-start-seconds` (1) doubling up to `--backoff-max-seconds` (30).
  Exit `1` when the remote proves a key that is not a peer named, or its certificate is refused.
- `ai6ctl exec <MISSION_ID|RUN_ID> [--agent <CODENAME>] [--message <TEXT>]` executes a Mission or a
  Run through the same controls: a Run ID found on the board resumes (`resume`, `--message`), anything else
  is a Mission and starts its next Run (`retry`, `--agent`). Needs `mission.control`. The Station takes both
  through its one execute step.
- `ai6ctl run interrupt <RUN_ID>` stops the Run's current turn; it finds the
  Run's Operation and Mission on the board and names the Run, so the request is
  refused (HTTP 409) if the Mission has moved on to another one.

Shared options: `--operation <ID>` (Mission commands only; found from the board when
omitted, and required for a Mission with no registered Run), `--idempotency-key
<KEY>` (default: unique per invocation; repeating a key returns the first request's
control) `--wait <SECONDS>` (default `10`; `0` returns once queued) and `--poll-interval <SECONDS>` (default `0.5`).

Output: a header `CONTROL\tACTION\tMISSION\tSTATION\tSTATUS\tSTATE\tREASON` and one row;
`STATUS` is `queued`, `delivered`, `applied`, `rejected` or `expired`, `STATE` the
Mission state the Station reported and `REASON` why it rejected; `-` for empty values.
Exit `1` when the control was rejected or expired, or the request was refused.

### Green ink and class authorisations

`--operation <ID>` is required; IDs are encoded as single path segments. Every decision is
signed by the token's person and audited with the step, never the Agent's reason.

- `ai6ctl green-ink list --operation <ID> --expired` (`approval.decide`): the requests that
  expired undecided, the newest first, from `GET .../green-ink/expired`. Header
  `REQUEST\tMISSION\tAGENT\tSTEP\tTARGET\tEXPIRED_UNIX\tREASON`. `ai6ctl green-ink rearm <REQUEST_ID>
  --operation <ID> [--expires-in <SECONDS>] [--note <TEXT>]` opens one again and prints it as
  `list` does; `ai6ctl green-ink revoke` takes `--reason <TEXT>`, kept on the record.
- `ai6ctl green-ink list --operation <ID>` (`approval.decide`): the steps waiting for a
  decision, oldest first, from `GET .../green-ink`. Header
  `REQUEST\tMISSION\tAGENT\tSTEP\tTARGET\tEXPIRES_UNIX\tREASON`; the reason is the Agent's
  untrusted text.
- `ai6ctl green-ink approve <REQUEST_ID> --operation <ID> [--expires-in <SECONDS>] [--note
  <TEXT>]` (default one hour, at most a year), `ai6ctl green-ink reject <REQUEST_ID>
  --operation <ID> [--reason <TEXT>]` and `ai6ctl green-ink revoke <REQUEST_ID> --operation
  <ID>` (withdraws an approval; the Station then revokes a credential leased against it)
  print `REQUEST\tSTEP\tTARGET\tDECISION\tSIGNER\tEXPIRES_UNIX\tREVOKED_BY`. A request
  already decided another way, or expired, is HTTP 409; revoking an undecided one is 404.
- `ai6ctl class-authorizations list --operation <ID>` (`approval.class`) and
  `ai6ctl class-authorizations revoke <ID> --operation <ID>` print
  `CLASS\tKINDS\tTARGET\tAGENTS\tROLES\tCLEARANCE\tUSES\tEXPIRES_UNIX\tSTATE`; `USES` is
  `uses/max` or `uses`, `STATE` `live`, `used up`, `expired` or `revoked`.
  `ai6ctl class-authorizations grant <OPERATION> <CLASS>... --target <PATTERN> --expires-in
  <SECONDS> [--agent <ID>]... [--role <ID>]... [--proposed-role <ID>]... [--clearance-min <LEVEL>]
  [--max-uses <N>]` (`POST .../class-authorizations`) signs one as the caller, audits it as
  `class_authorization.created` and prints the new row; the expiry is required, and the gateway
  refuses one with neither an Agent nor a role, or beyond `green_ink_max_grant`.

### Held briefs

- `ai6ctl mission issues <MISSION> --operation <ID>` (`mission.read`): from `GET
  .../missions/<MISSION>/issues`, tables `ISSUE\tRELATION\tSTATE\tPHASE\tQUESTION\tURL` and
  `ENTRY\tKIND\tISSUE\tSTATE\tURL_OR_REASON`; never an issue's text.
- `ai6ctl issues link|unlink|accept|comment|update <TRACKER:ITEM> --mission <ID> --operation <ID>`
  and `ai6ctl issues create <TRACKER> --operation <ID> --title <TEXT> [--body] [--label]...
  [--issue-type] [--priority] [--parent] [--mission]`: the routes of the same names; prints the
  issue or proposal and its state.
- `ai6ctl issue-proposals list --operation <ID>` (`mission.read`): header
  `ID\tSTATE\tPROPOSER\tMISSION\tISSUES\tFINDINGS\tDROPPED`, never their text.
  `ai6ctl issue-proposals approve <ID> --operation <ID> [--mark-ready]` and `reject <ID> --operation
  <ID> [--reason <TEXT>]` (`issue.create`; `--mark-ready` also `mission.create`).
- `ai6ctl held-briefs list --operation <ID>` (`mission.create`): the briefs vetting held,
  oldest first, from `GET .../held-briefs`. Header `KEY\tSOURCE\tTITLE\tHELD_UNIX\tFINDINGS`;
  findings are `kind: detail (related)` joined by `; `. The brief's body is never printed;
  its source and title show each character that renders as nothing by code (`<U+200B>`) and
  a run of tag characters as the text it spells (`<tags: ...>`).
- `ai6ctl held-briefs release <KEY> --operation <ID>` and `ai6ctl held-briefs refuse <KEY>
  --operation <ID> [--reason <TEXT>]` print `KEY\tSTATE` (`queued` or `refused`); repeating
  one prints the same, a key the Operation neither holds nor decided is HTTP 404, and a brief
  already placed or finished is HTTP 409.

## Environment variables

| Variable | Effect | Default |
| --- | --- | --- |
| `UNEX_URL` | Universal Exports origin; overridden by `--server`. | `[unex] url` of `ai6.cfg`, else `http://127.0.0.1:7082` |
| `UNEX_CA_FILE` | PEM certificate authorities trusted besides the public roots; overridden by `--ca-file`. | `[unex] ca_file` of `ai6.cfg`, else the public roots alone |
| `AI6_CONFIG` | The `ai6.cfg` to read `[unex] url` and `ca_file` from; must exist when set. | The search of the `ai6` command |
| `UNEX_ACCESS_TOKEN` | User bearer; required by every command except `health`. | None |

## Exit status

`0` on success, `1` for connection/API errors (the message names the permission a `403`
needs), a missing item or a rejected or expired control, `2` for invalid arguments.

## Gotchas

- The only writes are the controls, green ink decisions and access and account changes above; no flag accepts the
  Station channel bearer or a terminal-attachment token.
- `mission <ID>` and `run <ID>` still show; a Mission or Run literally named
  `cancel`, `retry`, `resume` or `interrupt` is shown with `ai6ctl missions` or
  `ai6ctl runs` instead.
- A control that times out under `--wait` exits `0` with its open status; the Station may
  still apply it.
- The access token is read only from the environment, never from an argument, so it
  does not appear in shell history or process listings.
