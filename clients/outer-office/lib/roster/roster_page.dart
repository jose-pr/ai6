import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../forms/form_host.dart';
import 'config_status.dart';
import 'record_summary.dart';
import '../main.dart';
import 'found_libraries.dart';
import 'secret_values.dart';
import 'record_editor.dart';

/// The roster revision a Station runs, what it refused and which changed files wait for a
/// restart, as it reported them at check-in.
@immutable
class StationConfigStatus {
  const StationConfigStatus({
    this.revision,
    this.refused = const [],
    this.needsRestart = const [],
  });

  /// In decimal: a revision can pass what a JSON number holds exactly.
  final String? revision;
  final List<String> refused;
  final List<String> needsRestart;

  factory StationConfigStatus.fromJson(Map<String, dynamic> json) =>
      StationConfigStatus(
        revision: json['revision'] as String?,
        refused: ((json['refused'] as List<dynamic>?) ?? const [])
            .cast<String>(),
        needsRestart: ((json['needs_restart'] as List<dynamic>?) ?? const [])
            .cast<String>(),
      );
}

/// One roster record: its key, its definition, the keys of its configuration table, and the
/// revision a save of it names.
@immutable
class RosterRecord {
  const RosterRecord({
    required this.key,
    required this.definition,
    this.revision = '0',
  });

  final String key;
  final Map<String, dynamic> definition;
  final String revision;

  factory RosterRecord.fromJson(Map<String, dynamic> json) => RosterRecord(
    key: json['key'] as String,
    definition: json['definition'] as Map<String, dynamic>,
    revision: json['revision'] as String? ?? '0',
  );
}

/// The records of one kind at one roster revision.
@immutable
class RosterRecords {
  const RosterRecords({
    required this.kind,
    required this.revision,
    required this.writable,
    required this.records,
  });

  final String kind;
  final String revision;

  /// Whether the roster takes edits; a configuration directory is edited by hand.
  final bool writable;
  final List<RosterRecord> records;

  factory RosterRecords.fromJson(Map<String, dynamic> json) => RosterRecords(
    kind: json['kind'] as String,
    revision: json['revision'] as String,
    writable: json['writable'] as bool,
    records: [
      for (final record in json['records'] as List<dynamic>)
        RosterRecord.fromJson(record as Map<String, dynamic>),
    ],
  );

  /// Sample records for the preview build.
  factory RosterRecords.demo(String kind) => RosterRecords(
    kind: kind,
    revision: '12',
    writable: false,
    records: switch (kind) {
      'agents' => const [
        RosterRecord(
          key: '007',
          definition: {
            'handler': 'claude',
            'model': 'opus',
            'roles': ['case-officer'],
            'priority': 5,
          },
        ),
        RosterRecord(
          key: 'moneypenny',
          definition: {
            'clearance': 'field',
            'balance': 'priority',
            'route': [
              {'handler': 'acp', 'model': 'grok-4.7', 'pool': 'grok-free'},
              {'handler': 'claude', 'model': 'gemini-free', 'effort': 'low'},
            ],
          },
        ),
      ],
      'operations' => const [
        RosterRecord(
          key: 'operation-alpha',
          definition: {
            'roster': ['007'],
          },
        ),
      ],
      'loadouts' => const [
        RosterRecord(
          key: '007',
          definition: {
            'sandbox': 'tight',
            'mcp': ['docs', 'filesystem'],
            'overlays': ['engineering'],
            'secrets': ['litellm', 'registry-token'],
            'env': {'LANG': 'en'},
          },
        ),
      ],
      'mcps' => const [
        RosterRecord(
          key: 'filesystem',
          definition: {
            'command': ['mcp-server-filesystem', r'$WORKTREE'],
            'deny': ['delete_file'],
          },
        ),
      ],
      'overlays' => const [
        RosterRecord(
          key: 'engineering',
          definition: {
            'source': 'git+https://example.invalid/engineering@main',
            'pin': 'sha256:0123abcd',
          },
        ),
      ],
      _ => const [],
    },
  );
}

/// The source refused a roster change: the roster it would leave is not acceptable.
class RosterRefused implements Exception {
  const RosterRefused(this.reason);

