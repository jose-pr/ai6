// Generated from the shapes in crates/ai6/src/wire.rs, which describe Missions: the brief, each run, usage and where an unstarted Mission stands; a test there
// fails when it differs. To write it: cargo run -p ai6 --features cli --example settings_reference
// dart format off

/// The `WireBoardMission` shape.
class WireBoardMission {
  const WireBoardMission({
    required this.operationId,
    required this.missionId,
    required this.handle,
    this.runs = const [],
    this.brief,
    this.usage,
    this.history = const [],
    this.conversationTokens,
    this.pending,
    this.revision,
  });

  /// Project that owns the Mission.
  final String operationId;

  /// AI6 Mission ID: the Mission's UID when it came from the Registry.
  final String missionId;

  /// What the Mission is called now; its ID when the Registry names it no other way.
  final String handle;

  /// Runs registered for this Mission.
  final List<WireBoardMissionRuns> runs;

  /// Exact Mission brief and sanitized launch manifest published by AI6, when known.
  final WireBoardMissionBrief? brief;

  /// Tokens and cost the Mission's Runs consumed, from the shared Registry ledger; absent until a provider reports usage.
  final WireBoardMissionUsage? usage;

  /// Every run at the Mission, first first, from the shared Run records; empty when no Run was recorded.
  final List<WireBoardMissionHistory> history;

  /// Tokens the Mission's conversation holds, an estimate: what the Runs that resumed one provider session took in (input, output, cache writes). The Station starts a fresh session with a summary once it reaches its compaction setting.
  final int? conversationTokens;

  /// Where a Mission with no Run stands: queued, waiting, retrying a start or failed before one; absent once it has a Run.
  final WireBoardMissionPending? pending;

  /// Where the Mission stands in the Registry, which a delete may name (`if_revision`) to be refused when the Mission has moved on; given by the Mission's own route, not by lists.
  final int? revision;

  factory WireBoardMission.fromJson(Map<String, dynamic> json) => WireBoardMission(
    operationId: json['operation_id'] as String,
    missionId: json['mission_id'] as String,
    handle: json['handle'] as String,
    runs: json['runs'] == null ? const [] : [for (final item0 in json['runs'] as List<dynamic>) WireBoardMissionRuns.fromJson(item0 as Map<String, dynamic>)],
    brief: json['brief'] == null ? null : WireBoardMissionBrief.fromJson(json['brief'] as Map<String, dynamic>),
    usage: json['usage'] == null ? null : WireBoardMissionUsage.fromJson(json['usage'] as Map<String, dynamic>),
    history: json['history'] == null ? const [] : [for (final item0 in json['history'] as List<dynamic>) WireBoardMissionHistory.fromJson(item0 as Map<String, dynamic>)],
    conversationTokens: json['conversation_tokens'] == null ? null : (json['conversation_tokens'] as num).toInt(),
    pending: json['pending'] == null ? null : WireBoardMissionPending.fromJson(json['pending'] as Map<String, dynamic>),
    revision: json['revision'] == null ? null : (json['revision'] as num).toInt(),
  );
}

/// The `WireBoardMissionRuns` shape.
class WireBoardMissionRuns {
  const WireBoardMissionRuns({
    required this.operationId,
    required this.missionId,
    required this.runId,
    this.state,
    this.reason,
    required this.sequence,
    this.updatedAt,
    this.exposure = const [],
    this.stationId,
    this.agent,
  });

  /// Project that owns the Mission.
  final String operationId;

  /// AI6 Mission ID.
  final String missionId;

  /// Provider-issued resumable Run ID.
  final String runId;

  /// Latest Mission state, absent until the first lifecycle event.
  final String? state;

  /// Why AI6 holds the Run in that state, when it says: `green-ink` while a step waits for a person's approval, `budget` after a spending limit.
  final String? reason;

  /// Sequence of the latest lifecycle event, or zero before one arrives.
  final int sequence;

  /// When the latest lifecycle event arrived, as Unix seconds; the most recently updated Run of a Mission carries the Mission's current state.
  final double? updatedAt;

  /// The untrusted input the Run has read (`brief:source`, `cable:SENDER`, `tool:NAME`, `review`), from its Registry record; empty when it has read none.
  final List<String> exposure;

  /// The Station that holds, or last held, the Run, from its Registry record; absent without a Registry or before the Station records the Run.
  final String? stationId;

