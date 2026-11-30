import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';

import '../audit/audit_page.dart';
import '../charges/charges_page.dart' show ChargeOfScope;
import '../main.dart';
import '../roster/record_editor.dart';
import '../roster/roster_page.dart';
import '../routes/oo_route.dart';
import '../settings/settings_status.dart';
import '../shell/missions_board.dart' show DemoBanner, ErrorBanner;
import '../shell/oo_freshness.dart';
import '../shell/oo_shell.dart' show OoPage;
import '../shell/station_watch.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_theme.dart';
import '../widgets/oo_entity_hub.dart';
import 'station_pairing.dart';

/// The route of Station [stationId]'s hub, on [tab] when given.
OoRoute stationHubRoute(String stationId, {String? tab}) =>
    const OoRoute(OoPage.stations)
        .withField('station_id', stationId)
        .withField('tab', tab);

/// The Stations page: the Stations beside the hub of the one the route names (`station_id`),
/// or the Stations alone below the width that fits both, where a hub takes the whole page.
class StationsPage extends StatelessWidget {
  const StationsPage({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  /// The Station a link names a tab of without a Station: for Runtime settings the first whose
  /// settings this person may read and that runs Missions, else the first listed.
  String? _defaultStation() {
    final tab = route['tab'];
    if (tab == null) return null;
    final stations = board.stationBoard.stations;
    if (tab == 'settings') {
      final readable = [
        for (final station in stations)
          if (board.demo || board.readsSettings(station)) station,
      ];
      final runs = readable.where(
        (station) => station.roles.contains('execution'),
      );
      if (runs.firstOrNull ?? readable.firstOrNull case final station?) {
        return station.stationId;
      }
    }
    if (tab == 'pairing') {
      for (final station in stations) {
        if (board.demo || board.canEnrollStation(station.stationId)) {
          return station.stationId;
        }
      }
    }
    return stations.firstOrNull?.stationId;
  }

  @override
  Widget build(BuildContext context) {
    final id = route['station_id'] ?? _defaultStation();
    final station = board.stationBoard.stations
        .where((station) => station.stationId == id)
        .firstOrNull;
    void toList() => onRoute(const OoRoute(OoPage.stations));
    if (id == null) {
      return ListView(
        children: [
          StationOverview(
            board: board,
            onRoute: onRoute,
            stations: board.stationBoard,
            empty:
                'No Station to show. A Station is a machine running ai6 serve: once one '
                'checks in that you may see, it appears here.',
            canCreateMission: (operationId) =>
                !board.demo && board.canCreateMission(operationId),
          ),
          if (board.demo) const DemoBanner(),
          if (board.error != null)
            ErrorBanner(apiOrigin: board.apiOrigin, onRetry: board.refresh),
        ],
      );
    }
    return OoMasterDetail(
      placeholder: 'Pick a Station to open its page.',
      list: _StationList(
        board: board,
        route: route,
        selected: id,
        onRoute: onRoute,
      ),
      detail: station == null
          ? Center(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text('Station $id is not on this board.'),
                  TextButton(onPressed: toList, child: const Text('Stations')),
                ],
              ),
            )
          : StationHub(
              // Another Station opens its own tabs.
              key: ValueKey(id),
              board: board,
              station: station,
              route: route,
              onRoute: onRoute,
            ),
    );
  }
}

/// The Stations beside a hub, one row each; a row opens that Station on the same tab.
class _StationList extends StatelessWidget {
  const _StationList({
    required this.board,
    required this.route,
    required this.selected,
    required this.onRoute,
  });

  final MissionBoard board;
  final OoRoute route;
  final String? selected;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = Theme.of(context).textTheme;
    return ListView(
      padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
      children: [
        for (final station in board.stationBoard.stations)
          Card(
            key: ValueKey('station-row-${station.stationId}'),
            color: station.stationId == selected ? tokens.raised : null,
            child: InkWell(
              onTap: () => onRoute(
                route
                    .without('theater_id')
                    .withField('station_id', station.stationId),
              ),
              child: Padding(
                padding: const EdgeInsets.all(12),
                child: Row(
                  children: [
                    Icon(
                      station.healthy ? Icons.check_circle : Icons.link_off,
                      size: 16,
                      color: station.healthy ? tokens.success : tokens.danger,
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        station.stationId,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: text.titleSmall,
                      ),
                    ),
                    if (station.headquarters)
                      const Icon(Icons.account_balance, size: 16),
                    const SizedBox(width: 8),
                    Text(
                      '${station.running}/${station.capacity}',
                      style: text.bodySmall?.copyWith(color: tokens.muted),
                    ),
                  ],
                ),
              ),
            ),
          ),
      ],
    );
  }
}