  final String reason;

  @override
  String toString() => reason;
}

/// The gateway held a change back: it loosens what is in force. Sending it again with the
/// confirmation stores it.
class RosterHeld implements Exception {
  const RosterHeld(this.weakened);

  /// Each setting the change loosens, in the gateway's words.
  final List<String> weakened;
}

/// An accepted roster change: the revision it moved to, and each setting of the stored
/// `assistant` record looser than its default.
@immutable
class RosterChange {
  const RosterChange({required this.revision, this.weakened = const []});

  /// In decimal.
  final String revision;
  final List<String> weakened;

  factory RosterChange.fromJson(Map<String, dynamic> json) => RosterChange(
    revision: json['revision'] as String,
    weakened: ((json['weakened'] as List<dynamic>?) ?? const []).cast<String>(),
  );
}

/// The kinds a Station may have records of its own for, on top of the global ones every Station
/// reads: a Station's own record wins for that Station.
const stationScopedKinds = {
  'theaters',
  'loadouts',
  'sandboxes',
  'mcps',
  'overlays',
  'secrets',
  'secret_providers',
  'pools',
  'plugins',
  'tls',
  'cables',
  'station',
};

/// The kinds the gateway gates by `config.read` and `config.manage` on `config:<family>`
/// rather than by the roster's actions.
const rosterConfigKinds = {
  'charges',
  'registry',
  'theaters',
  'loadouts',
  'sandboxes',
  'mcps',
  'overlays',
  'secrets',
  'secret_providers',
  'pools',
  'plugins',
  'tls',
  'cables',
  'station',
  'unex',
};

/// A single configuration family's records and the shared editor.
class ConfigurationRecords extends StatefulWidget {
  const ConfigurationRecords({
    required this.board,
    required this.kind,
    required this.label,
    this.recordKey,
    this.station,
    this.onClearKey,
    this.onStation,
    super.key,
  });

  final MissionBoard board;
  final String kind;
  final String label;
  final String? recordKey;
  final String? station;
  final VoidCallback? onClearKey;
  final ValueChanged<String?>? onStation;

  @override
  State<ConfigurationRecords> createState() => _ConfigurationRecordsState();
}

class _ConfigurationRecordsState extends State<ConfigurationRecords> {
  RosterRecords? _records;
  RecordFormSpec? _spec;
  String? _error;
  bool _loading = false;

  /// The Station whose own records are shown; null shows the global ones every Station reads.
  String? _station;

  /// How many records of this kind each Station has of its own, once read.
  Map<String, int> _overrides = const {};

  /// What the last accepted edit weakens, as the gateway words it.
  List<String> _weakened = const [];

  @override
  void initState() {
    super.initState();
    _station = widget.station;
    unawaited(_load());
  }

