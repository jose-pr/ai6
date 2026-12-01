// Generated from the shapes in crates/ai6/src/wire.rs, which describe Stations: the board of Stations, their Theaters, health and settings reports; a test there
// fails when it differs. To write it: cargo run -p ai6 --features cli --example settings_reference
// dart format off

/// The `WireStationBoard` shape.
class WireStationBoard {
  const WireStationBoard({
    this.stations = const [],
    this.headquartersStation,
    this.gatewayDegraded = const [],
    this.gatewaySettingsStatus = const [],
    this.operations = const [],
  });

  /// Registered daemon Stations visible through an authorized Operation.
  final List<WireStationBoardStations> stations;

  /// Current elected Headquarters Station, when visible and its lease is live.
  final String? headquartersStation;

  /// What keeps the gateway itself from being whole while it serves: a stored record it left out, a part of its settings file it refused. Empty when it is whole, and for a person who reads no Station.
  final List<WireStationBoardGatewayDegraded> gatewayDegraded;

  /// The gateway's effective settings and credential reach reported to Station readers.
  final List<WireStationBoardGatewaySettingsStatus> gatewaySettingsStatus;

  /// The Operations the person may read, from the Stations and the tree of Operations they publish, each with its nearest readable ancestor.
  final List<WireStationBoardOperations> operations;

  factory WireStationBoard.fromJson(Map<String, dynamic> json) => WireStationBoard(
    stations: json['stations'] == null ? const [] : [for (final item0 in json['stations'] as List<dynamic>) WireStationBoardStations.fromJson(item0 as Map<String, dynamic>)],
    headquartersStation: json['headquarters_station'] == null ? null : json['headquarters_station'] as String,
    gatewayDegraded: json['gateway_degraded'] == null ? const [] : [for (final item0 in json['gateway_degraded'] as List<dynamic>) WireStationBoardGatewayDegraded.fromJson(item0 as Map<String, dynamic>)],
    gatewaySettingsStatus: json['gateway_settings_status'] == null ? const [] : [for (final item0 in json['gateway_settings_status'] as List<dynamic>) WireStationBoardGatewaySettingsStatus.fromJson(item0 as Map<String, dynamic>)],
    operations: json['operations'] == null ? const [] : [for (final item0 in json['operations'] as List<dynamic>) WireStationBoardOperations.fromJson(item0 as Map<String, dynamic>)],
  );
}

/// The `WireStationBoardStations` shape.
class WireStationBoardStations {
  const WireStationBoardStations({
    required this.stationId,
    this.handlers = const [],
    required this.healthy,
    required this.headquarters,
    required this.seen,
    this.roles = const [],
    required this.running,
    required this.capacity,
    this.operations = const [],
    this.theaters = const [],
    this.resources,
    this.config,
    this.headOfStation,
    this.issuesWeakened = const [],
    this.peersWeakened = const [],
    this.settingsStatus = const [],
    this.bootstrapWeakened = const [],
    this.tlsWeakened = const [],
    this.agentsWeakened = const [],
    this.pluginsWeakened = const [],
    this.assistantWeakened = const [],
    this.cablesWeakened = const [],
    this.secretsWeakened = const [],
    this.degraded = const [],
    this.queue = const [],
  });

  /// Daemon Station identity.
  final String stationId;

  /// The Agent handlers it has loaded, as it reported at check-in.
  final List<String> handlers;

  /// Whether the latest check-in is within the 45-second health window.
  final bool healthy;

  /// Whether this Station currently holds the elected Headquarters lease.
  final bool headquarters;

  /// Unix timestamp of the last Station check-in.
  final double seen;

  /// Station roles reported at check-in.
  final List<String> roles;

  /// Active runs reported at check-in.
  final int running;

  /// Mission execution capacity reported at check-in.
  final int capacity;

  /// Operations visible to this user that the Station can host.
  final List<String> operations;

  /// Theaters the Station reaches; its own host is always the `local` Theater.
  final List<WireStationBoardStationsTheaters> theaters;

  /// The host's CPUs, load and memory as the Station last sampled them, with the sample time; absent from a Station that does not report them.
  final WireStationBoardStationsResources? resources;

  /// The configuration the Station runs: its roster revision, what it refused and which changed files wait for a restart; absent from a Station that does not report it.
  final WireStationBoardStationsConfig? config;

  /// The latest report its Head of Station filed: a summary and typed findings; absent until one is filed.
  final WireStationBoardStationsHeadOfStation? headOfStation;