String _status(StationSummary station) => !station.healthy
    ? 'Dark'
    : station.degraded.isEmpty
    ? 'Online'
    : 'Degraded';

/// The tabs of a Station's hub, in order, by what the person may see.
List<String> stationHubTabs(MissionBoard board, StationSummary station) => [
  'overview',
  'theaters',
  if (board.canOpenCharges) 'charge',
  if (board.demo || board.readsSettings(station)) 'settings',
  if (_scopedKinds(board).isNotEmpty) 'overrides',
  'placement',
  if (board.demo || board.canEnrollStation(station.stationId)) 'pairing',
  if (board.demo || board.canReadAudit) 'audit',
];

/// The kinds a Station may have records of its own for that this person may read.
List<String> _scopedKinds(MissionBoard board) => [
  if (!board.demo)
    for (final kind in stationScopedKinds)
      if (board.canReadRecords(kind)) kind,
];

/// One Station: its health, Theaters, charge, settings, overrides, Runs and placement, and its
/// audit, each tab with an address of its own.
class StationHub extends StatelessWidget {
  const StationHub({
    required this.board,
    required this.station,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final StationSummary station;

  /// A Stations route: `tab` picks the tab and `theater_id` a Theater of the Theaters tab.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  String get _id => station.stationId;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final scoped = _scopedKinds(board);
    final shown = stationHubTabs(board, station);
    final routeHere = route.withField('station_id', _id);
    Widget chip(
      String key,
      IconData icon,
      String label,
      Color color, {
      String? tip,
    }) => Tooltip(
      message: tip ?? label,
      child: Chip(
        key: ValueKey(key),
        avatar: Icon(icon, size: 15, color: color),
        label: Text(label),
        visualDensity: VisualDensity.compact,
        side: BorderSide(color: color),
      ),
    );
    final config = station.config;
    final refused = config?.refused ?? const <String>[];
    final restart = config?.needsRestart ?? const <String>[];
    final notices = [
      ...station.settingsStatus,
      if (station.settingsStatus.isEmpty)
        ...station.peersWeakened.map(SettingsNotice.legacyPeer),
      for (final theater in station.theaters)
        for (final notice in theater.notices)
          SettingsNotice(notice.kind, '${theater.id}: ${notice.text}'),
    ];
    final risks = notices.where(
      (notice) => notice.kind == SettingsClass.riskStatus,
    );
    final fallbacks = notices.where(
      (notice) => notice.kind == SettingsClass.fallback,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        OoEntityHeader(
          breadcrumb: [
            OoCrumb(
              'Stations',
              onTap: () => onRoute(const OoRoute(OoPage.stations)),
            ),
            OoCrumb(_id),
          ],
          icon: const OoIcon(OoIconName.stations),
          title: 'Station $_id',
          id: _id,
          chips: [
            chip(
              'hub-online',
              station.healthy ? Icons.check_circle : Icons.link_off,
              _status(station),
              station.healthy
                  ? (station.degraded.isEmpty ? tokens.success : tokens.warning)
                  : tokens.danger,
            ),
            if (station.headquarters)
              chip(
                'hub-hq',
                Icons.account_balance,
                'Headquarters',
                tokens.accent,
                tip: 'The elected control Station',
              ),
            if (refused.isNotEmpty)
              chip(
                'hub-config',
                Icons.block,
                'Config refused',
                tokens.danger,
                tip: refused.join('\n'),
              )
            else if (restart.isNotEmpty)
              chip(
                'hub-config',
                Icons.restart_alt,
                'Restart needed',
                tokens.warning,
                tip: restart.join('\n'),
              )
            else if (config?.revision case final revision?)
              chip(
                'hub-config',
                Icons.rule,
                'Config rev $revision',
                tokens.muted,
                tip: 'The roster revision this Station runs.',
              ),
            if (risks.isNotEmpty)
              chip(
                'hub-posture',
                Icons.info_outline,
                'Risk status (${risks.length})',
                tokens.muted,
                tip: risks.map((notice) => notice.text).join('\n'),
              ),
            if (fallbacks.isNotEmpty)
              chip(
                'hub-fallback',
                Icons.warning_amber,
                'Warnings (${fallbacks.length})',
                tokens.warning,
                tip: fallbacks.map((notice) => notice.text).join('\n'),
              ),
          ],
        ),
        Expanded(
          child: OoHubTabs(
            selected: route['tab'],
            onSelect: (tab) => onRoute(routeHere.withField('tab', tab)),
            tabs: [
              for (final tab in shown)
                switch (tab) {
                  'overview' => OoHubTab(
                    tab,
                    'Overview',
                    _OverviewTab(
                      board: board,
                      station: station,
                      onRoute: onRoute,
                    ),
                  ),
                  'theaters' => OoHubTab(
                    tab,
                    'Theaters',
                    StationTheatersTab(
                      board: StationBoardSummary(
                        headquartersStation:
                            board.stationBoard.headquartersStation,
                        stations: [station],
                      ),
                      stationId: _id,
                      theaterId: route['theater_id'],
                    ),
                  ),
                  'charge' => OoHubTab(
                    tab,
                    'Charge',
                    ChargeOfScope(board: board, scope: 'station:$_id'),
                  ),
                  'settings' => OoHubTab(
                    tab,
                    'Runtime settings',
                    StationSettingsPage(
                      board: board,
                      route: routeHere,
                      onRoute: onRoute,
                      embedded: true,
                    ),
                  ),
                  'overrides' => OoHubTab(
                    tab,
                    'Overrides',
                    StationOverrides(
                      board: board,
                      stationId: _id,
                      kinds: scoped,
                    ),
                  ),
                  'placement' => OoHubTab(
                    tab,
                    'Runs and placement',
                    ListView(
                      children: [
                        Padding(
                          padding: const EdgeInsets.fromLTRB(24, 0, 24, 0),
                          child: StationRunsHere(
                            station: station,
                            board: board,
                            onRoute: onRoute,
                          ),
                        ),
                        if (board.previewOperations.isNotEmpty)
                          PlacementPanel(board: board),
                      ],
                    ),
                  ),
                  'pairing' => OoHubTab(
                    tab,
                    'Pairing',
                    StationPairingPanel(
                      key: ValueKey(station.stationId),
                      board: board,
                      station: station,
                    ),
                  ),
                  _ => OoHubTab(
                    tab,
                    'Audit',
                    AuditLogPage(
                      board: board,
                      route: const OoRoute(OoPage.audit)
                          .withField('station_id', _id),
                      onRoute: onRoute,
                    ),
                  ),
                },
            ],
          ),
        ),
      ],
    );
  }
}

