// Generated from the shapes in crates/ai6/src/wire.rs, which describe Stations: the board of Stations, their Theaters, health and settings reports; a test there
// fails when it differs. To write it: cargo run -p ai6 --features cli --example settings_reference
// dart format off

import 'board.g.dart';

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
    this.agents,
    this.egress,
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
  final String? agents;

  /// How the Theater reaches the provider's API: `direct`, `proxy`, `station` or `none`.
  final String? egress;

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
  final WireStationBoardStationsTheatersRequires? requires;

  /// What the Station's last probe found there: versions, free space, unmet requirements.
  final WireStationBoardStationsTheatersReport? report;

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
    agents: json['agents'] == null ? null : json['agents'] as String,
    egress: json['egress'] == null ? null : json['egress'] as String,
    harnesses: json['harnesses'] == null ? const [] : [for (final item0 in json['harnesses'] as List<dynamic>) item0 as String],
    workdir: json['workdir'] == null ? null : json['workdir'] as String,
    unavailable: json['unavailable'] == null ? null : json['unavailable'] as String,
    weakened: json['weakened'] == null ? const [] : [for (final item0 in json['weakened'] as List<dynamic>) item0 as String],
    settingsStatus: json['settings_status'] == null ? const [] : [for (final item0 in json['settings_status'] as List<dynamic>) WireStationBoardStationsTheatersSettingsStatus.fromJson(item0 as Map<String, dynamic>)],
    requires: json['requires'] == null ? null : WireStationBoardStationsTheatersRequires.fromJson(json['requires'] as Map<String, dynamic>),
    report: json['report'] == null ? null : WireStationBoardStationsTheatersReport.fromJson(json['report'] as Map<String, dynamic>),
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

/// What the Theater must have before Runs run there.
class WireStationBoardStationsTheatersRequires {
  const WireStationBoardStationsTheatersRequires({
    this.os,
    this.harnesses = const [],
    this.tools = const [],
    this.diskMb,
  });

  /// The operating system, as transports report it: `linux`, `macos`, `freebsd`, `windows`.
  final String? os;

  /// Agent harness CLIs, named after their AgentHandler provider (`claude`, `codex`). A Theater that lists harnesses runs only those in field mode.
  final List<String> harnesses;

  /// Other programs Runs use there (`git`, `cargo`).
  final List<String> tools;

  /// Free space, in MiB, in the Theater's `workdir` (the transport's default directory when it has none).
  final int? diskMb;

  factory WireStationBoardStationsTheatersRequires.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheatersRequires(
    os: json['os'] == null ? null : json['os'] as String,
    harnesses: json['harnesses'] == null ? const [] : [for (final item0 in json['harnesses'] as List<dynamic>) item0 as String],
    tools: json['tools'] == null ? const [] : [for (final item0 in json['tools'] as List<dynamic>) item0 as String],
    diskMb: json['disk_mb'] == null ? null : (json['disk_mb'] as num).toInt(),
  );
}

/// What the Station's last probe found there: versions, free space, unmet requirements.
class WireStationBoardStationsTheatersReport {
  const WireStationBoardStationsTheatersReport({
    required this.checkedAt,
    this.os,
    this.found = const {},
    this.freeMb,
    this.resources,
    this.unmet = const [],
    this.ambient = const [],
    this.error,
  });

  /// When it was taken, as Unix seconds.
  final int checkedAt;

  /// The operating system: what the transport reported, else what `uname` said.
  final String? os;

  /// Programs found, by name, with the first line each printed for `--version`.
  final Map<String, String> found;

  /// Free MiB in the working directory, when the Theater reported it.
  final int? freeMb;

  /// The Theater's CPUs, load and memory, within its container's limits when it is one.
  final WireStationBoardStationsTheatersReportResources? resources;

  /// Requirements the Theater does not meet.
  final List<WireStationBoardStationsTheatersReportUnmet> unmet;

  /// Credentials already on the Theater outside AI6's leases (a credential helper, a login, an agent socket): a weakening, not an error.
  final List<String> ambient;

  /// Why the probe could not finish; the other fields are then empty.
  final String? error;

  factory WireStationBoardStationsTheatersReport.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheatersReport(
    checkedAt: (json['checked_at'] as num).toInt(),
    os: json['os'] == null ? null : json['os'] as String,
    found: json['found'] == null ? const {} : {for (final entry in (json['found'] as Map<String, dynamic>).entries) entry.key: entry.value as String},
    freeMb: json['free_mb'] == null ? null : (json['free_mb'] as num).toInt(),
    resources: json['resources'] == null ? null : WireStationBoardStationsTheatersReportResources.fromJson(json['resources'] as Map<String, dynamic>),
    unmet: json['unmet'] == null ? const [] : [for (final item0 in json['unmet'] as List<dynamic>) WireStationBoardStationsTheatersReportUnmet.fromJson(item0 as Map<String, dynamic>)],
    ambient: json['ambient'] == null ? const [] : [for (final item0 in json['ambient'] as List<dynamic>) item0 as String],
    error: json['error'] == null ? null : json['error'] as String,
  );
}

/// The Theater's CPUs, load and memory, within its container's limits when it is one.
class WireStationBoardStationsTheatersReportResources {
  const WireStationBoardStationsTheatersReportResources({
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

  factory WireStationBoardStationsTheatersReportResources.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheatersReportResources(
    cpus: json['cpus'] == null ? null : (json['cpus'] as num).toDouble(),
    cpuPercent: json['cpu_percent'] == null ? null : (json['cpu_percent'] as num).toDouble(),
    load1m: json['load_1m'] == null ? null : (json['load_1m'] as num).toDouble(),
    memoryTotalMb: json['memory_total_mb'] == null ? null : (json['memory_total_mb'] as num).toInt(),
    memoryAvailableMb: json['memory_available_mb'] == null ? null : (json['memory_available_mb'] as num).toInt(),
    sampledAt: json['sampled_at'] == null ? null : (json['sampled_at'] as num).toInt(),
  );
}

/// The `WireStationBoardStationsTheatersReportUnmet` shape.
class WireStationBoardStationsTheatersReportUnmet {
  const WireStationBoardStationsTheatersReportUnmet({
    required this.name,
    required this.requirement,
    required this.reason,
  });

  /// The program's name, or `os` or `disk`.
  final String name;

  /// The requirement as written: `claude>=2.1`, `os linux`, `2048 MiB free`.
  final String requirement;

  /// Why it is not met, in words an operator can act on.
  final String reason;

  factory WireStationBoardStationsTheatersReportUnmet.fromJson(Map<String, dynamic> json) => WireStationBoardStationsTheatersReportUnmet(
    name: json['name'] as String,
    requirement: json['requirement'] as String,
    reason: json['reason'] as String,
  );
}

typedef WireStationBoardStationsTheatersResources = WireStationBoardStationsTheatersReportResources;

typedef WireStationBoardStationsResources = WireStationBoardStationsTheatersReportResources;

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

  /// Families changed since it started that only a restart applies, such as `theater`, or files a Station still reads beside its provider, such as the `cables` file.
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

typedef WireStationBoardStationsSettingsStatus = WireStationBoardStationsTheatersSettingsStatus;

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

typedef WireStationBoardStationsQueue = WireBoardQueueEntry;

typedef WireStationBoardGatewayDegraded = WireStationBoardStationsDegraded;

typedef WireStationBoardGatewaySettingsStatus = WireStationBoardStationsSettingsStatus;

typedef WireStationBoardOperations = WireBoardOperation;