  /// Each Operation's issue settings looser than the default, one line each.
  final List<String> issuesWeakened;

  /// Peer-pairing settings looser than the strict defaults, one line each; empty when whole or when the caller may not read the Station.
  final List<String> peersWeakened;

  /// Classified settings reported by a Station that supports them.
  final List<WireStationBoardStationsSettingsStatus> settingsStatus;

  /// Original named check-in lists, for clients that read the unclassified reports.
  final List<String> bootstrapWeakened;

  /// Original Station TLS policy report.
  final List<String> tlsWeakened;

  /// Original handler settings report.
  final List<String> agentsWeakened;

  /// Original plugin scan report.
  final List<String> pluginsWeakened;

  /// Original Moneypenny settings report.
  final List<String> assistantWeakened;

  /// Original Cable relay settings report.
  final List<String> cablesWeakened;

  /// Original sealing trust report.
  final List<String> secretsWeakened;

  /// What keeps the Station from being whole while it runs: a refused library, a Source it cannot poll or write to, Runs making no progress. Empty when it is whole; only a person who reads the Station sees it.
  final List<WireStationBoardStationsDegraded> degraded;

  /// The Missions waiting in the Station's own queue, to start or to be resumed, of the Operations this user may read.
  final List<WireStationBoardStationsQueue> queue;

  factory WireStationBoardStations.fromJson(Map<String, dynamic> json) => WireStationBoardStations(
    stationId: json['station_id'] as String,
    handlers: json['handlers'] == null ? const [] : [for (final item0 in json['handlers'] as List<dynamic>) item0 as String],
    healthy: json['healthy'] as bool,
    headquarters: json['headquarters'] as bool,
    seen: (json['seen'] as num).toDouble(),
    roles: json['roles'] == null ? const [] : [for (final item0 in json['roles'] as List<dynamic>) item0 as String],
    running: (json['running'] as num).toInt(),
    capacity: (json['capacity'] as num).toInt(),
    operations: json['operations'] == null ? const [] : [for (final item0 in json['operations'] as List<dynamic>) item0 as String],
    theaters: json['theaters'] == null ? const [] : [for (final item0 in json['theaters'] as List<dynamic>) WireStationBoardStationsTheaters.fromJson(item0 as Map<String, dynamic>)],
    resources: json['resources'] == null ? null : WireStationBoardStationsResources.fromJson(json['resources'] as Map<String, dynamic>),
    config: json['config'] == null ? null : WireStationBoardStationsConfig.fromJson(json['config'] as Map<String, dynamic>),
    headOfStation: json['head_of_station'] == null ? null : WireStationBoardStationsHeadOfStation.fromJson(json['head_of_station'] as Map<String, dynamic>),
    issuesWeakened: json['issues_weakened'] == null ? const [] : [for (final item0 in json['issues_weakened'] as List<dynamic>) item0 as String],
    peersWeakened: json['peers_weakened'] == null ? const [] : [for (final item0 in json['peers_weakened'] as List<dynamic>) item0 as String],
    settingsStatus: json['settings_status'] == null ? const [] : [for (final item0 in json['settings_status'] as List<dynamic>) WireStationBoardStationsSettingsStatus.fromJson(item0 as Map<String, dynamic>)],
    bootstrapWeakened: json['bootstrap_weakened'] == null ? const [] : [for (final item0 in json['bootstrap_weakened'] as List<dynamic>) item0 as String],
    tlsWeakened: json['tls_weakened'] == null ? const [] : [for (final item0 in json['tls_weakened'] as List<dynamic>) item0 as String],
    agentsWeakened: json['agents_weakened'] == null ? const [] : [for (final item0 in json['agents_weakened'] as List<dynamic>) item0 as String],
    pluginsWeakened: json['plugins_weakened'] == null ? const [] : [for (final item0 in json['plugins_weakened'] as List<dynamic>) item0 as String],
    assistantWeakened: json['assistant_weakened'] == null ? const [] : [for (final item0 in json['assistant_weakened'] as List<dynamic>) item0 as String],
    cablesWeakened: json['cables_weakened'] == null ? const [] : [for (final item0 in json['cables_weakened'] as List<dynamic>) item0 as String],
    secretsWeakened: json['secrets_weakened'] == null ? const [] : [for (final item0 in json['secrets_weakened'] as List<dynamic>) item0 as String],
    degraded: json['degraded'] == null ? const [] : [for (final item0 in json['degraded'] as List<dynamic>) WireStationBoardStationsDegraded.fromJson(item0 as Map<String, dynamic>)],
    queue: json['queue'] == null ? const [] : [for (final item0 in json['queue'] as List<dynamic>) WireStationBoardStationsQueue.fromJson(item0 as Map<String, dynamic>)],
  );
}