class _OverviewTab extends StatelessWidget {
  const _OverviewTab({
    required this.board,
    required this.station,
    required this.onRoute,
  });

  final MissionBoard board;
  final StationSummary station;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) => ListView(
    padding: const EdgeInsets.fromLTRB(24, 4, 24, 24),
    children: [
      StationCard(
        station: station,
        board: board,
        canCreateMission: (operationId) =>
            !board.demo && board.canCreateMission(operationId),
        onRoute: onRoute,
        detailed: true,
      ),
      const SizedBox(height: 12),
      StationConfigHistory(board: board, station: station),
    ],
  );
}

/// Reads the audit log, when the person may, for the refusals this Station made, and shows them
/// with [StationRefusals].
class StationConfigHistory extends StatefulWidget {
  const StationConfigHistory({
    required this.board,
    required this.station,
    super.key,
  });

  final MissionBoard board;
  final StationSummary station;

  @override
  State<StationConfigHistory> createState() => _StationConfigHistoryState();
}

class _StationConfigHistoryState extends State<StationConfigHistory> {
  List<AuditEntrySummary> _history = const [];

  @override
  void initState() {
    super.initState();
    if (widget.board.demo || widget.board.canReadAudit) unawaited(_load());
  }

  Future<void> _load() async {
    try {
      final entries = await widget.board.loadAudit();
      if (mounted) setState(() => _history = entries);
    } on Object {
      // The configuration still shows without its history.
    }
  }

  @override
  Widget build(BuildContext context) =>
      StationRefusals(station: widget.station, history: _history);
}

/// Where a Station stands with the roster: the revision it runs, what it refuses now and files
/// that wait for a restart, and its earlier refusals from [history] (the audit records
/// `config.refused` of `station:ID`).
///
/// A Station reports the newest refusal only, and clears it when it accepts a later revision, so
/// a refusal in [history] that it no longer reports is labelled historical.
class StationRefusals extends StatelessWidget {
  const StationRefusals({
    required this.station,
    this.history = const [],
    super.key,
  });

  final StationSummary station;
  final List<AuditEntrySummary> history;

