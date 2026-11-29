import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:toml/toml.dart';

import '../forms/form_host.dart';
import '../forms/form_tools.dart';
import '../main.dart';
import '../operations/operation_tree.dart';
import '../pools/models_section.dart';
import 'changes_panel.dart';
import 'config_status.dart';
import 'form_toolbar.dart';
import 'provider_settings.dart';
import 'reported_providers.dart';
import 'roster_page.dart';

/// What the gateway's roster route says about one kind of record, for a form and a summary.
@immutable
class RecordFormSpec {
  const RecordFormSpec({
    required this.schema,
    required this.form,
    required this.keyTitle,
    required this.keyDescription,
    this.fixedKey,
  });

  final Map<String, Object?> schema;
  final Map<String, Object?> form;

  /// What a record's key is called, and what it is for.
  final String keyTitle;
  final String keyDescription;

  /// The one key of a family with one record; a person does not choose it.
  final String? fixedKey;

  factory RecordFormSpec.fromJson(Map<String, dynamic> json) {
    final key = json['key'] as Map<String, dynamic>;
    return RecordFormSpec(
      schema: json['schema'] as Map<String, Object?>,
      form: json['form'] as Map<String, Object?>,
      keyTitle: key['title'] as String,
      keyDescription: key['description'] as String? ?? '',
      fixedKey: key['fixed'] as String?,
    );
  }
}

/// A change another person made first: the record no longer has the revision read.
class RosterChanged implements Exception {
  const RosterChanged();
}

/// The word the roster's files file a kind's table under.
const _tables = {
  'operations': 'operation',
  'agents': 'agent',
  'roles': 'role',
  'covers': 'cover',
  'reviews': 'review',
  'charges': 'charge',
  'theaters': 'theater',
  'loadouts': 'loadout',
  'sandboxes': 'sandbox',
  'mcps': 'mcp',
  'overlays': 'overlay',
  'secrets': 'secret',
  'secret_providers': 'secret_provider',
  'pools': 'pool',
  'plugins': 'plugin',
  'tls': 'tls',
  'cables': 'cables',
  'station': 'station',
  'registry': 'registry',
  'unex': 'unex',
};

/// The kinds of record a form may name, and a person's word for one of each.
const _recordNames = {
  'operations': 'Operation',
  'agents': 'Agent',
  'roles': 'Role',
  'covers': 'Cover policy',
  'reviews': 'Review policy',
  'assistant': "Moneypenny's settings",
  'charges': 'Charge',
  'theaters': 'Theater',
  'loadouts': 'Loadout',
  'sandboxes': 'Sandbox profile',
  'mcps': 'MCP server',
  'overlays': 'Overlay',
  'secrets': 'Secret',
  'secret_providers': 'Secret provider',
  'pools': 'Account pool',
  'plugins': 'Provider library',
  'tls': 'TLS policy',
  'cables': 'Cable relay',
  'station': 'Station settings',
  'registry': 'Registry limits',
  'unex': 'Universal Exports settings',
};

const _recordFormat = 'record:';
const _reportedFormat = 'reported:';
const _usedFormat = 'used:';

/// Reads what a form of `kind` may offer: the other records, what the Stations report, and
/// any start options discovered for handlers.
Future<ChoicesFor> _choicesFor(
  MissionBoard board,
  String kind,
  String? editing,
  RecordFormSpec spec,
  ProvidersReport providers,
  List<DiscoveredModels> discoveredModels,
  Map<String, Object?> Function() currentValue,
) async {
  final kinds = <String>{};
  void walk(FieldSchema at) {
    final format = at.format ?? at.items?.format;
    if (format != null && format.startsWith(_recordFormat)) {
      kinds.add(format.substring(_recordFormat.length));
    }
    final properties = at.node['properties'];
    if (properties is Map) {
      for (final key in properties.keys) {
        walk(at.member(key as String)!);
      }
    }
    final inner = at.values ?? at.memberArm;
    if (inner != null) walk(inner);
  }

  walk(FieldSchema(spec.schema));
  kinds.add(kind);
  final records = <String, List<RosterRecord>>{};
  await Future.wait(
    kinds.map((name) async {
      try {
        records[name] = (await board.loadRoster(name)).records;
      } on StateError {
        records[name] = const [];
      }
    }),
  );
  final stations = board.stationBoard.stations;
  return (format) {
    if (format.startsWith(_recordFormat)) {
      final named = format.substring(_recordFormat.length);
      final keys = [
        for (final record in records[named] ?? const []) record.key,
      ];
      if (named == kind && kind == 'operations' && editing != null) {
        return FieldChoices(
          parentChoices({
            for (final record in records[named] ?? const <RosterRecord>[])
              record.key: record.definition['parent'] as String?,
          }, editing),
        );
      }
      return FieldChoices([
        for (final key in keys)
          if (named != kind || key != editing) key,
      ], open: true);
    }
    final offered = providerChoices(providers, format);
    if (offered != null) return offered;
    if (format.startsWith(_reportedFormat)) {
      final found = switch (format.substring(_reportedFormat.length)) {
        'handlers' => {for (final station in stations) ...station.handlers},
        'theaters' => {
          for (final station in stations)
            for (final theater in station.theaters) theater.id,
        },
        'stations' => {for (final station in stations) station.stationId},
        _ => const <String>{},
      };
      return FieldChoices(found.toList()..sort(), open: true);
    }
    if (format.startsWith(_usedFormat)) {
      final field = format.substring(_usedFormat.length);
      return _usedOrDiscoveredChoices(
        field,
        records[kind] ?? const <RosterRecord>[],
        discoveredModels,
        currentValue(),
      );
    }
    return null;
  };
}