/// The `WireStationBoardStationsTheaters` shape.
class WireStationBoardStationsTheaters {
  const WireStationBoardStationsTheaters({
    required this.id,
    required this.access,
    this.host,
    this.provider,
    this.labels = const {},
    this.capabilities,
    required this.agents,
    required this.egress,
    this.harnesses = const [],
    this.workdir,
    this.unavailable,
    this.weakened = const [],
    this.settingsStatus = const [],
    this.requires,
    this.report,
    this.madeFor,
    this.resources,
    this.runs,
  });

  /// Theater identifier.
  final String id;

  /// How the Station reaches it: `local`, `ssh` or `transport`.
  final String access;

  /// SSH host, for an `ssh` Theater.
  final String? host;

  /// The transport provider, for a `transport` Theater.
  final String? provider;

  /// Theater labels.
  final Map<String, String> labels;

  /// What the Station's transport can do on the Theater: `terminal`, `run`, `files`, `forward`, and the host's `os` and `arch` when known. Absent from a Station that does not report it.
  final WireStationBoardStationsTheatersCapabilities? capabilities;

  /// Where the harness may run: `auto`, `local` or `remote-hands`.
  final String agents;

  /// How the Theater reaches the provider's API: `direct`, `proxy`, `station` or `none`.
  final String egress;

  /// Harnesses installed on the Theater, as declared.
  final List<String> harnesses;

  /// The directory a remote-hands Mission works in when its Operation names no path.
  final String? workdir;

  /// Why the Station cannot reach the Theater now, when it cannot.
  final String? unavailable;

  /// Settings looser than their defaults, and credentials found on the Theater outside AI6's leases.
  final List<String> weakened;

  /// Classified reports for the Theater, including ambient credentials detected by its probe.
  final List<WireStationBoardStationsTheatersSettingsStatus> settingsStatus;

  /// What the Theater must have before Runs run there.
  final Object? requires;

  /// What the Station's last probe found there: versions, free space, unmet requirements.
  final Object? report;

  /// The Mission an ephemeral Theater was made for.
  final String? madeFor;

  /// Its CPUs, load and memory as last sampled, with the sample time; absent until a sample succeeds.
  final WireStationBoardStationsTheatersResources? resources;

  /// Runs the Station is running there; omitted when none.
  final int? runs;

  factory WireStationBoardStationsTheaters.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheaters(
    id: json['id'] as String,
    access: json['access'] as String,
    host: json['host'] == null ? null : json['host'] as String,
    provider: json['provider'] == null ? null : json['provider'] as String,
    labels: json['labels'] == null ? const {} : {for (final entry in (json['labels'] as Map<String, dynamic>).entries) entry.key: entry.value as String},
    capabilities: json['capabilities'] == null ? null : WireStationBoardStationsTheatersCapabilities.fromJson(json['capabilities'] as Map<String, dynamic>),
    agents: json['agents'] as String,
    egress: json['egress'] as String,
    harnesses: json['harnesses'] == null ? const [] : [for (final item0 in json['harnesses'] as List<dynamic>) item0 as String],
    workdir: json['workdir'] == null ? null : json['workdir'] as String,
    unavailable: json['unavailable'] == null ? null : json['unavailable'] as String,
    weakened: json['weakened'] == null ? const [] : [for (final item0 in json['weakened'] as List<dynamic>) item0 as String],
    settingsStatus: json['settings_status'] == null ? const [] : [for (final item0 in json['settings_status'] as List<dynamic>) WireStationBoardStationsTheatersSettingsStatus.fromJson(item0 as Map<String, dynamic>)],
    requires: json['requires'],
    report: json['report'],
    madeFor: json['made_for'] == null ? null : json['made_for'] as String,
    resources: json['resources'] == null ? null : WireStationBoardStationsTheatersResources.fromJson(json['resources'] as Map<String, dynamic>),
    runs: json['runs'] == null ? null : (json['runs'] as num).toInt(),
  );
}

