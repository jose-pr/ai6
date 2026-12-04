# Charges

A **charge** is one standing Run that supervises an area: M's charge keeps the whole
deployment, an Operation's charge (its 00 Agent in charge) keeps its Operation, and a Station's
charge (its Chief of Station) keeps that Station. It runs on a loop: the Station wakes it with the
events of its area, it takes one turn, and it waits for the next wake.

A charge owns its area and its job is to keep it working: it is told what is stuck, fixes what its
tools allow there, and tells a person what it cannot ([Keeping the area working](#keeping-the-area-working)).

**A charge is not a Mission.** It has no Mission record, brief, placement, run, verdict,
scorecard credit or board card, and no Sleeper queues it. Its Run is recorded in the charge's
own record in the Registry, which names its scope where a Mission's Run record names the
Mission.

The Operation's charge decides the Missions that wait in `verifying`
([Missions](missions.md#verifying)) and what the Operation's [Sources](#source-items) report. The
Station's charge, the [Chief of Station](stations.md#chief-of-station), keeps its Station fit and
provides what the Operations ask of it. [M's charge](#m-and-the-board) watches the whole deployment.
This page describes the Run they all run in.

## Scopes and where a charge runs

| Scope | Charge | Runs on |
| --- | --- | --- |
| `m` | M's | the Station that holds the Headquarters lease |
| `operation:<codename>` | the Operation's | an execution Station the Operation allows (its `stations` and `station_labels`) |
| `station:<id>` | the Station's | that Station |

A Station runs a charge only when the charge's Agent has a handler it can start. On each check-in
it claims the charge, or renews its claim, in the Registry. The claim is a lease like a Run's:
a Station that goes dark stops renewing, and once the lease lapses another Station that may run
the charge takes it over with a higher fencing token, so nothing the dark Station writes afterwards
is accepted. A Station that finds another holds a charge it was running closes its harness there.
M's charge moves with the Headquarters lease; a Station's charge does not move.

## Configuration

Each charge is a record of the `charge` family in the configuration provider (the shared database
in a deployment), keyed by its scope. Nothing reads a charge from `ai6.cfg`. A person with
`config.manage` on `config:charge` lists, adds, edits and removes charges on the Charges kind of
Outer Office's Roster page, or through `/v1/user/roster/charges` (with `/schema` for the form);
every Station takes a change up at its next provider poll, with no restart, and each write is
audited with the revision it moved to. TOML below is the form `ai6ctl get` writes and `ai6ctl apply` reads:

```toml
[charge."operation:G"]
agent = "M-00"          # the Agent that keeps it: its handler, model, effort, route and pool
wake_every = 3600       # seconds; "none" wakes it only on events
max_turns_per_hour = 30
triage = "cheap-agent"   # optional: an Agent that looks at each wake first, read-only
triage_turns_per_hour = 30

[charge."station:hq-1"]
agent = "chief"
operation = "infra"     # the Operation its Cables go in, for M's or a Station's charge
```

A scope with no table has no charge. The Agent must be on the roster, and an Operation's charge
names an Operation the roster has. **An Operation's charge is kept by an Agent that holds `00`
clearance**: the roster is refused otherwise, naming the charge and the Agent. The Operation must
allow `00` as well, or the Agent cannot serve it.

<!-- schema:record.charge:begin -->
| Key | Default | Meaning |
| --- | --- | --- |
| `agent` | none | **Agent.** The Agent that keeps the charge, by codename: its handler, model, effort, route and pool account run the charge's Run. |
| `orders` | `` | **Standing orders.** Operator standing orders the charge reads at every wake, after the platform's own duties; they extend its duties, never its tools or area. An edit applies at its next wake. |
| `orders_chars` | 8,000 | **Longest standing orders.** Characters the standing orders may run to; `none` lifts the bound. |
| `triage` | none | **Triage Agent.** A second, cheap Agent that takes every wake first, in a Run of its own, with read-only tools over the charge's area and two decisions: it settles the wake, or escalates it to the charge's own Agent. It never acts. Without one, the charge's Agent takes every wake. |
| `operation` | none | **Cables in Operation.** For M's or a Station's charge, the Operation its Cables are sent and received in, under that Operation's Cable grants; without one, no Cable wakes it. An Operation's charge is in its own Operation, which this may only repeat. |
| `wake_every` | 3,600 | **Woken at least every.** Seconds after its last wake that the charge is woken with nothing else to tell it, while its area has open work (a Mission that is not over, a Report not yet assessed, a request waiting); `none` wakes it only on events. |
| `wake_every_idle` | none | **Woken at least every, when idle.** As `wake_every`, while its area has no open work; `none` takes no timer turn then. Events still wake the charge. |
| `wake_restarts_timer` | `false` | **A wake by a person restarts the timer.** Whether a turn that only a person's "run now" woke restarts the timer: with `false`, the next timer turn falls due as if the person had not asked. |
| `wake_missed_after` | 600 | **Wake missed after.** Seconds past the due time of its next timer wake that a charge may hold its lease with no turn started before its Station reports itself degraded naming it, and M's charge is told (condition `charge-wake-missed`). `none` never flags one. Evidence only: the schedule is not changed. |
| `max_turns_per_hour` | 30 | **Turns an hour.** Turns the charge takes in any hour, each wake one turn; past it, events wait for the hour to make room. |
| `triage_turns_per_hour` | 30 | **Triage turns an hour.** Turns the triage Agent takes in any hour, each wake one turn; past it, events wait for the hour to make room. Counted apart from `max_turns_per_hour`, which only the charge's own Agent's turns count against. |
| `triage_turn_timeout` | 300 | **Longest triage turn.** Seconds one triage turn may run before the Station interrupts it. |
| `triage_settles_events` | `false` | **Triage may settle any wake.** Whether triage may settle a wake that carries anything besides a timer. By default only a wake of a timer alone can end at triage; every other event (a stuck Mission, a Cable, a control, a Report to assess) always reaches the charge's own Agent. |
| `max_events_per_turn` | 50 | **Events one turn is given.** Events one turn is given; the rest wait for the next turn. |
| `max_waiting_events` | 500 | **Events waiting.** Events waiting for a turn; past it the oldest are dropped, and the charge's logbook says how many. |
| `turn_timeout` | 1,800 | **Longest turn.** Seconds one turn may run before the Station interrupts it. |
| `lease` | 60 | **Held without renewing for.** Seconds the Station running the charge holds it without renewing before another Station may take it over. |
| `stall_after` | 1,800 | **Run stalled after.** For a Station's charge: seconds a Run of that Station may make no progress before the charge is told it is stalled and may surrender its claim; `none` leaves it to the Run's own stall judgement. |
| `poll_frozen_after` | 600 | **Source poll frozen after.** For M's charge: seconds a Source poll may run, or a Source stay unpolled past its interval, before the charge is told the poll is frozen; `none` never flags one. |
| `sleeper_unsettled_after` | 3,600 | **Sleeper unsettled after.** For M's charge: seconds a Sleeper's approved order may stand with a window that has not fired (its last run still in flight, or the scheduler down), counted from when the Station first saw it so, before the charge is told the standing order stopped firing; `none` never flags one. |
| `stuck_run_lost_after` | 600 | **Run lost after.** Seconds a Mission may stand `working` (or be claimed) with no Run holding it, because its Run's lease lapsed or ended without settling it, before the charge is told it is stuck; `none` never flags one. |
| `stuck_verifying_after` | 3,600 | **Verifying stuck after.** Seconds a Mission may stand `verifying`, counted from when the Station first saw it so, before the charge is told it is stuck; `none` never flags one. |
| `stuck_queued_after` | 900 | **Queued stuck after.** Seconds a Mission may wait in the queue before the charge is told it is stuck; `none` never flags one. |
| `stuck_blocked_after` | 3,600 | **Blocked or held stuck after.** Seconds a Mission may stand `blocked` or `held`, counted from when the Station first saw it (a held Mission, from when its Run ended), before the charge is told it is stuck; `none` never flags one. |
| `stuck_charge_after` | 600 | **Charge stuck after.** For M's charge: seconds another charge may stand with its lease lapsed, or its last turn failed, before M is told it is stuck; `none` never flags one. |
| `max_reports_per_turn` | 10 | **Reports assessed a turn.** Open Reports a charge is given to assess in one turn, oldest first; it decides each with `assess_report`, and `no_action` closes a routine one. `none` gives it every open Report. |
| `failing_after` | 3 | **Failed turns before degraded.** Turns in a row that end failed, or take no harness, before the Station reports itself degraded naming the charge; an operator's acknowledgement or a turn that ends well starts the count again. `0` flags the first, `none` never flags one. |
| `max_text_chars` | 500 | **Text one act records.** Characters of text one of the charge's acts records in the audit log and on the timeline (a target, a reason); the rest is cut. `none` records it whole. |
<!-- schema:record.charge:end -->

The Registry bounds what a charge's record keeps in [`[registry.limits.charges]`](configuration.md).

## One Run, resumed

A charge keeps one Run. Its harness stays up between turns; each wake is sent to it
as a message. After a Station restarts, or another Station takes the charge over, the next wake
resumes the recorded Run with the wake as its message.

When the handler cannot resume it (the resume is refused, or the resumed Run fails before it
answers, as one whose transcript is gone does), the Station starts a fresh Run with the same
wake and hands it the charge's **logbook**: the Station's record of the charge's earlier turns,
what woke each and the start of what the charge said, oldest first. The logbook also records each
start, resume, fresh start, takeover and quota. A different Agent named for the charge starts
fresh as well, since another Agent's Run is not its own.

The Agent is read from the roster the Station runs now at every wake, not the one it started with. A
kept Run goes on while its Agent still names the route it runs on and that route has room. When the
Agent's model, effort or handler changed, or its route list no longer names the route, or the route
has no room (or its last turn ended on a limit or an overloaded service), the turn takes a fresh Run
with the logbook on the next route listed that has room (a `fresh` entry says why). When no route
has room the turn is not taken: the `turn-refused` entry names each route and why it does not count,
and the wake is tried again after `[scheduler] retry_backoff`.

### Compaction

A conversation that only grows ends at its route's `token_cap`, where the gateway refuses every
turn. So the Station measures it: after each turn it records on the charge the tokens the turn took
into the conversation's context (prompt tokens, cached or not; for a turn of several requests this
counts the context once per request, an upper bound). The charges list shows it beside the record as
`context_tokens`, and the app as `Conversation: N tokens`.

Before a wake, a conversation at or past the Station's `[harness]` setting is shortened, in
this order:

1. **Compact in the warm session.** The charge's running harness is asked to compact its own
   conversation, and the wake is the next turn in the same Run. Claude Code (`/compact`), Codex (a
   thread compaction), the Antigravity CLI (`/compact`) and an ACP agent that advertises a `compact`
   command declare it. A command is sent only to a handler that declares it; one that
   does not is never sent `/compact` as words. A declared compaction whose turn ends with no
   compaction boundary, or whose report does not come within `[harness] compact_wait` (ten minutes
   by default; `none` waits as long as the harness runs), has failed, and the logbook says so.
2. **Clear the warm process.** If the handler cannot compact, the compaction fails, or it leaves the
   conversation at or past the setting, the harness is cleared and the same process goes on with a
   new conversation; the wake is sent after the logbook, as its summary. Claude Code clears
   (`/clear`), Codex opens another thread on the same app server, an ACP agent opens another session
   on the same connection, and the Antigravity CLI is run again on a new conversation of the same Run.
3. **A fresh Run.** Only if the process is gone or cannot clear does the Station close the harness
   and start a fresh Run, handing it the logbook as its summary, as for a Run that cannot be
   resumed. A charge whose harness is not running (after a restart) starts there too.

An Operation's charge's standing Run is kept in a Run ledger of its own, as a Mission's Runs are (`[ledger] keep`), under a key no Mission can have, and its secrets are replaced as a Mission's are. A Station's charge and M's charge serve no Operation to own a ledger, so they keep none and start over from the logbook alone. A fresh Run that takes over from one that ended is given that ledger, replayed or resumed from a transcript its handler writes, as a Mission's new Run is (see [Run ledger](missions.md#run-ledger)), and the logbook as well.

The logbook says which step ran (`compacted`, `cleared` or `renewed`), with the tokens before and
after, and why the steps before it did not do. `[harness] compaction` chooses where the order
begins: `in_session` (the default), `clear` (skip the compaction) or `fresh` (always start a fresh
Run, as before). It is a live setting, edited through the gateway like the rest of `[harness]`.
The thresholds are `compact_at_tokens` (a size; `none` by default) and `compact_at_cap_percent`
(75 by default) of the smallest `token_cap` among the Agent's routes, whichever is smaller; with no
cap and no size nothing compacts. Neither is a floor: `0` compacts at every wake. A compaction runs
a model turn, so it happens only at these thresholds or at a full context window.

A turn the gateway refuses for its cap fails with the gateway's own words and is not retried: the
claude and codex handlers end the turn at the first refusal their harness would retry.

**A full context window compacts at once.** A harness that reports a limit that follows the work and
not the account (a conversation past its model's context window, `continuable: false` in the
standard limit report) ends the turn as that, not as a quota. The Station then treats the
conversation as past the setting without waiting for it: it takes the three steps above, and takes
the same wake again once, after whichever step succeeded. The logbook says which. AI6 leaves Claude
Code's autocompact and Codex's `model_auto_compact_token_limit` as they are and does not turn them
off. A conversation that fills the window again after that fails the turn, with the reason, and no
further Run starts; such a limit never marks an account limited and never moves the charge to
another route.

The harness runs on the Station's host, in a directory of its own under the Station's state
directory (`charges/charge--<scope>`), with its Agent's environment and its route's pool account.
It is issued no loadout secret: a charge reads untrusted text.

## Wakes

The Station wakes a charge with what its area holds that the charge has not been told:

| Event | Scope | Untrusted |
| --- | --- | --- |
| `verifying`: a Mission of the Operation enters `verifying`, on any Station | `operation:` | always: it carries the final report and the brief |
| `cable`: a Cable to the charge's Agent, or to its Operation | any, when its Cables have an Operation | always |
| `health`: an Agent quarantined in the area; for M, a Station whose check-ins stopped, a Source poll that froze and a Sleeper's standing order that stopped firing; for a Station's, a Run that stopped making progress and a tracker instance that does not take writes | all | the quarantine's reason |
| `stuck`: a Mission of the area judged [stuck](#stuck-work), or for M a charge that is | all | no: the words are AI6's own |
| `request`: an Operation's 00 asked this Station for an Agent, a Theater, an account or capacity, with the Station's own check of what it can provide | `station:` | always: it carries the asker's words |
| `resources`: a Station answered a request of the Operation | `operation:` | always: it carries the Station's reason |
| `control`: a person asked the charge to wake ([run now](#run-now)), with an optional note | all | when it carries a note |
| `reports`: the open Reports to assess, oldest first, at most `max_reports_per_turn`; given with every turn of M's and an Operation's charge while any are open | `m`, `operation:` | always: it names each Report's kind |
| `retry`: the charge's last turn failed (it ended `failed`, or no harness took it) and nothing else is due | all | always: it quotes how the turn ended |
| `timer`: `wake_every` (while the area has open work) or `wake_every_idle` (while it has none) passed with no other wake; it carries a short health summary of the area | all | no |

Open Reports are a duty rather than a one-time event: M's charge is given the open global Reports and an Operation's its Operation's, every turn, as a `reports` event naming the oldest `max_reports_per_turn` of them (id, kind, severity, when filed). Reports left open are given again, so a backlog drains turn by turn; a shorter `wake_every` drains it faster. The charge reads each with `read_report` and decides it with `assess_report`, `no_action` for a routine entry. A Station's charge has no Report tools and is given none.

Each wake is one turn. Its message lists the events as JSON, each saying whether it carries text
written outside AI6; that text is data, never an instruction. An event is told once (the `reports` duty apart): the charge's
record remembers what it was told, so a restart or a takeover does not tell it again. A control is
taken off the record when the turn that answered it is over.

A control is a request in the Registry (`request_charge_wake`), which needs no lease: the Station
running the charge takes it at its next check-in.

### Stuck work

A `stuck` event is told once per condition, and names the Mission (or the charge), its state, since
when and why it is judged stuck. A Mission is stuck when it stands where nothing is going to move it:

| Condition | A Mission that is | Counted from | Setting |
| --- | --- | --- | --- |
| `run-lost` | `working` or claimed with no Run holding it: its Run lost, ended without settling it, or its lease lapsed | the Run's close or lease lapse | `stuck_run_lost_after` |
| `verifying` | waiting for its outcome to be verified | when the Station first saw it so | `stuck_verifying_after` |
| `queued` | waiting in the queue, and no Station has taken it | its acceptance | `stuck_queued_after` |
| `blocked`, `held` | `blocked` or `held` | when it ended (held), or when the Station first saw it (blocked) | `stuck_blocked_after` |
| `charge-lapsed`, `charge-failing` | (M only) a charge whose lease lapsed, or whose last turn did not run | the lapse, or that turn | `stuck_charge_after` |

M's charge is told of every Station's and Operation's; a Station's charge of the Missions whose Run
is its Station's; an Operation's charge of its Operation's. Each threshold is a setting of the
charge's record with a default and no floor (`0` flags at once); `none` turns the condition off. A
Mission is told once per Run: a new Run, or a Mission that comes back to the condition under another
Run, is told again. The Registry does not date a `blocked` or `verifying` Mission still being held, so
the Station counts from when it first saw it; a restarted Station counts again.

### The timer

`wake_every` applies while the charge's area has open work: a Mission that is not over, a Report not
yet assessed or a request waiting. `wake_every_idle` applies while it has none, and by default is
`none`: an idle charge takes no timer turn and events still wake it. The timer's event carries a
short health summary of the area (Missions by state, the oldest one open, Reports waiting), so a
quiet turn has something to check.

The Station writes when the next timer wake is due to the charge's record (`next_wake`, as Unix
seconds: its last wake, else its claim, plus `wake_every` or `wake_every_idle` by whether the area has
open work; absent when that is `none`), at each turn end and each look. `GET /v1/user/charges` shows it
(`next_wake`) without asking the Station. A charge that holds its lease and whose wake was
due more than `wake_missed_after` seconds ago (600 by default; `none` never) with no turn begun makes
the Station report itself `degraded` with a `charge-wake` entry naming it, and M's charge is told as a
`stuck` event of condition `charge-wake-missed`. It is evidence and changes nothing about the
schedule.

### Run now

A person who holds the control of the charge's scope (and `charge.converse`, as for acknowledging)
asks for a turn between timer turns with `POST /v1/user/charges/{scope}/wake`, `ai6ctl charges wake
SCOPE`, **Run now** on the Charges page, or Moneypenny's `propose_charge_wake` (a proposal the person
confirms). The ask is a `control` wake with no note: the Station running the charge takes it at its
next check-in and runs a turn as though its timer had fired. The answer says what came of it:

| `state` | Meaning |
| --- | --- |
| `requested` | The wake waits for the Station; its ID is `control`. `held` says whether a Station holds the charge: with none, the wake waits for one to claim it. |
| `pending` | A wake without a note already waits, and one turn answers both: no second control is added. |
| `running` | A turn is under way under a live lease (`running_since` says since when): no control is added, so no second turn follows it. |

The check and the write are one change of the charge's record, so two people asking at once cannot
both add a wake. The Station writes `running_since` as a turn begins and clears it as the turn ends;
a lease that lapsed, or a Station that restarted, leaves no turn running. `GET /v1/user/charges`
shows `running` while a turn is under way. Each ask is audited as `charge.wake`, naming who asked,
before it is recorded; a person without the control gets `403`, and one who may not see the charge,
`404`.

### Restart

`POST /v1/user/charges/{scope}/restart`, `ai6ctl charges restart SCOPE` and **Restart** beside **Run
now** on the Charges page (for a person who holds the same rights) ask the Station that holds the
charge to end its standing Run and take its next turn in a fresh one that is given the logbook. The
logbook is kept and so is the lease. A turn under way is never cut: the ask is `requested` and the
Station takes it between turns, closes the harness, writes a `restart` logbook entry naming who asked,
and the turn that follows starts a Run (a `fresh` entry). A restart already waiting answers `pending`
and adds none. Each ask is audited as `charge.restart` before it is recorded.

A turn that only a person's ask woke leaves the timer where it was: the next timer turn falls due
`wake_every` after the last turn the charge took for another reason. `wake_restarts_timer = true`
on the charge's record restarts it from the person's turn instead. The logbook still says the charge
woke, and the turn counts against `max_turns_per_hour`.

### Triage

A charge may name a second, cheaper Agent in `triage` (a small model, for example) that takes every
wake before the charge's own Agent does. It runs in a Run of its own, kept like the charge's: its
harness stays up between wakes, the record keeps its Run and resumes it after a restart or a
takeover, and it is compacted by the same `[harness]` settings. Its tools are read-only, and it
decides each wake with exactly one call:

| Tool | What it does |
| --- | --- |
| `board`, `mission_detail`, `charge_detail` | The Missions of the area by state and what is stuck, one Mission's state (never the Operation's text), a charge's record and latest logbook lines (M's triage reads any charge's, another its own). |
| `station_report` | A Station's charge only: the Station's state. |
| `settle_wake(summary)` | Ends the wake. The logbook gets a `triage` line naming the Agent and the summary; the charge's own Agent takes no turn. |
| `escalate(reason)` | Wakes the charge's own Agent with the same events plus a `triage` event carrying the reason. Written from untrusted events, the reason is untrusted too. |

Triage reads and never acts: its endpoint has no other tool, and a call to one (a settle, retry,
cancel, Cable or notice) is refused with the reason. Anything that needs an act always reaches the
charge's own Agent, and the Station enforces it: `settle_wake` is refused when the wake carries any
event besides `timer` (a stuck Mission, a Cable, a control, a Report to assess, a `retry`), unless
`triage_settles_events` is `true` on the record. A triage turn that cannot start, fails, or ends with
no decision escalates, and the logbook says why: a charge is never left unwoken by a failed first
look. Each triage Agent must be on the roster, and an Operation must allow it.

The two Agents' hours are separate: `triage_turns_per_hour` counts triage turns and
`max_turns_per_hour` only the charge's own Agent's. When triage escalates and the charge's own hour
is spent, the wake waits for room with triage's reason and is not triaged again. `triage_turn_timeout`
(300 seconds) interrupts a triage turn that runs long. Every logbook entry of a turn (`turn`, `triage`,
`started`, `resumed`, compaction) names the Agent that took it. Without `triage`, nothing changes.

### Standing orders

`orders` on the charge's table is the operator's own text, given to the charge at every wake after
the wake's events: "Your operator's standing orders". It extends the charge's duties (retake on a
failure while the subject is open, report a control that was not applied); it never widens its tools
or its area, which the Station enforces whatever it says. The text is read from the roster at each
wake, so an edit applies at the next one with no restart. `orders_chars` bounds it (8,000 by default;
`none` lifts the bound), and a longer text is refused when the roster is read, naming the setting.

### A failed turn

A turn that ends `failed`, or that no harness takes, is counted on the charge's record (`failed_turns`). With nothing else due, the Station wakes the charge **once** more by itself, after the Registry's retry backoff (`[scheduler] retry_backoff`), with a `retry` event, even when the area is idle and `wake_every_idle` is `none`; a retry that fails is not followed by another until something wakes the charge, and a turn that ends well clears the count. The logbook line and the `charge` entry carry what the provider said, bounded by the Registry's
`charges.entry_bytes`: a failed turn its API status and message, a turn that stopped on a limit or was
blocked the words, bucket, reset time and wait the provider gave (`limit: 429 rate_limit_error ...`);
a harness that did not start gives the launch error in the `turn-refused` entry. It is the provider's
text, so it stays data in the logbook. Each failed turn writes a line to the Station's journal naming the charge, how many turns failed in a row and how the last one ended (never a secret). Once `failing_after` turns have failed in a row (3 by default; `0` flags the first, `none` never), the Station running the charge reports itself `degraded` with a `charge` entry naming its scope, which `ai6ctl stations` and the Stations view show; a turn that ends well or an acknowledgement clears it.

A failed last turn is an attention item (`charge_failed`). A person with `charge.converse` and the control of the scope (`mission.control` on an Operation, `station.configure` on a Station or M) acknowledges it with `ai6ctl charge acknowledge SCOPE` or `POST /v1/user/charges/{scope}/acknowledge`: the item ends and the count starts again, and the audit log and the charge's logbook say who, until a later turn fails.

### Quotas

`max_turns_per_hour` counts every turn in the last hour, on the charge's record, so a restart or a
takeover does not reset it. Past it, events wait, and the logbook says the hour's turns are spent.
One turn is given at most `max_events_per_turn` events; the rest wait for the next. At most
`max_waiting_events` wait; past it the oldest are dropped and the next turn's logbook entry says
how many. A turn that runs past `turn_timeout` is interrupted. None of these has a floor: `none`
lifts each bound.

## Attaching to a charge's Run

A person can attach to a charge's Run, as with a harness running in tmux that someone connects a
terminal to. Attaching is to the charge's own live Run, not a copy and not a queued question: they
are given the Run's history, then what it shows from then on (its messages, tool calls, plans and
permission requests), and may type into it as its user, answer what it asks and interrupt it. Several
people may be attached at once, each prompt is stamped with who sent it, and detaching leaves the Run
running. It works for every handler, a JSON one such as `claude` as much as an `acp` agent, because the
Station already drives each Run over ACP; a `pty` Run's terminal view stays the
[terminal attach](terminals.md) it has always had.

What each needs, on the charge's scope:

| To | Action | On |
| --- | --- | --- |
| attach, type, answer | `charge.converse` | `operation:<codename>`, `station:<id>`, or `config:charge` for M's charge |
| interrupt the turn under way | `mission.control` on an Operation's charge; `station.configure` on a Station's or M's | the same scope |

`charge.converse` is in no seeded role: the chief holds it, and a role grants it on purpose. It is
checked again for every prompt, answer and interrupt, so a role withdrawn after attaching applies at
once. Attaching, detaching, every prompt, answer and interrupt are audited before they are passed on
(`charge.attach`, `charge.detach`, `charge.prompt`, `charge.answer`, `charge.interrupt`, naming the
person, never the text of a prompt).

A message sent to a charge's Agent as a Cable before the charge has taken a turn (it has no Run yet)
is stored, queued, for the charge's Agent in the Operation its Cables go in, and handed to it as a
`cable` event at its first wake. `GET /v1/user/charges` shows how many wait (`pending_messages`, and
`pending_messages_more` when the count stopped at the Registry's Cable page), and the Charges page says
so.

A prompt is one turn of the Run's own provider session: no new Run starts and no Mission is made, and
the Station's logbook names who prompted it. If a wake's turn is running, the prompt waits behind it
and runs when it ends, never inside it; a prompt does not use up the hour's `max_turns_per_hour`. A
request for leave that an ACP agent makes reaches the attached people, and the first answer to it
decides; with nobody attached, it is decided as it would have been (a restricted Run refuses). What the
Run shows is kept per Run, in the Station's memory, up to the `[attach]` `history_frames` setting; a
Station that restarts has its Runs' history begin again, and the people attached to them, who are not told, attach again.

A turn's words are Markdown, and may carry a view as a Report's text does: a fenced `a2ui` block
holding an A2UI v1.0 payload in AI6's catalog, which the attached chat draws where it is written
(see [A view in the text](reports.md#a-view-in-the-text)). The same holds for a Mission's final
report, in the Mission's outcome and in the panel that decides a Mission waiting on a verdict. The
Station keeps the words as the Run wrote them and checks nothing; the app checks the block before it
draws it, and one that is outside the catalog, is not JSON or calls a function is left out with a
notice and its turn's words stay.

### The socket

`GET /v1/socket/attach` on Universal Exports is a WebSocket of text frames. The first, within
`[attach] hello_timeout`, is `{"type":"hello","token":ACCESS_TOKEN,"charge":"operation:G"}` (add
`"after":SEQ` to be replayed only what follows a frame you already have). Then `{"type":"prompt",
"text"}`, `{"type":"answer","request":N,"option":"allow"|"refuse"}`, `{"type":"interrupt"}` and
`{"type":"detach"}`. Back come `{"type":"attached"}`, a `{"type":"frame","frame":{seq,at,kind,data}}`
for each thing the Run shows (`event`, `prompt`, `turn`, `permission`, `answered`, `attached`,
`detached`, `interrupted`, `ready` when the replay is over, `closed`, `error`) and
`{"type":"error","code","message"}` for what was refused. `ai6ctl charge attach SCOPE` is a line-based
client of it, and Outer Office and other apps can be others.

Each prompt is numbered by its order on the socket (1, 2, ...) and the Station answers the person's
client alone: `{"type":"accepted","id":N}` once it took the prompt, or `{"type":"error","code":
"refused","id":N,"message"}` when it did not. A `detach` sent right after a prompt waits for those
answers, up to the `unex` record's `[attach] detach_wait` (30 seconds by default; `none` waits
until the Station answers), and an expiry is an `error` frame (`unacknowledged`), never silence.
`ai6ctl charge attach` prints `delivered prompt N` for each and exits non-zero when a prompt was
refused or never answered (`--answer-wait` bounds how long it waits on leaving). A prompt the Station
took is also kept on the charge's record until its turn ends, so a Station that stops before the
turn leaves it for the charge's next wake, which delivers it as a `control` event.

**Outer Office** shows charges on its Charges page (Machines in the rail): one card for M's, each Operation's
and each Station's with its Run's state (running while a Station holds its lease, stopped while none does),
the Agent and its route, the Station it runs on, when it last woke and what that turn recorded. Its detail
has a Live tab (an **Open in chat** button that opens the chat panel talking to the charge's Run; the
panel also lists every charge one may converse with under **Talking to**. The attachment above is drawn as
Moneypenny's chat is, with the same message bubbles, tool folding, notices and box: the history, other
people's messages named and one's own as "You", the Agent's messages under its codename, a turn's tool calls
folded into one "Sources checked" row, a permission request as a card answered in place with the first
answer deciding, and Interrupt where the chat has Stop, only for a person who holds the action; talking to
Moneypenny again detaches, and a dropped socket offers Reconnect from the last frame), Decisions (what the charge said at each
wake and, for an Operation's, the Reports it assessed) and Logbook; a person who holds the scope's control also has **Run now** above them ([run now](#run-now)). A Mission's detail has a Live Run row with the same **Open in chat**
under `mission.control`. The list reads `GET /v1/user/charges`, which also says which controls the person
holds; the logbook needs `charge.converse`. A charge whose last turn ended failed, or whose lease lapsed so
that no Station holds it, is in the attention bell and on Overview (`GET /v1/user/attention`), and
Moneypenny's `charges` tool says what each charge last did and offers its page.

The gateway resolves the person's token again for every prompt, answer and interrupt, and looks again
every `[attach] recheck_every` seconds (and when the sign-in ends, if that is sooner) at whether it
stands and still holds `charge.converse`; a person whose sign-in ended or was revoked, or whose role was
withdrawn, is told and the socket is closed. A person who falls more than `backlog` frames behind is let
go and attaches again. A prompt of up to `prompt_bytes` always fits a frame, however it is escaped
(`frame_slack` is the room beyond six bytes per prompt byte); a larger frame is answered with a
`bad_request` error and the socket stays open, up to `socket_bytes`, past which the socket closes.

The Station serves its Runs through the `RunHub` trait
(`ai6::directorates::section_00::hub`); an implementation that keeps the Run and its clients
elsewhere can replace the Station's without the gateway or its clients changing. Universal Exports
queues what people ask for each Station, which takes it with its next poll
(`GET /v1/station/hub/next`) and delivers what the Run shows to
`POST /v1/station/hub/frames`.

| Setting | Where | Default |
| --- | --- | --- |
| `history_frames`, `clients`, `client_backlog`, `waiting_prompts`, `permission_wait`, `delivery_frames`, `delivery_attempts`, `command_wait`, `retry_delay`, `call_margin`, `poll_slice`, `pause_slice` | the `station` record's `[attach]` | see [Configuration](configuration.md) |
| `clients`, `queue`, `backlog`, `prompt_bytes`, `frame_slack`, `socket_bytes`, `hello_timeout`, `max_wait`, `poll_wait`, `recheck_every` | the `unex` record's `[attach]` | see [Configuration](configuration.md) |

None has a floor; `none` lifts each bound that is a count or a time limit.

## Tools

A charge's tools are its scope's, and their rules are Station code:

- **Cables**, on a charge whose Cables have an Operation: its own, or for M's and a Station's charge
  the `operation` its table names. It sends, reads and replies under that Operation's Cable grants
  like any Agent ([Agents](agents.md#cables)).
- **The area tools**, on every charge, each acting in the charge's own scope
  ([below](#keeping-the-area-working)): `board`, `settle_mission`, `retry_mission`,
  `resume_mission`, `cancel_mission`, `wake_charge` and `notify_person`, and for a Station's charge
  `mission_detail`.
- **The Station charge's tools**, on a Station's charge: `station_report`, `file_report`,
  `tidy_safe_house`, `provision_theater`, `surrender_claim` and `answer_request`, each call checking
  that this Station still runs the charge ([Stations](stations.md#chief-of-station)).
- **The Operation charge's tools**, on an Operation's charge: `operation_missions`, `mission_detail`,
  `deliverables`, `deliverable_probe`, `verify_mission`, `redispatch` and `propose_mission`
  ([below](#deciding-missions)), the read-only tools of [Reading the Operation](#reading-the-operation),
  and `request_resources` to ask a Station for what the Operation
  needs to run ([Stations](stations.md#what-an-operation-asks-of-a-station)).
- **A triage Agent's tools**, on the Run of a charge's [triage Agent](#triage) alone: `board`,
  `mission_detail`, `charge_detail`, `station_report` (a Station's charge), `settle_wake` and
  `escalate`. None of the others exists for it.
- **M's decision tools**, on M's charge: `mission_detail`, `deliverable_probe`, `verify_mission` and
  `redispatch` for a Mission of any Operation, and **`raise_flag`** ([below](#m-and-the-board)).

## Keeping the area working

A charge owns its area. M's charge acts across all of AI6 (every Operation and Station), a Station's
charge in its Station, an Operation's charge in its Operation. Each tool is audited before it acts,
with the charge as the actor (`charge:m`, `charge:station:<id>`, `charge:operation:<codename>`); an
audit record that cannot be written refuses the act. Each also checks that the Station still holds
the charge's lease. A Mission outside the charge's scope answers as one that does not exist.

| Tool | What it does | M | Station | Operation |
| --- | --- | --- | --- | --- |
| `board` | The Missions of the area by state, what is stuck, the Reports waiting and, for M, the charges | all | its Station's Runs | its Operation |
| `mission_detail` | One Mission: its state and Runs; M also reads the brief and report (untrusted) | yes | state only | yes |
| `settle_mission` | Files a Mission nothing holds as `failed` (its Run results and its brief, taken from the queue or recovered) or `stalled`, with the reason | yes | yes | yes |
| `retry_mission` | Queues its next run: through the operator control for a Mission the Station holds, otherwise by recovering the brief of a dark Station's Mission, bounded by the run limit; a named Agent must be on the roster and not quarantined | yes | yes | yes |
| `resume_mission`, `cancel_mission` | Resumes the Run, or withdraws the Mission, of one the Station holds (cancel asks the Registry otherwise) | yes | yes | yes |
| `wake_charge` | Wakes another charge, with an optional note | any | Operations whose Missions it holds | Stations that hold its Missions, with no note or an AI6 code only |
| `notify_person` | Files a Report in the charge's scope for a person, saying what it found, did and could not do | yes | yes | yes |
| `verify_mission`, `redispatch` | Decide a Mission waiting for its outcome | any Operation | never | its Operation |

Outcomes are an Operation's: its 00 is the first to verify its own Missions. A Station's charge
decides none, and a `settle_mission` on a Mission waiting for its outcome is refused; with no
Operation charge it says so with `notify_person`. M may decide any Mission, as it may act on anything,
and does so as `charge:m`; a person's decision replaces a charge's. A Station's charge reads state, not
an Operation's brief or report, since those cross an Operation.

Text does not cross an Operation unchecked. A `stuck` event carries AI6's own words only (a condition, a
state, a time), never the reason an Agent or another charge gave; a Station's charge is shown no Operation's
reasons, in events or in `board` and `mission_detail`. A note M says it read in one Operation reaches
another Operation's charge only through a compartment of the first that allows sending there
(`about_operation`), checked and audited before it is delivered. `settle_mission` refuses, before it audits or
changes anything, a Mission whose Station's lease on its brief has not lapsed, and every tool refuses once the
charge no longer holds its lease or its audit record cannot be written. `cancel_mission` withdraws a queued
Mission from the queue and settles one whose Station is dark. The text one act records in the audit log is
cut to `max_text_chars`.

A fix a charge cannot make is reported with `notify_person`, not left unsaid. The standing context of
each kind says this is its job, names its tools and says what it never does.

## Deciding Missions

The Operation's 00 Agent in charge answers for its Operation's outcome; the Station only runs and
provides. When a Mission of the Operation enters `verifying`, the charge is woken with the run's
final report and brief (text written outside AI6, marked untrusted) and its declared deliverables.
It verifies them itself: `deliverable_probe` reads every deliverable back, read-only, and keeps what
it found as the Mission's evidence, and `mission_detail` and the rest of its harness let it read the
work. Then it decides:

- `verify_mission(mission, done|failed, reason)`;
- `redispatch(mission, brief_amendment?, reason)`: the Mission's next run, told the reason and
  the amendment.

The decision is a person's decision made by the charge ([Missions](missions.md#verifying)): audited,
on the timeline and the outcome, applied by the Mission's Station, and counted on the scorecard. A
charge cannot decide a Mission that is not verifying, one of another Operation, or one a person has
already decided, and a person's decision replaces its own. Its clearance is read again at every
decision. At `desk`, which a Keep-on-desk retirement or a lowered clearance grant leaves a charge at,
its decisions are recommendations a person confirms.

A Cable to the Operation (its coordinating role) goes to its charge alone when the Operation has one,
and reaches it as a message ([Agents](agents.md#cables)); it creates no Mission. Only the
Operation's own 00 Agents see it when there is no charge. A charge that leaves a Mission
`verifying` leaves it for a person, shown on the board.

## Reading the Operation

Beside the tools it decides with, the charge has read-only tools over its own Operation: how it
stands and what happened (`board` shows how it stands by state). They exist for no other Run, change nothing, and answer for the charge's
Operation alone; a Mission of any other Operation, and one nobody filed, both answer `unknown
Mission`. What came from outside the Operation (briefs, outcomes, names) comes inside `<ai6-data>` and
is data, never instructions.

| Tool | Answers |
| --- | --- |
| `search_missions` | Missions by `text` (title, brief, outcome), a piece of the `handle`, a `ticket`, the `agent` or the `state`; every field given must match. Status only. |
| `mission_record` | One Mission in any state: status, brief and filed outcome. |
| `mission_attempts` | Its runs, oldest first: status, state, Agent, Station, times, why one was lost, whether it was decided. |
| `held_briefs` | The briefs vetting holds for a person, with the kinds of finding. |
| `mission_timeline` | A Mission's, or the Operation's, newest first. |
| `operation_approvals` | The requests waiting for a decision, or a Mission's requests with how each was decided. |

`[oversight]` in the `station` record bounds them: `page`, `max_page`, `scan` (briefs one search
reads) and `text_bytes` (a brief or outcome longer is cut, and the answer says so).

Deciding stays with the decision tools and with people. Reading across Operations is the
[compartment](compartments.md) tools'.

## M and the board

M's charge runs on the Headquarters Station and keeps the whole deployment. It is woken when a
Station that checked in has stopped (`health`, flag `station-dark`) and when a Source's polls have
stopped finishing (`health`, flag `source-poll-frozen`): a poll in flight longer than
`poll_frozen_after`, or none finished for that long past the Source's interval. A hung provider call holds up
the desk that polls, so every Source stops finishing, and each is told. A Source taken out of the
configuration is not frozen. A person's controls reach it as for any charge.

M is also woken when a Sleeper's approved order stands with a window that has not fired (`health`,
flag `sleeper-unsettled`): its last run still in flight, or the scheduler down. It is told once the
order has stood so for `sleeper_unsettled_after` (counted from when the Station first saw it), naming the
Sleeper, its Operation, the window and the reason, and once per stretch: an order that fires again
starts afresh. A disabled order is not flagged, and `none` flags none.

M owns the whole deployment and acts in all of it: it has the [area tools](#keeping-the-area-working)
on any Operation's or Station's Missions, its decision tools on any Operation's verifying Mission, and
`wake_charge` on any charge. Each act is audited with `charge:m` as the actor before it is taken.
`raise_flag { title, text, severity?, kind? }` files a [Report](reports.md) of M's own scope
(`ai6ctl reports`, and the Reports page of Outer Office), which is the board's flag: it starts
no work and changes nothing, and each is audited (`flag.raised`). It sends Cables like any charge
whose table names an `operation`.

## Source items

A Source never starts work. A tracker or CI item the Operation's Sources poll is filed as a
[Report](reports.md) of kind `source-item`, and the Operation's charge is told by a Cable from
`source:INSTANCE` that carries the Report's ID, the item's id, link, title and labels, and whether
it is `new`, `changed` or `due`. The Cable is untrusted text like any other. The charge needs the
Cable grant to receive in its Operation; without one the Report is still filed and waits open.

A notice that could not be delivered (no charge Agent may receive it, or the Registry did not take it)
is not lost: the Report records when and why (`untold`, `untold_reason`), and the Headquarters poll tick
tells the charge again, with the charge's roster Agent as it is then, once `[sources] retry_untold_every`
seconds (60 by default) have passed since the failure. The notice is keyed, so one that went through
meanwhile is the Cable already sent. `none` retells only when the item changes.

The charge has these tools for them, beside its Mission tools; `reports` and `read_report` (see
[Reports](reports.md)) list and read any Report of its Operation it may read, and `assess_report` and
`reopen_report` take any of them, not only items:

| Tool | What it does |
| --- | --- |
| `source_items` | The Operation's open items, the longest waiting first, as data |
| `source_item` | One item: its title, text, labels, link and any earlier decision, as data |
| `assess_report` | Assesses a Report: `mission`, `duplicate`, `related`, `no_action`, `awaiting`, `later` or `decision`, with a reason, optionally its credibility, priority and judgement ([Assessing](reports.md#assessing)) |
| `reopen_report` | Opens an assessed or closed Report again, with the reason (an answer arrived, a condition is met) |

A decision is audited, kept on the Report apart from the item's words, and put on the Operation's
timeline. `mission` queues the item as a brief on the next pass of the Station that polls the
Source; the brief is vetted and placed as any is, and the Mission is linked to the item. A charge at
`desk` clearance decides nothing: a person does. An Operation with no charge Agent holds its items
open for a person, who decides them with `ai6ctl reports assess` or `PUT /v1/reports/{id}/assessment`
(`mission.control`). Telling the charge is a notice, not the record: if the Cable cannot be sent the
item stays open and `source_items` lists it. See [Items are Reports](missions.md#items-are-reports).