  /// The Agent the Mission's published brief names; absent before the brief arrives or when it names none. Every Run of a Mission carries the same one.
  final String? agent;

  factory WireBoardMissionRuns.fromJson(Map<String, dynamic> json) => WireBoardMissionRuns(
    operationId: json['operation_id'] as String,
    missionId: json['mission_id'] as String,
    runId: json['run_id'] as String,
    state: json['state'] == null ? null : json['state'] as String,
    reason: json['reason'] == null ? null : json['reason'] as String,
    sequence: (json['sequence'] as num).toInt(),
    updatedAt: json['updated_at'] == null ? null : (json['updated_at'] as num).toDouble(),
    exposure: json['exposure'] == null ? const [] : [for (final item0 in json['exposure'] as List<dynamic>) item0 as String],
    stationId: json['station_id'] == null ? null : json['station_id'] as String,
    agent: json['agent'] == null ? null : json['agent'] as String,
  );
}

/// Exact Mission brief and sanitized launch manifest published by AI6, when known.
class WireBoardMissionBrief {
  const WireBoardMissionBrief({
    this.name,
    required this.prompt,
    this.agentId,
    this.roleId,
    required this.handlerProvider,
    required this.terminalProvider,
    required this.workingDirectory,
    this.model,
    this.effort,
    this.environmentKeys = const [],
    required this.stationId,
    this.theaterId,
    required this.mode,
    this.provenance,
  });

  /// What to show beside the Mission ID: a person's title, or an issue's title as data.
  final String? name;

  /// Exact task instructions provided to the configured Agent.
  final String prompt;

  /// Configured AI6 Agent identity, if assigned.
  final String? agentId;

  /// Configured Agent role assigned to the Mission, if specified.
  final String? roleId;

  /// Guatiao AgentHandler provider identifier.
  final String handlerProvider;

  /// Guatiao terminal provider identifier.
  final String terminalProvider;

  /// Absolute working directory used for the operation.
  final String workingDirectory;

  /// Model selected by the Agent configuration, if specified.
  final String? model;

  /// Reasoning effort selected by the Agent configuration, if specified.
  final String? effort;

  /// Environment variable names only; values are never published.
  final List<String> environmentKeys;

  /// The Station that supervises the Run.
  final String stationId;

  /// The Theater the harness runs in, when the Station knows it.
  final String? theaterId;

  /// Whether the harness runs on the Theater (`field`) or on the Station, acting on the Theater through its transport (`remote-hands`).
  final String mode;

  /// Where the Mission's brief came from (`origin` `operator`, `source`, `sleeper`, `proposal` or `registry_drop`, with who asked), as the Station recorded it; absent for a Mission started directly on a Station.
  final WireBoardMissionBriefProvenance? provenance;

  factory WireBoardMissionBrief.fromJson(Map<String, dynamic> json) => WireBoardMissionBrief(
    name: json['name'] == null ? null : json['name'] as String,
    prompt: json['prompt'] as String,
    agentId: json['agent_id'] == null ? null : json['agent_id'] as String,
    roleId: json['role_id'] == null ? null : json['role_id'] as String,
    handlerProvider: json['handler_provider'] as String,
    terminalProvider: json['terminal_provider'] as String,
    workingDirectory: json['working_directory'] as String,
    model: json['model'] == null ? null : json['model'] as String,
    effort: json['effort'] == null ? null : json['effort'] as String,
    environmentKeys: json['environment_keys'] == null ? const [] : [for (final item0 in json['environment_keys'] as List<dynamic>) item0 as String],
    stationId: json['station_id'] as String,
    theaterId: json['theater_id'] == null ? null : json['theater_id'] as String,
    mode: json['mode'] as String,
    provenance: json['provenance'] == null ? null : WireBoardMissionBriefProvenance.fromJson(json['provenance'] as Map<String, dynamic>),
  );
}

/// Where the Mission's brief came from (`origin` `operator`, `source`, `sleeper`, `proposal` or `registry_drop`, with who asked), as the Station recorded it; absent for a Mission started directly on a Station.
class WireBoardMissionBriefProvenance {
  const WireBoardMissionBriefProvenance({
    required this.origin,
    this.principal,
    this.reference,
    this.itemUrl,
    required this.receivedAt,
    required this.receivedBy,
    required this.digest,
  });

  /// What kind of entry point accepted the brief.
  final String origin;