FieldChoices _usedOrDiscoveredChoices(
  String field,
  List<RosterRecord> records,
  List<DiscoveredModels> discoveredModels,
  Map<String, Object?> value,
) {
  final handlers = <String>{};
  if (value['handler'] case final String handler when handler.isNotEmpty) {
    handlers.add(handler);
  }
  if (value['route'] case final List<dynamic> routes) {
    for (final route in routes) {
      if (route is Map) {
        if (route['handler'] case final String handler
            when handler.isNotEmpty) {
          handlers.add(handler);
        }
      }
    }
  }
  final matching = handlers.isEmpty
      ? discoveredModels
      : [
          for (final entry in discoveredModels)
            if (handlers.contains(entry.handler)) entry,
        ];
  final found = <String>{};
  final labels = <String, String>{};
  if (field == 'model') {
    for (final entry in matching) {
      if (entry.options.models.value case final models?) {
        for (final model in models) {
          found.add(model.id);
          if (model.name case final name? when name != model.id) {
            labels.putIfAbsent(model.id, () => '$name (${model.id})');
          }
        }
      }
    }
  } else if (field == 'effort') {
    for (final entry in matching) {
      if (entry.options.efforts.value case final efforts?) {
        for (final effort in efforts) {
          found.add(effort.id);
        }
      }
      if (entry.options.models.value case final models?) {
        for (final model in models) {
          found.addAll(model.efforts);
        }
      }
    }
  }
  final used = <String>{};
  for (final record in records) {
    if (record.definition[field] case final String value) {
      used.add(value);
    }
    if (field == 'model' && record.definition['models'] is List<dynamic>) {
      for (final item in record.definition['models'] as List<dynamic>) {
        if (item is String) used.add(item);
      }
    }
    if (record.definition['route'] case final List<dynamic> routes) {
      for (final route in routes) {
        if (route is Map) {
          if (route[field] case final String value) {
            used.add(value);
          }
        }
      }
    }
  }
  final ordered = <String>[
    ...found,
    ...(used.where((item) => !found.contains(item)).toList()..sort()),
  ];
  return FieldChoices(ordered, open: true, labels: labels);
}

/// Opens the form for a new record of `kind`, or for the one keyed `recordKey`. Answers the
/// accepted change.
Future<RosterChange?> showRecordEditor(
  BuildContext context, {
  required MissionBoard board,
  required String kind,
  String? recordKey,
  String? station,
}) {
  final narrow = MediaQuery.sizeOf(context).width < 600;
  return showDialog<RosterChange>(
    context: context,
    builder: (context) {
      final editor = _RecordEditor(
        board: board,
        kind: kind,
        recordKey: recordKey,
        station: station,
        narrow: narrow,
      );
      return narrow
          ? Dialog.fullscreen(child: editor)
          : Dialog(
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 680),
                child: editor,
              ),
            );
    },
  );
}

class _RecordEditor extends StatefulWidget {
  const _RecordEditor({
    required this.board,
    required this.kind,
    required this.recordKey,
    required this.narrow,
    this.station,
  });

  final MissionBoard board;
  final String kind;
  final String? recordKey;

  /// The Station whose own record this is; null for the global one.
  final String? station;
  final bool narrow;

  @override
  State<_RecordEditor> createState() => _RecordEditorState();
}

class _RecordEditorState extends State<_RecordEditor> {
  final _key = TextEditingController();
  RecordFormSpec? _spec;
  OoFormModel? _model;
  ChoicesFor? _choices;
  ProvidersReport _providers = const ProvidersReport();
  List<DiscoveredModels> _discoveredModels = const [];

  /// The record as stored: what the form does not draw is kept as it is.
  Map<String, Object?> _original = const {};

  /// Where the settings of a chosen provider go, and the form drawn for each.
  List<SettingsSlot> _slots = const [];
  Map<String, Object?> _mainSchema = const {};
  final _subs = <String, _SlotForm>{};

  /// The slots as they stand for the items and entries the record holds now.
  final _instances = <String, SettingsSlot>{};

  /// The revision of the record read, sent with a save: `0` for a record that must be new.
  String _revision = '0';
  String? _failure;
  String? _problem;
  Map<String, String> _problems = const {};
  bool _saving = false;