  /// How many earlier refusals show.
  static const shownHistory = 5;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final small = Theme.of(context).textTheme.bodySmall;
    final config = station.config;
    final refused = config?.refused ?? const <String>[];
    final earlier = [
      for (final entry in history)
        if (entry.action == 'config.refused' &&
            entry.resource == 'station:${station.stationId}' &&
            !refused.contains(entry.target))
          entry,
    ]..sort((a, b) => b.at.compareTo(a.at));
    final revision = config?.revision;
    return Column(
      key: ValueKey('station-config-${station.stationId}'),
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text('CONFIGURATION', style: ooSectionLabel(context)),
        const SizedBox(height: 6),
        Text(
          revision == null
              ? 'This Station reports no roster revision.'
              : 'Runs roster revision $revision.',
        ),
        for (final (at, reason) in refused.indexed)
          Padding(
            padding: const EdgeInsets.only(top: 4),
            child: Text(
              'Refused now: $reason'
              '${revision == null ? '' : ' It keeps revision $revision.'}',
              key: ValueKey('refusal-current-$at'),
              style: small?.copyWith(color: tokens.danger),
            ),
          ),
        for (final file in config?.needsRestart ?? const <String>[])
          Padding(
            padding: const EdgeInsets.only(top: 4),
            child: Text(
              '$file changed; restart to apply',
              style: small?.copyWith(color: tokens.warning),
            ),
          ),
        for (final (at, entry) in earlier.take(shownHistory).indexed)
          Padding(
            padding: const EdgeInsets.only(top: 4),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(
                  child: Text(
                    refused.isEmpty
                        ? 'Historical: ${entry.target} A later revision was '
                              'accepted${revision == null ? '' : ' (now $revision)'}.'
                        : 'Historical: ${entry.target} A newer refusal followed.',
                    key: ValueKey('refusal-historical-$at'),
                    style: small?.copyWith(color: tokens.muted),
                  ),
                ),
                OoTime(entry.at, style: small?.copyWith(color: tokens.muted)),
              ],
            ),
          ),
      ],
    );
  }
}

/// How one record stands on a Station: the global one every Station reads, the Station's own
/// that wins here, or one only this Station has.
enum StationRecordState {
  inherited('Global'),
  overridden('Overridden here'),
  onlyHere('Only here');

  const StationRecordState(this.label);

  final String label;
}

/// One record key of a kind, as the global roster and this Station's own hold it.
class StationRecordRow {
  const StationRecordRow({
    required this.kind,
    required this.key,
    this.global,
    this.own,
  });

  final String kind;
  final String key;
  final RosterRecord? global;
  final RosterRecord? own;

  StationRecordState get state => switch ((global, own)) {
    (_, null) => StationRecordState.inherited,
    (null, _) => StationRecordState.onlyHere,
    _ => StationRecordState.overridden,
  };

  /// What differs, a line per field the Station's own record changes, adds or leaves out.
  List<String> get diff {
    final here = own?.definition ?? const <String, dynamic>{};
    final there = global?.definition ?? const <String, dynamic>{};
    String show(Object? value) => value == null ? 'unset' : jsonEncode(value);
    return [
      for (final name in {...there.keys, ...here.keys})
        if (jsonEncode(there[name]) != jsonEncode(here[name]))
          '$name: ${show(there[name])} -> ${show(here[name])}',
    ]..sort();
  }
}

/// The rows of [kind]: every key of the global records and of the Station's own, by key.
List<StationRecordRow> stationRecordRows(
  String kind,
  RosterRecords global,
  RosterRecords own,
) {
  final globals = {for (final record in global.records) record.key: record};
  final owns = {for (final record in own.records) record.key: record};
  return [
    for (final key in {...globals.keys, ...owns.keys}.toList()..sort())
      StationRecordRow(
        kind: kind,
        key: key,
        global: globals[key],
        own: owns[key],
      ),
  ];
}

/// Which records every Station reads and which this Station overrides, with what an override
/// changes, a way to edit it here and a way to revert it to the global record.
class StationOverrides extends StatefulWidget {
  const StationOverrides({
    required this.board,
    required this.stationId,
    required this.kinds,
    super.key,
  });

  final MissionBoard board;
  final String stationId;

  /// The kinds to read, by their API names: those a Station may have of its own.
  final List<String> kinds;

  @override
  State<StationOverrides> createState() => _StationOverridesState();
}

class _StationOverridesState extends State<StationOverrides> {
  late Future<Map<String, List<StationRecordRow>>> _rows = _load();