  /// Who asked, as AI6 authenticated it: the person's ID, the Source provider, the Sleeper's name, the proposing Agent. `None` for a registry drop.
  final String? principal;

  /// What identifies the request at its principal: the Source item, the Sleeper definition's fingerprint, the proposing Run.
  final String? reference;

  /// The Source item's link, when it has one.
  final String? itemUrl;

  /// When the brief was accepted, as Unix seconds.
  final int receivedAt;

  /// The Station, or `universal-exports` for the gateway, that accepted it.
  final String receivedBy;

  /// `sha256:HEX` of the whole brief record as stored ([`record_digest`]): any change to it after it was accepted, its Operation, assignment, data or text, drops the provenance.
  final String digest;

  factory WireBoardMissionBriefProvenance.fromJson(Map<String, dynamic> json) => WireBoardMissionBriefProvenance(
    origin: json['origin'] as String,
    principal: json['principal'] == null ? null : json['principal'] as String,
    reference: json['reference'] == null ? null : json['reference'] as String,
    itemUrl: json['item_url'] == null ? null : json['item_url'] as String,
    receivedAt: (json['received_at'] as num).toInt(),
    receivedBy: json['received_by'] as String,
    digest: json['digest'] as String,
  );
}

/// Tokens and cost the Mission's Runs consumed, from the shared Registry ledger; absent until a provider reports usage.
class WireBoardMissionUsage {
  const WireBoardMissionUsage({
    required this.total,
    this.runs = const {},
    this.dailyCostMicroUsd = const {},
  });

  /// Everything the Mission's Runs consumed.
  final WireBoardMissionUsageTotal total;

  /// Each Run's share, keyed by AI6 Run ID.
  final Map<String, WireBoardMissionUsageRuns> runs;

  /// Cost per UTC day (`YYYY-MM-DD`) in micro-dollars, for the last few days.
  final Map<String, int> dailyCostMicroUsd;

  factory WireBoardMissionUsage.fromJson(Map<String, dynamic> json) => WireBoardMissionUsage(
    total: WireBoardMissionUsageTotal.fromJson(json['total'] as Map<String, dynamic>),
    runs: json['runs'] == null ? const {} : {for (final entry in (json['runs'] as Map<String, dynamic>).entries) entry.key: WireBoardMissionUsageRuns.fromJson(entry.value as Map<String, dynamic>)},
    dailyCostMicroUsd: json['daily_cost_micro_usd'] == null ? const {} : {for (final entry in (json['daily_cost_micro_usd'] as Map<String, dynamic>).entries) entry.key: (entry.value as num).toInt()},
  );
}

/// Everything the Mission's Runs consumed.
class WireBoardMissionUsageTotal {
  const WireBoardMissionUsageTotal({
    this.input,
    this.output,
    this.cacheRead,
    this.cacheWrite,
    this.costMicroUsd,
  });

  /// Prompt tokens that were not served from the cache.
  final int? input;

  /// Tokens the model generated.
  final int? output;

  /// Prompt tokens read from the provider's cache.
  final int? cacheRead;

  /// Prompt tokens written to the provider's cache.
  final int? cacheWrite;

  /// Cost in millionths of a dollar.
  final int? costMicroUsd;

  factory WireBoardMissionUsageTotal.fromJson(Map<String, dynamic> json) => WireBoardMissionUsageTotal(
    input: json['input'] == null ? null : (json['input'] as num).toInt(),
    output: json['output'] == null ? null : (json['output'] as num).toInt(),
    cacheRead: json['cache_read'] == null ? null : (json['cache_read'] as num).toInt(),
    cacheWrite: json['cache_write'] == null ? null : (json['cache_write'] as num).toInt(),
    costMicroUsd: json['cost_micro_usd'] == null ? null : (json['cost_micro_usd'] as num).toInt(),
  );
}

/// The `WireBoardMissionUsageRuns` shape.
class WireBoardMissionUsageRuns {
  const WireBoardMissionUsageRuns({
    this.input,
    this.output,
    this.cacheRead,
    this.cacheWrite,
    this.costMicroUsd,
  });

  /// Prompt tokens that were not served from the cache.
  final int? input;

  /// Tokens the model generated.
  final int? output;

  /// Prompt tokens read from the provider's cache.
  final int? cacheRead;

  /// Prompt tokens written to the provider's cache.
  final int? cacheWrite;

  /// Cost in millionths of a dollar.
  final int? costMicroUsd;

