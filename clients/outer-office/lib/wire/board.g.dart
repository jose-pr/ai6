// Generated from the shapes in crates/ai6/src/wire.rs, which describe the board: Runs, the Operation tree and each Station's queue; a test there
// fails when it differs. To write it: cargo run -p ai6 --features cli --example settings_reference
// dart format off

/// The `WireBoardRun` shape.
class WireBoardRun {
  const WireBoardRun({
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

  factory WireBoardRun.fromJson(Map<String, dynamic> json) => WireBoardRun(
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

/// The `WireBoardOperation` shape.
class WireBoardOperation {
  const WireBoardOperation({
    required this.operationId,
    this.name,
    this.parent,
  });

  /// Operation codename.
  final String operationId;

  /// What the Operation is called (its project name); omitted when it has none.
  final String? name;

  /// The nearest Operation above it the person may read; `None` (omitted) for a root or when every ancestor is hidden from them, which are never named.
  final String? parent;

  factory WireBoardOperation.fromJson(Map<String, dynamic> json) => WireBoardOperation(
    operationId: json['operation_id'] as String,
    name: json['name'] == null ? null : json['name'] as String,
    parent: json['parent'] == null ? null : json['parent'] as String,
  );
}

/// The `WireBoardQueueEntry` shape.
class WireBoardQueueEntry {
  const WireBoardQueueEntry({
    required this.missionId,
    required this.operationId,
    this.agent,
    required this.state,
    this.failures,
    this.retryInSecs,
    this.waiting,
  });

  /// The Mission, as the entry is named to `drop` and `reload` it.
  final String missionId;

  /// The Operation it belongs to.
  final String operationId;

  /// The Agent assigned, when there is one.
  final String? agent;

  /// `queued` (waiting to start) or `recovering` (waiting to be resumed after a restart).
  final String state;

  /// Start tries that failed in a row.
  final int? failures;

  /// Seconds until the next try, while it waits out a backoff.
  final double? retryInSecs;

  /// Why it waits, when the Station knows.
  final String? waiting;

  factory WireBoardQueueEntry.fromJson(Map<String, dynamic> json) => WireBoardQueueEntry(
    missionId: json['mission_id'] as String,
    operationId: json['operation_id'] as String,
    agent: json['agent'] == null ? null : json['agent'] as String,
    state: json['state'] as String,
    failures: json['failures'] == null ? null : (json['failures'] as num).toInt(),
    retryInSecs: json['retry_in_secs'] == null ? null : (json['retry_in_secs'] as num).toDouble(),
    waiting: json['waiting'] == null ? null : json['waiting'] as String,
  );
}