  Future<Map<String, List<StationRecordRow>>> _load() async {
    final rows = <String, List<StationRecordRow>>{};
    await Future.wait([
      for (final kind in widget.kinds)
        () async {
          try {
            final both = await Future.wait([
              widget.board.loadRoster(kind),
              widget.board.loadRoster(kind, station: widget.stationId),
            ]);
            rows[kind] = stationRecordRows(kind, both[0], both[1]);
          } on Object {
            // A kind the gateway will not read is left out, not an error for the rest.
          }
        }(),
    ]);
    return rows;
  }

  void _reload() => setState(() => _rows = _load());

  Future<void> _edit(StationRecordRow row) async {
    final change = await showRecordEditor(
      context,
      board: widget.board,
      kind: row.kind,
      recordKey: row.key,
      station: widget.stationId,
    );
    if (change != null && mounted) _reload();
  }

  Future<void> _revert(StationRecordRow row) async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Revert ${row.key} on ${widget.stationId}?'),
        content: Text(
          'The Station goes back to the global ${row.key}. Its own record is '
          'removed; no other Station is touched.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey('override-revert-confirm'),
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Revert'),
          ),
        ],
      ),
    );
    if (confirmed != true) return;
    try {
      await widget.board.deleteRosterRecord(
        row.kind,
        row.key,
        revision: row.own?.revision,
        station: widget.stationId,
      );
      if (mounted) _reload();
    } on Object catch (error) {
      messenger?.showSnackBar(SnackBar(content: Text('$error')));
    }
  }

  void _showDiff(StationRecordRow row) => unawaited(
    showDialog<void>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('${row.key} on ${widget.stationId}'),
        content: SingleChildScrollView(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text('Global -> this Station'),
              const SizedBox(height: 6),
              if (row.diff.isEmpty)
                const Text('The two records are the same.')
              else
                for (final line in row.diff) Text(line),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Close'),
          ),
        ],
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = Theme.of(context).textTheme;
    return FutureBuilder<Map<String, List<StationRecordRow>>>(
      future: _rows,
      builder: (context, snapshot) {
        final rows = snapshot.data;
        if (rows == null) {
          return const Center(child: CircularProgressIndicator());
        }
        final shown = [
          for (final MapEntry(:key, :value) in rows.entries)
            if (value.isNotEmpty) (key, value),
        ]..sort((a, b) => a.$1.compareTo(b.$1));
        if (shown.isEmpty) {
          return Center(
            child: Text(
              'No record of a kind a Station may override is set.',
              style: TextStyle(color: tokens.muted),
            ),
          );
        }
        return ListView(
          padding: const EdgeInsets.all(24),
          children: [
            Text(
              "A Station's own record wins for that Station only; every other "
              'Station reads the global one.',
              style: text.bodySmall?.copyWith(color: tokens.muted),
            ),
            for (final (kind, kindRows) in shown) ...[
              const SizedBox(height: 16),
              Text(kind.toUpperCase(), style: ooSectionLabel(context)),
              for (final row in kindRows)
                ListTile(
                  key: ValueKey('override-${row.kind}-${row.key}'),
                  dense: true,
                  contentPadding: EdgeInsets.zero,
                  title: Text(row.key),
                  subtitle: Text(
                    row.state.label,
                    style: TextStyle(
                      color: row.state == StationRecordState.inherited
                          ? tokens.muted
                          : tokens.warning,
                    ),
                  ),
                  trailing: Wrap(
                    children: [
                      if (row.state == StationRecordState.overridden)
                        TextButton(
                          key: ValueKey('override-diff-${row.kind}-${row.key}'),
                          onPressed: () => _showDiff(row),
                          child: const Text('Diff'),
                        ),
                      if (row.own != null ||
                          widget.board.canManageRecords(row.kind))
                        TextButton(
                          key: ValueKey('override-edit-${row.kind}-${row.key}'),
                          onPressed: () => unawaited(_edit(row)),
                          child: Text(
                            !widget.board.canManageRecords(row.kind)
                                ? 'View'
                                : row.own == null
                                ? 'Override'
                                : 'Edit here',
                          ),
                        ),
                      if (row.own != null &&
                          widget.board.canManageRecords(row.kind))
                        TextButton(
                          key: ValueKey(
                            'override-revert-${row.kind}-${row.key}',
                          ),
                          onPressed: () => unawaited(_revert(row)),
                          child: const Text('Revert'),
                        ),
                    ],
                  ),
                ),
            ],
          ],
        );
      },
    );
  }
}
