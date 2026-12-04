import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/forms/form_host.dart';
import 'package:outer_office/roster/record_text.dart';
import 'package:outer_office/settings/config_format.dart';

final _forms = jsonDecode(
  File('assets/record_forms.json').readAsStringSync(),
) as Map<String, dynamic>;

/// The kinds of record the gateway gives a form: the others of the file are editors inside one.
final _kinds = [
  for (final kind in _forms.keys)
    if (!{
      'agent_roles',
      'access_roles',
      'access_rules',
      'accounts',
      'account_groups',
    }.contains(kind))
      kind,
];

RecordFormSpec _spec(String kind) =>
    RecordFormSpec.fromJson(_forms[kind] as Map<String, dynamic>);

void main() {
  test(
    'every kind of record has the table its configuration files file it under',
    () {
      expect(_kinds, isNotEmpty);
      for (final kind in _kinds) {
        expect(recordTables, contains(kind), reason: kind);
      }
    },
  );

  test('a family is a table of records, a singleton its own table, a library an entry', () {
    for (final kind in _kinds) {
      final spec = _spec(kind);
      final document = recordDocument(
        kind: kind,
        recordKey: 'k',
        definition: {'a': 1},
        schema: FieldSchema(spec.schema),
        singleton: spec.fixedKey != null,
      );
      final table = recordTables[kind]!;
      if (kind == 'plugins') {
        expect(document, {
          'library': [
            {'file': 'k', 'a': 1},
          ],
        });
      } else if (spec.fixedKey != null) {
        expect(document, {
          table: {'a': 1},
        }, reason: kind);
      } else {
        expect(document, {
          table: {
            'k': {'a': 1},
          },
        }, reason: kind);
      }
    }
  });

  test('a key with no value is left out, however deep, and every format reads the rest back', () {
    final spec = _spec('agents');
    for (final format in RecordTextFormat.values) {
      final text = recordConfigurationText(
        kind: 'agents',
        recordKey: '007',
        definition: {
          'handler': 'claude',
          'model': null,
          'env': {'A': 'b', 'C': null},
          'route': [
            {'handler': 'codex', 'model': null},
          ],
        },
        schema: FieldSchema(spec.schema),
        format: format,
      );
      expect(readConfig(text, path: 'agents.${format.format.name}'), {
        'agent': {
          '007': {
            'handler': 'claude',
            'env': {'A': 'b'},
            'route': [
              {'handler': 'codex'},
            ],
          },
        },
      }, reason: format.label);
    }
  });

  test('a record a format cannot hold is told so, not shown wrongly', () {
    final text = recordConfigurationText(
      kind: 'agents',
      recordKey: '007',
      definition: {
        'ratio': [double.infinity],
      },
      schema: FieldSchema(_spec('agents').schema),
      format: RecordTextFormat.yaml,
    );
    expect(text, startsWith('This record has no YAML form'));
  });
}
