import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/settings/config_format.dart';

/// What `ai6::bootstrap::format` makes of each document, written by a Rust test
/// (`crates/ai6/src/bootstrap/format/vectors.rs`) that fails when the file is stale.
final _vectors = (jsonDecode(
  File('test/fixtures/config_format_vectors.json').readAsStringSync(),
) as List<dynamic>).cast<Map<String, dynamic>>();

/// Whether [a] and [b] are the same value, a whole number and a fractional one told apart.
bool _same(Object? a, Object? b) {
  if (a is Map && b is Map) {
    return a.length == b.length &&
        a.keys.every((key) => b.containsKey(key) && _same(a[key], b[key]));
  }
  if (a is List && b is List) {
    return a.length == b.length &&
        List.generate(
          a.length,
          (index) => _same(a[index], b[index]),
        ).every((same) => same);
  }
  return a == b && a.runtimeType == b.runtimeType;
}

void main() {
  test(
    'the fixture is there and holds documents and refusals of each format',
    () {
      expect(_vectors.length, greaterThan(80));
      expect(
        _vectors.where((vector) => vector.containsKey('document')).length,
        greaterThan(40),
      );
      expect(
        _vectors.where((vector) => vector.containsKey('refused')).length,
        greaterThan(30),
      );
      for (final format in ['toml', 'json', 'yaml', 'cfg']) {
        expect(
          _vectors.where(
            (vector) => '${vector['name']}'.startsWith('$format:'),
          ),
          isNotEmpty,
          reason: format,
        );
      }
    },
  );

  group('the same documents as the Rust reader', () {
    for (final vector in _vectors) {
      final name = vector['name'] as String;
      final path = vector['path'] as String;
      final text = vector['text'] as String;
      if (vector.containsKey('document')) {
        final document = vector['document'];
        test('reads $name', () {
          final read = readConfig(text, path: path);
          expect(
            _same(read, document),
            isTrue,
            reason:
                '$name\n  got      ${jsonEncode(read)}\n  expected ${jsonEncode(document)}',
          );
          // A table keeps the order the document wrote it in.
          expect(read.keys.toList(), vector['keys']);
        });
      } else {
        final refused = vector['refused'] as Map<String, dynamic>;
        test('refuses $name', () {
          late FormatException error;
          try {
            readConfig(text, path: path);
            fail('$name was read');
          } on FormatException catch (caught) {
            error = caught;
          }
          for (final word in refused['contains'] as List<dynamic>) {
            expect(error.message, contains('$word'), reason: name);
          }
          for (final word in refused['excludes'] as List<dynamic>) {
            expect(error.message, isNot(contains('$word')), reason: name);
          }
        });
      }
    }
  });

  group('what the app writes reads back', () {
    final document = <String, Object?>{
      'agent': {
        '007': {
          'handler': 'claude',
          'priority': 5,
          'ratio': 1.5,
          'on': true,
          'env': {'LANG': 'C', 'YES': 'yes', 'N': 'n', '1': '2'},
          'words': ['a', 'b: c', 'yes', '123', '', 'true', 'x # y', ' lead'],
          'text': 'line one\nline "two"\t\\ é',
          'route': [
            {'handler': 'codex', 'model': 'm'},
            {
              'handler': 'claude',
              'tags': ['x', 'y'],
              'limits': <String, Object?>{},
              'more': <Object?>[],
            },
          ],
          'matrix': [
            [1, 2],
            ['a'],
          ],
        },
      },
      'library': <Object?>[],
    };
    for (final (format, path) in [
      (ConfigFormat.toml, 'a.toml'),
      (ConfigFormat.json, 'a.json'),
      (ConfigFormat.yaml, 'a.yaml'),
    ]) {
      test('as ${format.name}', () {
        final text = writeConfig(document, format);
        expect(
          _same(readConfig(text, path: path), document),
          isTrue,
          reason: text,
        );
      });
    }

    test('nothing, and a value a format cannot hold', () {
      expect(
        readConfig(writeConfig({}, ConfigFormat.yaml), path: 'a.yaml'),
        {},
      );
      expect(
        readConfig(writeConfig({}, ConfigFormat.toml), path: 'a.toml'),
        {},
      );
      expect(
        () => writeConfig({
          'a': [null],
        }, ConfigFormat.toml),
        throwsFormatException,
      );
      expect(
        () => writeConfig({'a': double.infinity}, ConfigFormat.yaml),
        throwsFormatException,
      );
    });
  });

  test('a message names the file it is given, and never the document', () {
    expect(
      () => readConfig('key = pl4nted\n', path: 'agents.toml', label: 'agents'),
      throwsA(
        isA<FormatException>()
            .having((error) => error.message, 'message', startsWith('agents '))
            .having(
              (error) => error.message,
              'message',
              isNot(contains('pl4nted')),
            ),
      ),
    );
  });
}