  factory WireBoardMissionUsageRuns.fromJson(Map<String, dynamic> json) => WireBoardMissionUsageRuns(
    input: json['input'] == null ? null : (json['input'] as num).toInt(),
    output: json['output'] == null ? null : (json['output'] as num).toInt(),
    cacheRead: json['cache_read'] == null ? null : (json['cache_read'] as num).toInt(),
    cacheWrite: json['cache_write'] == null ? null : (json['cache_write'] as num).toInt(),
    costMicroUsd: json['cost_micro_usd'] == null ? null : (json['cost_micro_usd'] as num).toInt(),
  );
}

/// The `WireBoardMissionHistory` shape.
class WireBoardMissionHistory {
  const WireBoardMissionHistory({
    required this.number,
    required this.runId,
    this.handle,
    this.providerId,
    this.predecessor,
    required this.station,
    this.theater,
    required this.status,
    this.lost,
    this.checkpointBranch,
    this.route,
    this.account,
    this.state,
    this.changes,
    this.verdict,
    this.deliverables = const [],
    this.evidence = const [],
    this.probeRequested,
    this.recommendation,
    this.starts = const [],
    this.finalReport,
  });

  /// Which try at the Mission this is, starting at 1.
  final int number;

  /// AI6's Run ID: the run's UID.
  final String runId;

  /// The run's handle, `<mission handle>.<run>`, as the Mission was called when it opened.
  final String? handle;

  /// The provider's Run ID, once issued.
  final String? providerId;

  /// The AI6 Run ID of the run this one replaced.
  final String? predecessor;

  /// The Station that holds, or last held, the Run.
  final String station;

  /// The Theater the harness ran in.
  final String? theater;

  /// `active`, `parked`, `ended` or `lost`.
  final String status;

  /// Why the run was lost; set only when `status` is `lost`.
  final String? lost;

  /// The branch its work was last checkpointed to, when it was.
  final String? checkpointBranch;

  /// The handler, model and pool it ran on, once it was launched.
  final WireBoardMissionHistoryRoute? route;

  /// The account it drew from, when it drew from a pool.
  final WireBoardMissionHistoryAccount? account;

  /// How its Mission stood at the Run's last write (`done`, `failed`, ...), when recorded.
  final String? state;

  /// How many changes its safe house reported at the end: `0` for a Run that made none, absent when none was reported.
  final int? changes;

  /// What a person found when they checked how it ended.
  final WireBoardMissionHistoryVerdict? verdict;

  /// What the Mission was to deliver, as `kind` or `kind:target`, once the run ended done and went to be verified.
  final List<String> deliverables;

  /// What the Station's probes found of those, oldest first.
  final List<WireBoardMissionHistoryEvidence> evidence;

  /// When a probe was asked for, as Unix seconds, until the Station has run it.
  final double? probeRequested;

  /// What an Operation's charge at `desk` clearance advises for the verifying run, which a person confirms by deciding it the same way.
  final WireBoardMissionHistoryRecommendation? recommendation;

  /// Every start of the run, oldest first: the handler, Station, history and prompt each was given. The prompt's excerpt is data.
  final List<WireBoardMissionHistoryStarts> starts;

  /// The last message its Agent ended a turn with, as data. Only one Mission's detail has it: each can be as long as `[registry.limits.runs] final_report_bytes`.
  final String? finalReport;

  factory WireBoardMissionHistory.fromJson(Map<String, dynamic> json) => WireBoardMissionHistory(
    number: (json['number'] as num).toInt(),
    runId: json['run_id'] as String,
    handle: json['handle'] == null ? null : json['handle'] as String,
    providerId: json['provider_id'] == null ? null : json['provider_id'] as String,
    predecessor: json['predecessor'] == null ? null : json['predecessor'] as String,
    station: json['station'] as String,
    theater: json['theater'] == null ? null : json['theater'] as String,
    status: json['status'] as String,
    lost: json['lost'] == null ? null : json['lost'] as String,
    checkpointBranch: json['checkpoint_branch'] == null ? null : json['checkpoint_branch'] as String,
    route: json['route'] == null ? null : WireBoardMissionHistoryRoute.fromJson(json['route'] as Map<String, dynamic>),
    account: json['account'] == null ? null : WireBoardMissionHistoryAccount.fromJson(json['account'] as Map<String, dynamic>),
    state: json['state'] == null ? null : json['state'] as String,
    changes: json['changes'] == null ? null : (json['changes'] as num).toInt(),
    verdict: json['verdict'] == null ? null : WireBoardMissionHistoryVerdict.fromJson(json['verdict'] as Map<String, dynamic>),
    deliverables: json['deliverables'] == null ? const [] : [for (final item0 in json['deliverables'] as List<dynamic>) item0 as String],
    evidence: json['evidence'] == null ? const [] : [for (final item0 in json['evidence'] as List<dynamic>) WireBoardMissionHistoryEvidence.fromJson(item0 as Map<String, dynamic>)],
    probeRequested: json['probe_requested'] == null ? null : (json['probe_requested'] as num).toDouble(),
    recommendation: json['recommendation'] == null ? null : WireBoardMissionHistoryRecommendation.fromJson(json['recommendation'] as Map<String, dynamic>),
    starts: json['starts'] == null ? const [] : [for (final item0 in json['starts'] as List<dynamic>) WireBoardMissionHistoryStarts.fromJson(item0 as Map<String, dynamic>)],
    finalReport: json['final_report'] == null ? null : json['final_report'] as String,
  );
}