/// What the Station's transport can do on the Theater: `terminal`, `run`, `files`, `forward`, and the host's `os` and `arch` when known. Absent from a Station that does not report it.
class WireStationBoardStationsTheatersCapabilities {
  const WireStationBoardStationsTheatersCapabilities({
    this.terminal,
    this.run,
    this.files,
    this.forward,
    this.os,
    this.arch,
    this.notes = const [],
  });

  /// [`Transport::open_terminal`] works.
  final bool? terminal;

  /// [`Transport::run`] works.
  final bool? run;

  /// [`Transport::read_file`], [`Transport::write_file`] and [`Transport::list_dir`] work.
  final bool? files;

  /// [`Transport::forward`] works.
  final bool? forward;

  /// The host's operating system, when known.
  final String? os;

  /// The host's CPU architecture, when known.
  final String? arch;

  /// Facts an operator should see, such as the host key trusted on first use.
  final List<String> notes;

  factory WireStationBoardStationsTheatersCapabilities.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheatersCapabilities(
    terminal: json['terminal'] == null ? null : json['terminal'] as bool,
    run: json['run'] == null ? null : json['run'] as bool,
    files: json['files'] == null ? null : json['files'] as bool,
    forward: json['forward'] == null ? null : json['forward'] as bool,
    os: json['os'] == null ? null : json['os'] as String,
    arch: json['arch'] == null ? null : json['arch'] as String,
    notes: json['notes'] == null ? const [] : [for (final item0 in json['notes'] as List<dynamic>) item0 as String],
  );
}

/// The `WireStationBoardStationsTheatersSettingsStatus` shape.
class WireStationBoardStationsTheatersSettingsStatus {
  const WireStationBoardStationsTheatersSettingsStatus({
    required this.classValue,
    required this.text,
    this.operation,
  });

  /// The reason this notice is shown.
  final String classValue;

  /// The effective value and default, or a description of the exposure or fallback.
  final String text;

  /// Operation whose settings this notice describes, when it is scoped to one.
  final String? operation;

  factory WireStationBoardStationsTheatersSettingsStatus.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheatersSettingsStatus(
    classValue: json['class'] as String,
    text: json['text'] as String,
    operation: json['operation'] == null ? null : json['operation'] as String,
  );
}

/// Its CPUs, load and memory as last sampled, with the sample time; absent until a sample succeeds.
class WireStationBoardStationsTheatersResources {
  const WireStationBoardStationsTheatersResources({
    this.cpus,
    this.cpuPercent,
    this.load1m,
    this.memoryTotalMb,
    this.memoryAvailableMb,
    this.sampledAt,
  });

  /// CPUs available: the host's count, or a fraction under a container's CPU quota.
  final double? cpus;

  /// How busy the CPUs were since the previous sample, 0 to 100.
  final double? cpuPercent;

  /// The one-minute load average; Windows has none.
  final double? load1m;

  /// Memory in MiB: the host's, or a container's memory limit when lower.
  final int? memoryTotalMb;

  /// Memory in MiB that new work can still use.
  final int? memoryAvailableMb;

  /// When it was sampled, as Unix seconds.
  final int? sampledAt;

  factory WireStationBoardStationsTheatersResources.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheatersResources(
    cpus: json['cpus'] == null ? null : (json['cpus'] as num).toDouble(),
    cpuPercent: json['cpu_percent'] == null ? null : (json['cpu_percent'] as num).toDouble(),
    load1m: json['load_1m'] == null ? null : (json['load_1m'] as num).toDouble(),
    memoryTotalMb: json['memory_total_mb'] == null ? null : (json['memory_total_mb'] as num).toInt(),
    memoryAvailableMb: json['memory_available_mb'] == null ? null : (json['memory_available_mb'] as num).toInt(),
    sampledAt: json['sampled_at'] == null ? null : (json['sampled_at'] as num).toInt(),
  );
}

/// The host's CPUs, load and memory as the Station last sampled them, with the sample time; absent from a Station that does not report them.
class WireStationBoardStationsResources {
  const WireStationBoardStationsResources({
    this.cpus,
    this.cpuPercent,
    this.load1m,
    this.memoryTotalMb,
    this.memoryAvailableMb,
    this.sampledAt,
  });

  /// CPUs available: the host's count, or a fraction under a container's CPU quota.
  final double? cpus;

  /// How busy the CPUs were since the previous sample, 0 to 100.
  final double? cpuPercent;

  /// The one-minute load average; Windows has none.
  final double? load1m;

