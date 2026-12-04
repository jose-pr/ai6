import 'package:material_ui/material_ui.dart';

import '../forms/form_host.dart' show FieldSchema;
import '../settings/config_format.dart';

/// A way to read a record as configuration text. `cfg` is what a `.cfg` file holds, which is TOML
/// unless its first line names another format, as `ai6ctl get -o cfg` writes it.
enum RecordTextFormat {
  cfg('cfg', ConfigFormat.toml),
  toml('TOML', ConfigFormat.toml),
  json('JSON', ConfigFormat.json),
  yaml('YAML', ConfigFormat.yaml);

  const RecordTextFormat(this.label, this.format);

  /// What a person calls it.
  final String label;

  /// The syntax the text is written in.
  final ConfigFormat format;
}

/// The word the roster's files file a kind's table under.
const recordTables = {
  'operations': 'operation',
  'agents': 'agent',
  'roles': 'role',
  'assistant': 'assistant',
  'covers': 'cover',
  'roster': 'roster',
  'compartments': 'compartment',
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

/// `value` without the keys that hold nothing: a null is a key a document leaves out.
Object? _withoutNulls(Object? value) => switch (value) {
  Map() => {
    for (final MapEntry(:key, value: held) in value.entries)
      if (held != null) key as String: _withoutNulls(held),
  },
  List() => [for (final item in value) _withoutNulls(item)],
  _ => value,
};

/// The document the configuration files hold for the record: the table of its family, a
/// singleton's whole table, a provider library as a `[[library]]` entry. A secret the schema marks
/// is left out, and so is a key with no value.
Map<String, Object?> recordDocument({
  required String kind,
  required String recordKey,
  required Map<String, Object?> definition,
  required FieldSchema schema,
  bool singleton = false,
}) {
  final shown = _withoutNulls({
    for (final MapEntry(:key, :value) in definition.entries)
      if (value != null && schema.member(key)?.sensitive != true) key: value,
  }) as Map<String, Object?>;
  final table = recordTables[kind];
  if (kind == 'plugins') {
    return {
      'library': [
        {'file': recordKey, ...shown},
      ],
    };
  }
  if (table == null) return {kind: shown};
  if (singleton) return {table: shown};
  return {
    table: {recordKey: shown},
  };
}

/// The record as the configuration files hold it, in [format]. A record no format of this kind can
/// hold is told so in words rather than shown wrongly.
String recordConfigurationText({
  required String kind,
  required String recordKey,
  required Map<String, Object?> definition,
  required FieldSchema schema,
  bool singleton = false,
  RecordTextFormat format = RecordTextFormat.cfg,
}) {
  final document = recordDocument(
    kind: kind,
    recordKey: recordKey,
    definition: definition,
    schema: schema,
    singleton: singleton,
  );
  try {
    return writeConfig(document, format.format);
  } on FormatException catch (error) {
    return 'This record has no ${format.label} form: ${error.message}';
  }
}

/// A record as configuration text with a choice of the format it is written in.
class RecordTextView extends StatefulWidget {
  const RecordTextView({
    required this.text,
    this.style,
    this.initial = RecordTextFormat.cfg,
    super.key,
  });

  /// The record in a format; asked again whenever the person picks another.
  final String Function(RecordTextFormat format) text;
  final TextStyle? style;
  final RecordTextFormat initial;

  @override
  State<RecordTextView> createState() => _RecordTextViewState();
}

class _RecordTextViewState extends State<RecordTextView> {
  late RecordTextFormat _format = widget.initial;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      spacing: 8,
      children: [
        SegmentedButton<RecordTextFormat>(
          key: const Key('record-text-formats'),
          showSelectedIcon: false,
          segments: [
            for (final format in RecordTextFormat.values)
              ButtonSegment(
                value: format,
                label: Text(format.label),
                tooltip: format == RecordTextFormat.cfg
                    ? 'A .cfg file: TOML unless its first line names another format'
                    : null,
              ),
          ],
          selected: {_format},
          onSelectionChanged: (chosen) =>
              setState(() => _format = chosen.single),
        ),
        SelectableText(
          widget.text(_format),
          key: const Key('record-text'),
          style: widget.style,
        ),
      ],
    );
  }
}