  @override
  void didUpdateWidget(ConfigurationRecords oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.kind != widget.kind ||
        oldWidget.station != widget.station ||
        oldWidget.board != widget.board) {
      setState(() {
        _records = null;
        _spec = null;
        _weakened = const [];
        _station = widget.station;
        _overrides = const {};
      });
      unawaited(_load());
    }
  }

  Future<void> _load() async {
    if (!widget.board.canReadRecords(widget.kind)) return;
    final kind = widget.kind;
    final station = _station;
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final records = await widget.board.loadRoster(kind, station: station);
      if (!mounted || kind != widget.kind || station != _station) return;
      setState(() {
        _records = records;
        _error = null;
      });
      await _loadSpec(kind);
      unawaited(_loadOverrides(kind));
    } on StateError catch (error) {
      if (mounted && kind == widget.kind && station == _station) {
        setState(() => _error = error.message);
      }
    } finally {
      if (mounted && kind == widget.kind && station == _station) {
        setState(() => _loading = false);
      }
    }
  }

  /// Whether this kind may be set for one Station.
  bool get _scoped => stationScopedKinds.contains(widget.kind);

  /// The Stations the scope can name: those that have checked in.
  List<String> get _stationIds => [
    for (final station in widget.board.stationBoard.stations) station.stationId,
  ];

  /// Reads how many records of the kind each Station has of its own.
  Future<void> _loadOverrides(String kind) async {
    if (!stationScopedKinds.contains(kind)) return;
    final counts = <String, int>{};
    await Future.wait([
      for (final id in _stationIds)
        widget.board
            .loadRoster(kind, station: id)
            .then<void>(
              (records) => counts[id] = records.records.length,
              onError: (_) {},
            ),
    ]);
    if (mounted && kind == widget.kind) setState(() => _overrides = counts);
  }

  void _chooseScope(String? station) {
    if (station == _station) return;
    if (widget.onStation case final change?) {
      change(station);
      return;
    }
    setState(() {
      _station = station;
      _records = null;
    });
    unawaited(_load());
  }

  /// The choice between the global records and one Station's own.
  Widget _scopePicker() => ConstrainedBox(
    constraints: const BoxConstraints(maxWidth: 280),
    child: DropdownButton<String?>(
      key: const Key('roster-scope'),
      isExpanded: true,
      value: _station,
      items: [
        const DropdownMenuItem<String?>(
          value: null,
          child: Text('Global defaults (all Stations)'),
        ),
        // A link may name a Station the board has not listed (yet); it stays choosable.
        for (final id in {..._stationIds, ?_station})
          DropdownMenuItem<String?>(
            value: id,
            child: Text(
              _overrides[id] == null
                  ? 'Station $id'
                  : 'Station $id (${_overrides[id]} '
                        '${_overrides[id] == 1 ? 'override' : 'overrides'})',
            ),
          ),
      ],
      onChanged: _chooseScope,
    ),
  );

  /// The form of this kind, which rows are summarized by; without it they say how much they
  /// hold.
  Future<void> _loadSpec(String kind) async {
    try {
      final spec = await widget.board.loadRecordForm(kind);
      if (mounted && kind == widget.kind) setState(() => _spec = spec);
    } on Object {
      if (mounted && kind == widget.kind) setState(() => _spec = null);
    }
  }

  String _summary(RosterRecord record) {
    final spec = _spec;
    if (spec != null) {
      final lines = summaryOf(spec.schema, record.definition);
      if (lines.isNotEmpty) return lines.join(' · ');
    }
    final count = record.definition.length;
    return count == 0
        ? 'Every setting at its default'
        : '$count setting${count == 1 ? '' : 's'}';
  }

  void _say(String text) {
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  Future<void> _edit(RosterRecord? record) async {
    final change = await showRecordEditor(
      context,
      board: widget.board,
      kind: widget.kind,
      recordKey: record?.key,
      station: _station,
    );
    if (change == null || !mounted) return;
    setState(() => _weakened = change.weakened);
    _say(
      'Saved as roster revision ${change.revision}; each Station takes it up at its next poll.',
    );
    await _load();
  }

  Future<void> _showConfiguration(RosterRecord record) async {
    final spec = _spec ?? await widget.board.loadRecordForm(widget.kind);
    if (!mounted) return;
    await showRecordConfiguration(
      context,
      kind: widget.kind,
      recordKey: record.key,
      definition: record.definition,
      schema: FieldSchema(spec.schema),
      singleton: spec.fixedKey != null,
    );
  }

  Future<void> _delete(RosterRecord record) async {
    try {
      final change = await confirmRemoveRecord(
        context,
        board: widget.board,
        kind: widget.kind,
        recordKey: record.key,
        revision: record.revision,
        station: _station,
      );
      if (change == null || !mounted) return;
      setState(() => _weakened = change.weakened);
      _say('Removed; roster revision ${change.revision}.');
      await _load();
    } on RosterRefused catch (refused) {
      if (mounted) _say('Refused: ${refused.reason}');
    } on RosterChanged {
      if (mounted) {
        _say('Someone changed this record meanwhile; nothing was removed.');
        await _load();
      }
    } on Object catch (error) {
      if (mounted) _say(error is StateError ? error.message : error.toString());
    }
  }

  @override
  Widget build(BuildContext context) {
    final records = _records;
    final key = widget.recordKey;
    final shown = [
      for (final record in records?.records ?? const <RosterRecord>[])
        if (key == null || record.key == key) record,
    ];
    final canEdit =
        widget.board.canManageRecords(widget.kind) &&
        (records?.writable ?? false);
    if (!widget.board.canReadRecords(widget.kind)) {
      return Center(child: Text('This account may not read ${widget.label}.'));
    }
    final canAdd =
        canEdit && (_spec?.fixedKey == null || records!.records.isEmpty);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(24, 16, 24, 8),
          child: Wrap(
            spacing: 16,
            runSpacing: 8,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              if (_scoped) _scopePicker(),
              if (widget.recordKey != null && widget.onClearKey != null)
                TextButton(
                  onPressed: widget.onClearKey,
                  child: const Text('All records'),
                ),
              IconButton(
                tooltip: 'Refresh the roster',
                onPressed: () => unawaited(_load()),
                icon: const Icon(Icons.refresh),
              ),
              if (canAdd)
                FilledButton.icon(
                  onPressed: () => unawaited(_edit(null)),
                  icon: const Icon(Icons.add),
                  label: const Text('Add'),
                ),
            ],
          ),
        ),
        if (records != null)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 24),
            child: ConfigStatusBanner(
              revision: records.revision,
              writable: records.writable,
              stations: widget.board.stationBoard.stations,
              station: _station,
            ),
          ),
        if (_error case final error?)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 24),
            child: Text(error),
          ),
        if (widget.kind == 'plugins')
          FoundLibrariesPanel(
            board: widget.board,
            onApproved: () => unawaited(_load()),
          ),
        if (widget.kind == 'secrets' &&
            !widget.board.demo &&
            widget.board.canReadRecords('secrets'))
          SecretValuesPanel(board: widget.board),
        if (_weakened.isNotEmpty)
          Padding(
            padding: const EdgeInsets.fromLTRB(24, 8, 24, 0),
            child: _Weakened(_weakened),
          ),
        Expanded(
          child: switch (records) {
            null => Center(
              child: _loading
                  ? const CircularProgressIndicator()
                  : const Text('The roster is unavailable.'),
            ),
            RosterRecords(records: []) => Center(
              child: Text(
                _station == null
                    ? 'No records of this kind.'
                    : 'Station $_station has no records of its own of this kind; '
                          'it reads the global ones.',
              ),
            ),
            _ when shown.isEmpty => Center(
              child: Text(
                'No record in ${widget.label} is keyed ${widget.recordKey}.',
              ),
            ),
            _ => ListView(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 24),
              children: [
                for (final record in shown)
                  Card(
                    child: ListTile(
                      title: Text(record.key),
                      subtitle: Text(
                        _summary(record),
                        maxLines: 3,
                        overflow: TextOverflow.ellipsis,
                      ),
                      trailing: Wrap(
                        children: [
                          IconButton(
                            tooltip: 'As configuration: ${record.key}',
                            onPressed: () =>
                                unawaited(_showConfiguration(record)),
                            icon: const Icon(Icons.description_outlined),
                          ),
                          if (canEdit) ...[
                            IconButton(
                              tooltip: 'Edit ${record.key}',
                              onPressed: () => unawaited(_edit(record)),
                              icon: const Icon(Icons.edit_outlined),
                            ),
                            IconButton(
                              tooltip: 'Remove ${record.key}',
                              onPressed: () => unawaited(_delete(record)),
                              icon: const Icon(Icons.delete_outline),
                            ),
                          ],
                        ],
                      ),
                    ),
                  ),
              ],
            ),
          },
        ),
      ],
    );
  }
}

/// The settings the stored record leaves looser than their defaults, one line each, after an
/// accepted edit.
class _Weakened extends StatelessWidget {
  const _Weakened(this.lines);

  final List<String> lines;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Card(
      margin: EdgeInsets.zero,
      color: colors.errorContainer,
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 4,
          children: [
            Row(
              spacing: 8,
              children: [
                Icon(Icons.warning_amber, color: colors.onErrorContainer),
                Expanded(
                  child: Text(
                    "Moneypenny's settings now weaken these defaults:",
                    style: TextStyle(color: colors.onErrorContainer),
                  ),
                ),
              ],
            ),
            for (final line in lines)
              Text(line, style: TextStyle(color: colors.onErrorContainer)),
          ],
        ),
      ),
    );
  }
}