  /// What the gateway held the change back for: it loosens these, and saving again confirms it.
  List<String>? _held;
  bool _changed = false;

  bool get _isNew => widget.recordKey == null;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _key.dispose();
    _model?.removeListener(_syncSlots);
    _model?.dispose();
    _disposeSubs();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final spec = await widget.board.loadRecordForm(widget.kind);
      var definition = const <String, Object?>{};
      var revision = '0';
      if (widget.recordKey case final key?) {
        final records = await widget.board.loadRoster(
          widget.kind,
          station: widget.station,
        );
        final record = records.records.where((record) => record.key == key);
        if (record.isEmpty) {
          throw StateError('$key is no longer in the roster.');
        }
        definition = record.single.definition;
        revision = record.single.revision;
      }
      final ProvidersReport providers;
      try {
        providers = await widget.board.loadProviders();
      } on Object {
        return _fail('The providers the hosts report could not be read.');
      }
      final slots = settingsSlots(spec.schema);
      var discoveredModels = const <DiscoveredModels>[];
      if (widget.board.canReadRoster &&
          slots.any((slot) => slot.kind == 'ai6_agent_handler')) {
        try {
          discoveredModels = await widget.board.loadModels();
        } on StateError {
          discoveredModels = const [];
        }
      }
      final choices = await _choicesFor(
        widget.board,
        widget.kind,
        widget.recordKey,
        spec,
        providers,
        discoveredModels,
        () => _model?.value() ?? const {},
      );
      if (!mounted) return;
      final previous = _model;
      previous?.removeListener(_syncSlots);
      final mainSchema = withoutSettings(spec.schema, slots);
      final shown = _drawn(mainSchema, slots, definition);
      _disposeSubs();
      setState(() {
        _spec = spec;
        _choices = choices;
        _providers = providers;
        _discoveredModels = discoveredModels;
        _original = definition;
        _slots = slots;
        _mainSchema = mainSchema;
        _revision = revision;
        _model = ooFormModel(
          schema: mainSchema,
          form: formFor(mainSchema, spec.form),
          value: shown,
        )..addListener(_syncSlots);
        _changed = false;
        _problem = null;
        _problems = const {};
        _failure = null;
      });
      previous?.dispose();
      _syncSlots(stored: true);
    } on StateError catch (error) {
      if (mounted) setState(() => _failure = error.message);
    } on Object catch (error) {
      if (mounted) {
        setState(() => _failure = 'This form cannot be shown here: $error');
      }
    }
  }

  void _fail(String message) {
    if (mounted) setState(() => _failure = message);
  }

  void _disposeSubs() {
    for (final sub in _subs.values) {
      sub.model?.dispose();
    }
    _subs.clear();
    _instances.clear();
  }

  /// The stored record as the main form draws it: without the settings fields, which are drawn
  /// from the chosen provider's own schema, and with a group that holds a bare word emptied.
  Map<String, Object?> _drawn(
    Map<String, Object?> schema,
    List<SettingsSlot> slots,
    Map<String, Object?> stored,
  ) {
    final copy =
        shaped(schema, _deepCopy(stored)) as Map<String, Object?>? ??
        <String, Object?>{};
    for (final template in slots) {
      for (final slot in expandSlot(template, copy)) {
        final parent = objectAt(copy, slot.parent);
        if (parent == null) continue;
        if (slot.flat) {
          final known = declaredAt(schema, slot.parent);
          parent.removeWhere((key, _) => !known.contains(key));
        } else {
          parent.remove(slot.field);
        }
      }
    }
    return copy;
  }

  static Object? _deepCopy(Object? value) => switch (value) {
    Map() => {
      for (final MapEntry(:key, :value) in value.entries)
        key as String: _deepCopy(value),
    },
    List() => [for (final item in value) _deepCopy(item)],
    _ => value,
  };

  /// Draws the settings form of each slot's chosen provider again when the choice changed.
  void _syncSlots({bool stored = false}) {
    final model = _model;
    if (model == null || !mounted) return;
    final value = model.value();
    var changed = false;
    final present = <String>{};
    for (final template in _slots) {
      for (final slot in expandSlot(template, value)) {
        present.add(slot.id);
        _instances[slot.id] = slot;
        final chosen = switch (objectAt(value, slot.parent)?[slot.sibling]) {
          final String name when name.isNotEmpty => name,
          _ => _implied(slot),
        };
        final held = _subs[slot.id];
        if (held != null && held.provider == chosen) continue;
        held?.model?.dispose();
        _subs[slot.id] = _slotForm(slot, chosen);
        changed = true;
      }
    }
    for (final id in _subs.keys.where((id) => !present.contains(id)).toList()) {
      _subs.remove(id)?.model?.dispose();
      _instances.remove(id);
      changed = true;
    }
    if (changed || stored) setState(() {});
  }

  /// The stored settings of a slot: its field's object, or for flat settings the keys beside the
  /// provider's name that the record's own form does not declare.
  Map<String, Object?> _storedSettings(SettingsSlot slot) {
    final parent = objectAt(_original, slot.parent);
    if (parent == null) return {};
    if (slot.flat) {
      final known = declaredAt(_mainSchema, slot.parent);
      return {
        for (final MapEntry(:key, :value) in parent.entries)
          if (!known.contains(key)) key: value,
      };
    }
    return objectAt(parent, [slot.field]) ?? {};
  }

  _SlotForm _slotForm(SettingsSlot slot, String? chosen) {
    if (chosen == null) return const _SlotForm(null);
    final provider = _providers.find(slot.kind, chosen);
    final storedFor =
        objectAt(_original, slot.parent)?[slot.sibling] ?? _implied(slot);
    final stored = storedFor == chosen ? _storedSettings(slot) : {};
    if (provider == null) return _SlotForm(chosen, unreported: true);
    final schema = provider.schema;
    if (schema == null) {
      return _SlotForm(chosen, omitted: provider.schemaOmitted);
    }
    final limited = forSection(schema, slot.section);
    final known = declaredAt(limited, const []);
    return _SlotForm(
      chosen,
      model: ooFormModel(
        schema: limited,
        form: formFor(limited, provider.form),
        value: {
          for (final MapEntry(:key, :value) in stored.entries)
            if (known.contains(key)) key: value,
        },
      ),
    );
  }

  /// Whether the settings form of a provider is drawn under the narrowing in force: only a
  /// search that its words, the provider or a setting's name match keeps it.
  bool _slotShown(OoFormModel model, SettingsSlot slot, _SlotForm sub) {
    if (model.modifiedOnly) return false;
    if (model.query.isEmpty) return true;
    final words = [
      slot.title,
      slot.id,
      sub.provider ?? '',
      for (final key in sub.model?.schema.memberKeys ?? const <String>[]) ...[
        key,
        sub.model!.schema.member(key)?.title ?? '',
      ],
    ].join(' ').toLowerCase();
    return words.contains(model.query);
  }

  /// What the form and the settings forms hold, as the record: keys the forms do not draw stay as
  /// stored.
  Map<String, Object?>? _assemble(Map<String, String> issues) {
    final definition = _model!.value(issues: issues);
    for (final slot in [
      for (final template in _slots) ...expandSlot(template, definition),
    ]) {
      final parent = objectAt(definition, slot.parent);
      if (parent == null) continue;
      final sub = _subs[slot.id];
      final stored = _storedSettings(slot);
      Map<String, Object?> settings;
      if (sub?.model != null) {
        final subIssues = <String, String>{};
        settings = sub!.model!.value(issues: subIssues);
        for (final MapEntry(:key, :value) in subIssues.entries) {
          issues['${slot.id}.$key'] = value;
        }
        final known = declaredAt(sub.model!.schema.node, const []);
        for (final MapEntry(:key, :value) in stored.entries) {
          if (!known.contains(key) && sub.provider == _storedProvider(slot)) {
            settings[key] = value;
          }
        }
      } else if (sub?.unreported == true || sub?.omitted == true) {
        settings = _storedProvider(slot) == sub?.provider ? stored : {};
      } else if (sub?.provider == null && _storedProvider(slot) == null) {
        // No provider is chosen (a Source instance is then the provider its name says): what
        // is stored beside it stays.
        settings = stored;
      } else {
        settings = {};
      }
      if (slot.flat) {
        parent.addAll(settings);
      } else if (settings.isNotEmpty) {
        parent[slot.field] = settings;
      }
    }
    _keepUndrawn(_original, definition, _mainSchema, const []);
    return definition;
  }

  /// The provider an instance without one chosen is: a Source is the provider its name says.
  String? _implied(SettingsSlot slot) =>
      slot.kind == 'ai6_source' && slot.parent.isNotEmpty
      ? slot.parent.last
      : null;

  String? _storedProvider(SettingsSlot slot) =>
      objectAt(_original, slot.parent)?[slot.sibling] as String?;

  /// Copies the keys of `stored` the schema at `path` does not declare into `into`.
  void _keepUndrawn(
    Map<String, Object?> stored,
    Map<String, Object?> into,
    Map<String, Object?> schema,
    List<String> path,
  ) {
    final here = objectAt(stored, path);
    final there = objectAt(into, path);
    if (here == null || there == null) return;
    final known = declaredAt(schema, path);
    for (final MapEntry(:key, :value) in here.entries) {
      if (known.isEmpty) break;
      final settingsField = _slots.any(
        (slot) =>
            _sameParent(slot.parent, path) && (slot.flat || slot.field == key),
      );
      if (!known.contains(key) && !settingsField) {
        there.putIfAbsent(key, () => value);
      } else if (known.contains(key) && value is Map && there[key] is Map) {
        _keepUndrawn(stored, into, schema, [...path, key]);
      }
    }
  }

  static bool _sameParent(List<String> a, List<String> b) =>
      a.length == b.length &&
      [for (var i = 0; i < a.length; i++) a[i] == b[i]].every((same) => same);

  Future<void> _save({bool confirm = false}) async {
    final model = _model!;
    final spec = _spec!;
    final key = spec.fixedKey ?? widget.recordKey ?? _key.text.trim();
    if (key.isEmpty) {
      setState(() => _problem = '${spec.keyTitle}: this is needed.');
      return;
    }
    final issues = <String, String>{};
    final definition = _assemble(issues)!;
    if (issues.isNotEmpty) {
      setState(() {
        _problems = issues;
        _problem = 'Some fields need another look.';
      });
      return;
    }
    setState(() {
      _saving = true;
      _problem = null;
      _problems = const {};
      _changed = false;
      _held = null;
    });
    try {
      final change = await widget.board.saveRosterRecord(
        widget.kind,
        key,
        definition,
        revision: _revision,
        confirm: confirm,
        station: widget.station,
      );
      if (mounted) Navigator.of(context).pop(change);
    } on RosterHeld catch (held) {
      if (mounted) setState(() => _held = held.weakened);
    } on RosterRefused catch (refused) {
      if (!mounted) return;
      final field = model.fieldNamedIn(refused.reason);
      setState(() {
        if (field == null) {
          _problem = refused.reason;
        } else {
          _problems = {field: refused.reason};
          _problem = 'The roster refused this. See the field marked below.';
        }
      });
    } on RosterChanged {
      if (mounted) setState(() => _changed = true);
    } on Object catch (error) {
      if (mounted) {
        setState(
          () =>
              _problem = error is StateError ? error.message : error.toString(),
        );
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  void _showConfiguration() {
    final model = _model;
    if (model == null) return;
    final key = _spec?.fixedKey ?? widget.recordKey ?? _key.text.trim();
    unawaited(
      showRecordConfiguration(
        context,
        kind: widget.kind,
        recordKey: key.isEmpty ? 'new' : key,
        definition: model.value(),
        schema: model.schema,
        singleton: _spec?.fixedKey != null,
      ),
    );
  }

  String get _title {
    final name = _recordNames[widget.kind] ?? widget.kind;
    final where = widget.station == null ? '' : ' on ${widget.station}';
    if (_spec?.fixedKey != null) return '$name$where';
    return _isNew ? 'Add $name$where' : 'Edit ${widget.recordKey}$where';
  }

  /// The record as a save would store it, for the review of what changes; null while a field
  /// holds text that does not read.
  Map<String, Object?>? _pending() {
    if (_model == null) return null;
    final issues = <String, String>{};
    final definition = _assemble(issues);
    return issues.isEmpty ? definition : null;
  }

  bool _isSecret(String path) {
    var at = FieldSchema(_spec!.schema);
    for (final step in path.split('.')) {
      final next = at.member(step) ?? at.values ?? at.items;
      if (next == null) return false;
      if (next.sensitive) return true;
      at = next;
    }
    return false;
  }

  List<RecordChange> _changes() {
    final pending = _pending();
    if (pending == null || _spec == null) return const [];
    return diffRecords(_original, pending, secret: _isSecret);
  }

  String _configurationText() {
    final key = _spec?.fixedKey ?? widget.recordKey ?? _key.text.trim();
    return recordConfigurationText(
      kind: widget.kind,
      recordKey: key.isEmpty ? 'new' : key,
      definition: _pending() ?? const {},
      schema: _model!.schema,
      singleton: _spec?.fixedKey != null,
    );
  }

  @override
  Widget build(BuildContext context) {
    final spec = _spec;
    final model = _model;
    final theme = Theme.of(context);
    return Column(
      mainAxisSize: widget.narrow ? MainAxisSize.max : MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(24, 20, 24, 8),
          child: Semantics(
            header: true,
            child: Text(_title, style: theme.textTheme.titleLarge),
          ),
        ),
        Flexible(
          child: spec == null || model == null
              ? Padding(
                  padding: const EdgeInsets.all(24),
                  child: _failure != null
                      ? Text(_failure!)
                      : const Center(child: CircularProgressIndicator()),
                )
              : SingleChildScrollView(
                  padding: const EdgeInsets.fromLTRB(24, 0, 24, 12),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      if (_changed)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 12),
                          child: _ChangedNotice(
                            onReload: () => unawaited(_load()),
                          ),
                        ),
                      if (_held case final held?)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 12),
                          child: _HeldNotice(
                            weakened: held,
                            onConfirm: _saving
                                ? null
                                : () => unawaited(_save(confirm: true)),
                          ),
                        ),
                      if (_problem case final problem?)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 12),
                          child: Text(
                            problem,
                            key: const Key('record-form-problem'),
                            style: TextStyle(color: theme.colorScheme.error),
                          ),
                        ),
                      if (widget.station != null)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 12),
                          child: Text(
                            'This is the record Station ${widget.station} has of its own; '
                            'it wins over the global one on that Station only.',
                            key: const Key('record-form-scope'),
                            style: theme.textTheme.bodySmall,
                          ),
                        ),
                      if (widget.station != null)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 12),
                          child: ConfigStatusBanner(
                            revision: _revision,
                            writable: true,
                            stations: widget.board.stationBoard.stations,
                            station: widget.station,
                          ),
                        ),
                      if (spec.fixedKey == null && _isNew)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 16),
                          child: TextField(
                            key: const Key('record-form-key'),
                            controller: _key,
                            enabled: !_saving,
                            decoration: InputDecoration(
                              labelText: '${spec.keyTitle} (required)',
                              helperText: spec.keyDescription,
                              helperMaxLines: 3,
                              border: const OutlineInputBorder(),
                            ),
                          ),
                        ),
                      FormToolbar(key: ValueKey(model), model: model),
                      OoFormView(
                        // A reloaded record starts its boxes over.
                        key: ObjectKey(model),
                        model: model,
                        choicesFor: _choices,
                        problems: _problems,
                        enabled: !_saving,
                      ),
                      for (final slot in _instances.values)
                        if (_subs[slot.id] case final sub?
                            when _slotShown(model, slot, sub))
                          _SettingsSection(
                            key: Key('provider-settings-${slot.id}'),
                            slot: slot,
                            form: sub,
                            enabled: !_saving,
                            discoveredModels: _discoveredModels,
                          ),
                      ListenableBuilder(
                        listenable: Listenable.merge([
                          model,
                          for (final sub in _subs.values)
                            if (sub.model != null) sub.model!,
                        ]),
                        builder: (context, _) => ChangesPanel(
                          changes: _changes(),
                          configuration: _configurationText,
                        ),
                      ),
                    ],
                  ),
                ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 12),
          child: Wrap(
            alignment: WrapAlignment.end,
            spacing: 8,
            runSpacing: 4,
            children: [
              if (model != null)
                TextButton(
                  onPressed: _showConfiguration,
                  child: const Text('As configuration'),
                ),
              TextButton(
                onPressed: _saving ? null : () => Navigator.of(context).pop(),
                child: const Text('Cancel'),
              ),
              FilledButton(
                onPressed: _saving || model == null
                    ? null
                    : () => unawaited(_save()),
                child: Text(_saving ? 'Saving…' : 'Save'),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

/// The settings form of one provider choice: the provider it is drawn for, and the form.
class _SlotForm {
  const _SlotForm(
    this.provider, {
    this.model,
    this.unreported = false,
    this.omitted = false,
  });

  /// The ID chosen, or null while nothing is.
  final String? provider;
  final FormModel? model;

  /// Whether no host reports the chosen provider, so nothing says what it takes.
  final bool unreported;

  /// Whether the host left the schema out of its report.
  final bool omitted;
}

class _SettingsSection extends StatelessWidget {
  const _SettingsSection({
    required this.slot,
    required this.form,
    required this.enabled,
    this.discoveredModels = const [],
    super.key,
  });

  final SettingsSlot slot;
  final _SlotForm form;
  final bool enabled;
  final List<DiscoveredModels> discoveredModels;

  @override
  Widget build(BuildContext context) {
    final provider = form.provider;
    if (provider == null) return const SizedBox.shrink();
    final theme = Theme.of(context);
    final small = theme.textTheme.bodySmall;
    final model = form.model;
    final matching = slot.kind == 'ai6_agent_handler'
        ? [
            for (final entry in discoveredModels)
              if (entry.handler == provider) entry,
          ]
        : const <DiscoveredModels>[];
    return Padding(
      padding: const EdgeInsets.only(top: 16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 8,
        children: [
          Semantics(
            header: true,
            child: Text(
              slot.parent.isEmpty
                  ? '${slot.title}: $provider'
                  : '${slot.title} (${slot.parent.join(' ')}): $provider',
              style: theme.textTheme.titleSmall,
            ),
          ),
          if (model != null)
            OoFormView(key: ObjectKey(model), model: model, enabled: enabled)
          else if (form.unreported)
            Text(
              'No Station reports $provider, so what it takes is not known here. '
              'Its settings stay as stored.',
              style: small,
            )
          else if (form.omitted)
            Text(
              'A host left $provider\'s settings out of its report. They stay as stored.',
              style: small,
            )
          else
            Text('$provider takes no settings.', style: small),
          if (slot.kind == 'ai6_agent_handler')
            Column(
              key: Key('start-options-${slot.id}'),
              crossAxisAlignment: CrossAxisAlignment.start,
              spacing: 4,
              children: [
                if (matching.isEmpty)
                  Text(
                    'No Station has reported start options for $provider yet.',
                    style: small,
                  )
                else
                  for (final entry in matching) ...[
                    Text(
                      '${entry.source} · ${entry.station}',
                      style: theme.textTheme.labelMedium,
                    ),
                    StartOptionsDetails(entry: entry, style: small),
                  ],
              ],
            ),
        ],
      ),
    );
  }
}

/// A change the gateway held back because it loosens what is in force: what it loosens, and the
/// button that saves it anyway.
class _HeldNotice extends StatelessWidget {
  const _HeldNotice({required this.weakened, required this.onConfirm});

  final List<String> weakened;
  final VoidCallback? onConfirm;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Card(
      key: const Key('record-form-held'),
      margin: EdgeInsets.zero,
      color: colors.errorContainer,
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 4,
          children: [
            Text(
              'Nothing was saved. This change loosens what is in force:',
              style: TextStyle(color: colors.onErrorContainer),
            ),
            for (final line in weakened)
              Text('• $line', style: TextStyle(color: colors.onErrorContainer)),
            Align(
              alignment: Alignment.centerRight,
              child: FilledButton(
                key: const Key('record-form-confirm'),
                onPressed: onConfirm,
                child: const Text('Save anyway'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _ChangedNotice extends StatelessWidget {
  const _ChangedNotice({required this.onReload});

  final VoidCallback onReload;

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
          children: [
            Text(
              'Someone changed this record after you opened it, so nothing was '
              'saved. Reload shows what it holds now and drops what you typed here.',
              style: TextStyle(color: colors.onErrorContainer),
            ),
            Align(
              alignment: Alignment.centerRight,
              child: TextButton(
                onPressed: onReload,
                child: Text(
                  'Reload',
                  style: TextStyle(color: colors.onErrorContainer),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// Add, edit and remove of one kind of record, for a page that shows those records: gated as
/// the Roster page is, on `roster.manage` and a roster that takes edits, and telling where the
/// Stations stand with what was saved.
mixin RecordActions<T extends StatefulWidget> on State<T> {
  MissionBoard get recordBoard;
  String get recordKind;

  /// Asked after an accepted change, to read the page's records again.
  Future<void> recordsChanged();

  bool _takesEdits = false;

  /// The roster revision the last accepted change moved to, until it is dismissed.
  String? savedRevision;

  bool get canChangeRecords =>
      recordBoard.canManageRecords(recordKind) && _takesEdits;

  Future<void> checkRecordsTakeEdits() async {
    if (!recordBoard.canManageRecords(recordKind)) return;
    try {
      final records = await recordBoard.loadRoster(recordKind);
      if (mounted) setState(() => _takesEdits = records.writable);
    } on StateError {
      if (mounted) setState(() => _takesEdits = false);
    }
  }

  void _saved(RosterChange change) {
    setState(() => savedRevision = change.revision);
    unawaited(recordsChanged());
  }

  Future<void> editRecord([String? key]) async {
    final change = await showRecordEditor(
      context,
      board: recordBoard,
      kind: recordKind,
      recordKey: key,
    );
    if (change != null && mounted) _saved(change);
  }

  Future<void> removeRecord(String key) async {
    final messenger = ScaffoldMessenger.of(context);
    void say(String text) =>
        messenger.showSnackBar(SnackBar(content: Text(text)));
    try {
      final records = await recordBoard.loadRoster(recordKind);
      final found = records.records.where((record) => record.key == key);
      if (!mounted) return;
      final change = await confirmRemoveRecord(
        context,
        board: recordBoard,
        kind: recordKind,
        recordKey: key,
        revision: found.isEmpty ? null : found.single.revision,
      );
      if (change != null && mounted) _saved(change);
    } on RosterRefused catch (refused) {
      say('Refused: ${refused.reason}');
    } on RosterChanged {
      say('Someone changed this record meanwhile; nothing was removed.');
    } on StateError catch (error) {
      say(error.message);
    }
  }

  /// What the last change came to, when there is one to show.
  Widget? recordReachNote() {
    final revision = savedRevision;
    if (revision == null) return null;
    return RosterReachNote(
      revision: revision,
      stations: recordBoard.stationBoard.stations,
      onDismiss: () => setState(() => savedRevision = null),
    );
  }
}

/// The record as the configuration files would hold it, for reading and copying. A secret the
/// schema marks is not shown.
Future<void> showRecordConfiguration(
  BuildContext context, {
  required String kind,
  required String recordKey,
  required Map<String, Object?> definition,
  required FieldSchema schema,
  bool singleton = false,
}) {
  final text = recordConfigurationText(
    kind: kind,
    recordKey: recordKey,
    definition: definition,
    schema: schema,
    singleton: singleton,
  );
  return showDialog<void>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('As configuration'),
      content: SizedBox(
        width: 560,
        child: SingleChildScrollView(child: SelectableText(text)),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Close'),
        ),
      ],
    ),
  );
}

/// The record as the configuration files hold it: the table of its family, a singleton's
/// whole table, a provider library as a `[[library]]` entry.
String recordConfigurationText({
  required String kind,
  required String recordKey,
  required Map<String, Object?> definition,
  required FieldSchema schema,
  bool singleton = false,
}) {
  final shown = <String, Object?>{
    for (final MapEntry(:key, :value) in definition.entries)
      if (value != null && schema.member(key)?.sensitive != true) key: value,
  };
  final table = _tables[kind];
  final Map<String, Object?> file;
  if (kind == 'plugins') {
    file = {
      'library': [
        {'file': recordKey, ...shown},
      ],
    };
  } else if (table == null) {
    file = {kind: shown};
  } else if (singleton) {
    file = {table: shown};
  } else {
    file = {
      table: {recordKey: shown},
    };
  }
  try {
    return TomlDocument.fromMap(file).toString();
  } on Object {
    return const JsonEncoder.withIndent('  ').convert(file);
  }
}

/// Every place another record names the record `key` of `kind`, in words.
Future<List<String>> recordDependents(
  MissionBoard board,
  String kind,
  String key,
) async {
  final format = '$_recordFormat$kind';
  final found = <String>[];
  void walk(String owner, FieldSchema at, Object? value, String title) {
    final named = at.format == format || at.items?.format == format;
    if (named && (value == key || (value is List && value.contains(key)))) {
      found.add('$owner: $title');
    }
    if (value is Map) {
      for (final MapEntry(key: name, :value) in value.entries) {
        final member = at.member(name as String) ?? at.memberArm?.member(name);
        final inner = member ?? at.values;
        if (inner != null) {
          walk(owner, inner, value, member == null ? title : member.title);
        }
      }
    }
  }

  await Future.wait(
    _recordNames.entries.map((entry) async {
      final RecordFormSpec spec;
      final RosterRecords records;
      try {
        spec = await board.loadRecordForm(entry.key);
        records = await board.loadRoster(entry.key);
      } on Object {
        return;
      }
      for (final record in records.records) {
        if (entry.key == kind && record.key == key) continue;
        walk(
          '${entry.value} ${record.key}',
          FieldSchema(spec.schema),
          record.definition,
          entry.value,
        );
      }
    }),
  );
  return found..sort();
}

/// Asks before removing the record `key` of `kind`, naming what depends on it, and removes it.
/// Answers the accepted change; a failure is thrown as the gateway words it.
Future<RosterChange?> confirmRemoveRecord(
  BuildContext context, {
  required MissionBoard board,
  required String kind,
  required String recordKey,
  String? revision,
  String? station,
}) async {
  final dependents = await recordDependents(board, kind, recordKey);
  if (!context.mounted) return null;
  final confirmed = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text('Remove $recordKey?'),
      content: SizedBox(
        width: 480,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            spacing: 8,
            children: [
              const Text(
                'Every Station stops using it at its next poll. Running Runs keep '
                'the roster they started with.',
              ),
              if (dependents.isEmpty)
                const Text('Nothing else in the roster names it.')
              else ...[
                const Text(
                  'These name it, and the roster may refuse the removal:',
                ),
                for (final line in dependents) Text('• $line'),
              ],
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: () => Navigator.of(context).pop(true),
          child: const Text('Remove'),
        ),
      ],
    ),
  );
  if (confirmed != true) return null;
  return board.deleteRosterRecord(
    kind,
    recordKey,
    revision: revision,
    station: station,
  );
}

/// Where the Stations stand with a roster revision: which run it, which do not yet, and what
/// any refused or waits to restart for.
class RosterReachNote extends StatelessWidget {
  const RosterReachNote({
    required this.revision,
    required this.stations,
    this.onDismiss,
    super.key,
  });

  /// In decimal.
  final String revision;
  final List<StationSummary> stations;
  final VoidCallback? onDismiss;

  @override
  Widget build(BuildContext context) {
    final small = Theme.of(context).textTheme.bodySmall;
    final reporting = [
      for (final station in stations)
        if (station.config case final config?) (station.stationId, config),
    ];
    final applied = [
      for (final (station, config) in reporting)
        if (config.revision == revision) station,
    ];
    final waiting = [
      for (final (station, config) in reporting)
        if (config.revision != revision) station,
    ];
    return Card(
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(12, 8, 4, 8),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 2,
                children: [
                  Text(
                    'Saved as roster revision $revision. '
                    'Each Station takes it up at its next poll.',
                  ),
                  if (applied.isNotEmpty)
                    Text('Running it: ${applied.join(', ')}', style: small),
                  if (waiting.isNotEmpty)
                    Text('Not yet: ${waiting.join(', ')}', style: small),
                  for (final (station, config) in reporting) ...[
                    for (final reason in config.refused)
                      Text('$station refused: $reason', style: small),
                    for (final file in config.needsRestart)
                      Text(
                        '$station: $file changed; restart it to apply',
                        style: small,
                      ),
                  ],
                ],
              ),
            ),
            if (onDismiss != null)
              IconButton(
                tooltip: 'Dismiss',
                onPressed: onDismiss,
                icon: const Icon(Icons.close),
              ),
          ],
        ),
      ),
    );
  }
}