/// The handler, model and pool it ran on, once it was launched.
class WireBoardMissionHistoryRoute {
  const WireBoardMissionHistoryRoute({
    required this.handler,
    this.model,
    this.pool,
  });

  /// The AgentHandler provider.
  final String handler;

  /// The model, when the route or its Agent names one.
  final String? model;

  /// The pool the route names, when it names one.
  final String? pool;

  factory WireBoardMissionHistoryRoute.fromJson(Map<String, dynamic> json) => WireBoardMissionHistoryRoute(
    handler: json['handler'] as String,
    model: json['model'] == null ? null : json['model'] as String,
    pool: json['pool'] == null ? null : json['pool'] as String,
  );
}

/// The account it drew from, when it drew from a pool.
class WireBoardMissionHistoryAccount {
  const WireBoardMissionHistoryAccount({
    required this.pool,
    required this.account,
  });

  /// The pool ID.
  final String pool;

  /// The account's name in the pool.
  final String account;

  factory WireBoardMissionHistoryAccount.fromJson(Map<String, dynamic> json) => WireBoardMissionHistoryAccount(
    pool: json['pool'] as String,
    account: json['account'] as String,
  );
}

/// What a person found when they checked how it ended.
class WireBoardMissionHistoryVerdict {
  const WireBoardMissionHistoryVerdict({
    required this.verdict,
    this.note,
    this.amendment,
    required this.by,
    required this.at,
  });

  /// What they found.
  final String verdict;

  /// Why, in their words.
  final String? note;

  /// For a redispatch, what the next run is told beyond its brief and the reason.
  final String? amendment;

  /// The authenticated person.
  final String by;

  /// When, as Unix seconds.
  final double at;

  factory WireBoardMissionHistoryVerdict.fromJson(Map<String, dynamic> json) => WireBoardMissionHistoryVerdict(
    verdict: json['verdict'] as String,
    note: json['note'] == null ? null : json['note'] as String,
    amendment: json['amendment'] == null ? null : json['amendment'] as String,
    by: json['by'] as String,
    at: (json['at'] as num).toDouble(),
  );
}

/// The `WireBoardMissionHistoryEvidence` shape.
class WireBoardMissionHistoryEvidence {
  const WireBoardMissionHistoryEvidence({
    required this.deliverable,
    required this.result,
    required this.detail,
    required this.at,
  });

  /// What was probed.
  final String deliverable;

  /// What was found.
  final String result;

  /// What was read, in a line: the name that is missing, the address that answered. It may quote what a tracker or a server said, so it is data.
  final String detail;

  /// When the probe ran, as Unix seconds.
  final double at;

  factory WireBoardMissionHistoryEvidence.fromJson(Map<String, dynamic> json) => WireBoardMissionHistoryEvidence(
    deliverable: json['deliverable'] as String,
    result: json['result'] as String,
    detail: json['detail'] as String,
    at: (json['at'] as num).toDouble(),
  );
}

/// What an Operation's charge at `desk` clearance advises for the verifying run, which a person confirms by deciding it the same way.
class WireBoardMissionHistoryRecommendation {
  const WireBoardMissionHistoryRecommendation({
    required this.verdict,
    this.note,
    this.amendment,
    required this.by,
    required this.at,
  });

  /// What they found.
  final String verdict;

  /// Why, in their words.
  final String? note;