  /// Memory in MiB: the host's, or a container's memory limit when lower.
  final int? memoryTotalMb;

  /// Memory in MiB that new work can still use.
  final int? memoryAvailableMb;

  /// When it was sampled, as Unix seconds.
  final int? sampledAt;

  factory WireStationBoardStationsResources.fromJson(Map<String, dynamic> json) => WireStationBoardStationsResources(
    cpus: json['cpus'] == null ? null : (json['cpus'] as num).toDouble(),
    cpuPercent: json['cpu_percent'] == null ? null : (json['cpu_percent'] as num).toDouble(),
    load1m: json['load_1m'] == null ? null : (json['load_1m'] as num).toDouble(),
    memoryTotalMb: json['memory_total_mb'] == null ? null : (json['memory_total_mb'] as num).toInt(),
    memoryAvailableMb: json['memory_available_mb'] == null ? null : (json['memory_available_mb'] as num).toInt(),
    sampledAt: json['sampled_at'] == null ? null : (json['sampled_at'] as num).toInt(),
  );
}

/// The configuration the Station runs: its roster revision, what it refused and which changed files wait for a restart; absent from a Station that does not report it.
class WireStationBoardStationsConfig {
  const WireStationBoardStationsConfig({
    this.revision,
    this.refused = const [],
    this.needsRestart = const [],
  });

  /// The [`ConfigRevision`] it runs, in decimal: a digest can pass the 2^53 a JSON number holds exactly.
  final String? revision;

  /// Why it refused the newest configuration, while it keeps running the last good one.
  final List<String> refused;

  /// Families changed since it started that only a restart applies, such as `theater`, or files a Station still reads beside its provider, such as `cables.toml`.
  final List<String> needsRestart;

  factory WireStationBoardStationsConfig.fromJson(Map<String, dynamic> json) => WireStationBoardStationsConfig(
    revision: json['revision'] == null ? null : json['revision'] as String,
    refused: json['refused'] == null ? const [] : [for (final item0 in json['refused'] as List<dynamic>) item0 as String],
    needsRestart: json['needs_restart'] == null ? const [] : [for (final item0 in json['needs_restart'] as List<dynamic>) item0 as String],
  );
}

/// The latest report its Head of Station filed: a summary and typed findings; absent until one is filed.
class WireStationBoardStationsHeadOfStation {
  const WireStationBoardStationsHeadOfStation({
    required this.station,
    required this.at,
    required this.summary,
    this.findings = const [],
    this.mission,
    this.agent,
  });

  /// The Station it reports on.
  final String station;

  /// When it was filed, as Unix seconds.
  final int at;

  /// What the charge saw and did, in a few lines.
  final String summary;

  /// What needs the operator's eye.
  final List<WireStationBoardStationsHeadOfStationFindings> findings;

  /// The Mission that filed it, when one did; the Station's charge is no Mission.
  final String? mission;

  /// The Agent that filed it.
  final String? agent;

  factory WireStationBoardStationsHeadOfStation.fromJson(Map<String, dynamic> json) => WireStationBoardStationsHeadOfStation(
    station: json['station'] as String,
    at: (json['at'] as num).toInt(),
    summary: json['summary'] as String,
    findings: json['findings'] == null ? const [] : [for (final item0 in json['findings'] as List<dynamic>) WireStationBoardStationsHeadOfStationFindings.fromJson(item0 as Map<String, dynamic>)],
    mission: json['mission'] == null ? null : json['mission'] as String,
    agent: json['agent'] == null ? null : json['agent'] as String,
  );
}

/// The `WireStationBoardStationsHeadOfStationFindings` shape.
class WireStationBoardStationsHeadOfStationFindings {
  const WireStationBoardStationsHeadOfStationFindings({
    required this.kind,
    required this.severity,
    required this.text,
  });

  /// What it is about.
  final String kind;

  /// How much it matters.
  final String severity;

  /// What was found, in a sentence an operator can act on.
  final String text;

  factory WireStationBoardStationsHeadOfStationFindings.fromJson(Map<String, dynamic> json) => WireStationBoardStationsHeadOfStationFindings(
    kind: json['kind'] as String,
    severity: json['severity'] as String,
    text: json['text'] as String,
  );
}

/// The `WireStationBoardStationsSettingsStatus` shape.
class WireStationBoardStationsSettingsStatus {
  const WireStationBoardStationsSettingsStatus({
    required this.classValue,
    required this.text,
    this.operation,
  });