  /// For a redispatch, what the next run is told beyond its brief and the reason.
  final String? amendment;

  /// The authenticated person.
  final String by;

  /// When, as Unix seconds.
  final double at;

  factory WireBoardMissionHistoryRecommendation.fromJson(Map<String, dynamic> json) => WireBoardMissionHistoryRecommendation(
    verdict: json['verdict'] as String,
    note: json['note'] == null ? null : json['note'] as String,
    amendment: json['amendment'] == null ? null : json['amendment'] as String,
    by: json['by'] as String,
    at: (json['at'] as num).toDouble(),
  );
}

/// The `WireBoardMissionHistoryStarts` shape.
class WireBoardMissionHistoryStarts {
  const WireBoardMissionHistoryStarts({
    required this.at,
    required this.handler,
    required this.station,
    this.history,
    required this.prompt,
  });

  /// When the harness was started, as Unix seconds.
  final double at;

  /// The AgentHandler provider that was started.
  final String handler;

  /// The Station that started it.
  final String station;

  /// Where its conversation came from.
  final Object? history;

  /// What it was told.
  final WireBoardMissionHistoryStartsPrompt prompt;

  factory WireBoardMissionHistoryStarts.fromJson(Map<String, dynamic> json) => WireBoardMissionHistoryStarts(
    at: (json['at'] as num).toDouble(),
    handler: json['handler'] as String,
    station: json['station'] as String,
    history: json['history'],
    prompt: WireBoardMissionHistoryStartsPrompt.fromJson(json['prompt'] as Map<String, dynamic>),
  );
}

/// What it was told.
class WireBoardMissionHistoryStartsPrompt {
  const WireBoardMissionHistoryStartsPrompt({
    required this.excerpt,
    required this.chars,
    required this.sha256,
  });

  /// The first characters of the prompt, as many as `[registry.limits.runs] prompt_excerpt_chars` allows.
  final String excerpt;

  /// Characters in the whole prompt.
  final int chars;

  /// Lowercase hex SHA-256 of the whole prompt's UTF-8 bytes.
  final String sha256;

  factory WireBoardMissionHistoryStartsPrompt.fromJson(Map<String, dynamic> json) => WireBoardMissionHistoryStartsPrompt(
    excerpt: json['excerpt'] as String,
    chars: (json['chars'] as num).toInt(),
    sha256: json['sha256'] as String,
  );
}

/// Where a Mission with no Run stands: queued, waiting, retrying a start or failed before one; absent once it has a Run.
class WireBoardMissionPending {
  const WireBoardMissionPending({
    required this.state,
    required this.kind,
    this.reason,
    required this.failures,
    this.retryAt,
    this.agent,
    this.station,
    this.name,
    this.at,
    this.placement,
  });

  /// `queued` (waiting for a Station to start it) or `failed` (it failed before a harness started).
  final String state;

  /// `unplaced` (no Station has taken its brief), `waiting` (held back, with the reason), `retrying` (a start failed and will be tried again), `recovering` (waiting to be resumed after a restart), `queued`, or `failed`.
  final String kind;

  /// Why it waits, why its last start failed, or why it failed.
  final String? reason;

  /// Start tries that failed in a row.
  final int failures;

  /// When the next try is due, as Unix seconds, while it waits out a backoff.
  final double? retryAt;

  /// The Agent assigned, when there is one.
  final String? agent;

  /// The Station that holds it; absent for a brief no Station has taken.
  final String? station;

  /// What to show beside its handle: the brief's name.
  final String? name;

  /// When the Registry last said so, as Unix seconds.
  final double? at;

  /// Whether it failed placement: no Agent could take its brief, so it never became a Mission.
  final bool? placement;

  factory WireBoardMissionPending.fromJson(Map<String, dynamic> json) => WireBoardMissionPending(
    state: json['state'] as String,
    kind: json['kind'] as String,
    reason: json['reason'] == null ? null : json['reason'] as String,
    failures: (json['failures'] as num).toInt(),
    retryAt: json['retry_at'] == null ? null : (json['retry_at'] as num).toDouble(),
    agent: json['agent'] == null ? null : json['agent'] as String,
    station: json['station'] == null ? null : json['station'] as String,
    name: json['name'] == null ? null : json['name'] as String,
    at: json['at'] == null ? null : (json['at'] as num).toDouble(),
    placement: json['placement'] == null ? null : json['placement'] as bool,
  );
}