  /// The reason this notice is shown.
  final String classValue;

  /// The effective value and default, or a description of the exposure or fallback.
  final String text;

  /// Operation whose settings this notice describes, when it is scoped to one.
  final String? operation;

  factory WireStationBoardStationsSettingsStatus.fromJson(Map<String, dynamic> json) => WireStationBoardStationsSettingsStatus(
    classValue: json['class'] as String,
    text: json['text'] as String,
    operation: json['operation'] == null ? null : json['operation'] as String,
  );
}

/// The `WireStationBoardStationsDegraded` shape.
class WireStationBoardStationsDegraded {
  const WireStationBoardStationsDegraded({
    required this.kind,
    required this.subject,
    required this.reason,
    this.depends = const [],
  });

  /// What kind of thing it is: `library`, `source-poll`, `source-write`, `charge` or `sessions`.
  final String kind;

  /// What it names: a library's file, a Source's tracker, a charge's scope or the Station's Runs.
  final String subject;

  /// Why, in a sentence.
  final String reason;

  /// What cannot work while it lasts, one line each.
  final List<String> depends;

  factory WireStationBoardStationsDegraded.fromJson(Map<String, dynamic> json) => WireStationBoardStationsDegraded(
    kind: json['kind'] as String,
    subject: json['subject'] as String,
    reason: json['reason'] as String,
    depends: json['depends'] == null ? const [] : [for (final item0 in json['depends'] as List<dynamic>) item0 as String],
  );
}

/// The `WireStationBoardStationsQueue` shape.
class WireStationBoardStationsQueue {
  const WireStationBoardStationsQueue({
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

  factory WireStationBoardStationsQueue.fromJson(Map<String, dynamic> json) => WireStationBoardStationsQueue(
    missionId: json['mission_id'] as String,
    operationId: json['operation_id'] as String,
    agent: json['agent'] == null ? null : json['agent'] as String,
    state: json['state'] as String,
    failures: json['failures'] == null ? null : (json['failures'] as num).toInt(),
    retryInSecs: json['retry_in_secs'] == null ? null : (json['retry_in_secs'] as num).toDouble(),
    waiting: json['waiting'] == null ? null : json['waiting'] as String,
  );
}

/// The `WireStationBoardGatewayDegraded` shape.
class WireStationBoardGatewayDegraded {
  const WireStationBoardGatewayDegraded({
    required this.kind,
    required this.subject,
    required this.reason,
    this.depends = const [],
  });

  /// What kind of thing it is: `library`, `source-poll`, `source-write`, `charge` or `sessions`.
  final String kind;

  /// What it names: a library's file, a Source's tracker, a charge's scope or the Station's Runs.
  final String subject;

  /// Why, in a sentence.
  final String reason;

  /// What cannot work while it lasts, one line each.
  final List<String> depends;

  factory WireStationBoardGatewayDegraded.fromJson(Map<String, dynamic> json) => WireStationBoardGatewayDegraded(
    kind: json['kind'] as String,
    subject: json['subject'] as String,
    reason: json['reason'] as String,
    depends: json['depends'] == null ? const [] : [for (final item0 in json['depends'] as List<dynamic>) item0 as String],
  );
}

/// The `WireStationBoardGatewaySettingsStatus` shape.
class WireStationBoardGatewaySettingsStatus {
  const WireStationBoardGatewaySettingsStatus({
    required this.classValue,
    required this.text,
    this.operation,
  });

  /// The reason this notice is shown.
  final String classValue;

  /// The effective value and default, or a description of the exposure or fallback.
  final String text;

  /// Operation whose settings this notice describes, when it is scoped to one.
  final String? operation;

  factory WireStationBoardGatewaySettingsStatus.fromJson(Map<String, dynamic> json) => WireStationBoardGatewaySettingsStatus(
    classValue: json['class'] as String,
    text: json['text'] as String,
    operation: json['operation'] == null ? null : json['operation'] as String,
  );
}

/// The `WireStationBoardOperations` shape.
class WireStationBoardOperations {
  const WireStationBoardOperations({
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

  factory WireStationBoardOperations.fromJson(Map<String, dynamic> json) => WireStationBoardOperations(
    operationId: json['operation_id'] as String,
    name: json['name'] == null ? null : json['name'] as String,
    parent: json['parent'] == null ? null : json['parent'] as String,
  );
}
