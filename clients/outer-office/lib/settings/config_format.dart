import 'dart:convert';

import 'package:toml/toml.dart';
import 'package:yaml/yaml.dart';

/// The formats a configuration document can be written in.
enum ConfigFormat { toml, json, yaml }

/// The extensions a configuration file may have.
const configExtensions = ['cfg', 'toml', 'json', 'yaml', 'yml'];

/// The one reader of configuration documents in Outer Office, mirroring what the Rust programs
/// read through `ai6::bootstrap::format`: `ai6.cfg`, and a record shown to a person.
///
/// A file's extension names its format (`.toml`, `.json`, `.yaml`, `.yml`); a `.cfg` file, or text
/// with no name, names it on its first line, `#!json`, `#!yaml` (`#!yml`) or `#!toml` (the last
/// word of the line, after any `/` or `\`, read without case or leading dots); a document starting
/// `%YAML` is YAML; anything else is TOML. Nothing is guessed from the content. One byte order
/// mark is dropped. A repeated key and a number that is not finite are refused in every format.
/// A YAML plain scalar has its type before anything reads it, as it does there: `yes`, `n` and
/// `off` are booleans, `1_000` and `0b11` are integers, and a table may take another's keys with
/// `<<`.
///
/// `test/fixtures/config_format_vectors.json` holds what the Rust reader makes of a list of
/// documents, and a test here reads the same documents and must agree. Not mirrored: TOML dates
/// and times, which come out as the package's own objects, and the YAML 1.1 octal quirks (`010`).
///
/// Throws a [FormatException] saying where a parser stopped, and never what the document held:
/// the file may hold another program's secret.
Map<String, Object?> readConfig(
  String text, {
  String? path,
  String label = 'ai6.cfg',
}) {
  final format = declaredConfigFormat(text, path: path, label: label);
  final body = configBody(text, path);
  final Object? decoded;
  try {
    decoded = switch (format) {
      ConfigFormat.json => _readJson(body),
      ConfigFormat.yaml => _yamlNode(loadYamlNode(body)),
      ConfigFormat.toml => _finite(TomlDocument.parse(body).toMap()),
    };
  } on _Refused catch (error) {
    throw FormatException(
      '$label is not valid ${format.name}'
      '${_where(text, body, error.offset)}: ${error.reason}',
    );
  } on FormatException catch (error) {
    final repeated =
        error is YamlException && error.message.contains('Duplicate mapping');
    throw FormatException(
      '$label is not valid ${format.name}'
      '${_where(text, body, error.offset)}${repeated ? ': duplicate key' : ''}',
    );
  } on TomlRedefinitionException {
    throw FormatException('$label is not valid toml: duplicate key');
  } on Object {
    throw FormatException('$label is not valid ${format.name}');
  }
  if (decoded == null) return {};
  if (decoded is! Map) throw FormatException('$label is not a table');
  return decoded.cast<String, Object?>();
}

/// The format a file named [path] fixes by its extension; `null` when its first line may say, or
/// when there is no name.
///
/// Throws a [FormatException] for an extension no format takes, as the Rust programs do.
ConfigFormat? fixedConfigFormat(String? path, {String label = 'ai6.cfg'}) {
  if (path == null) return null;
  final name = path.split(RegExp(r'[/\\]')).last;
  final dot = name.lastIndexOf('.');
  final extension = dot < 1 ? '' : name.substring(dot + 1).toLowerCase();
  return switch (extension) {
    'cfg' => null,
    'toml' => ConfigFormat.toml,
    'json' => ConfigFormat.json,
    'yaml' || 'yml' => ConfigFormat.yaml,
    _ => throw FormatException(
      '$label: the extension must be one of ${configExtensions.join(', ')}',
    ),
  };
}

/// The format of [text], a file named [path] or one with no name.
///
/// Throws a [FormatException] for a name no format answers to, listing json, toml and yaml.
ConfigFormat declaredConfigFormat(
  String text, {
  String? path,
  String label = 'ai6.cfg',
}) {
  final fixed = fixedConfigFormat(path, label: label);
  if (fixed != null) return fixed;
  final plain = withoutBom(text);
  final firstLine = plain.split('\n').first.trimRight();
  if (firstLine.startsWith('#!')) {
    final words = firstLine.substring(2).trim().split(RegExp(r'\s+'));
    var name = words.isEmpty ? '' : words.last;
    name = name
        .split(RegExp(r'[/\\]'))
        .last
        .toLowerCase()
        .replaceFirst(RegExp(r'^\.+'), '');
    return switch (name) {
      'json' => ConfigFormat.json,
      'yaml' || 'yml' => ConfigFormat.yaml,
      'toml' => ConfigFormat.toml,
      _ => throw FormatException(
        '$label: the first line names no format; one of json, toml, yaml',
      ),
    };
  }
  if (plain.startsWith('%YAML')) return ConfigFormat.yaml;
  return ConfigFormat.toml;
}

/// [text] without its byte order mark.
String withoutBom(String text) =>
    text.startsWith('\u{feff}') ? text.substring(1) : text;

/// The text without its `#!` line, which no parser sees; a fixed extension does not read one.
String configBody(String text, String? path) {
  final plain = withoutBom(text);
  if (fixedConfigFormat(path) != null || !plain.startsWith('#!')) return plain;
  final end = plain.indexOf('\n');
  return end < 0 ? '' : plain.substring(end + 1);
}

/// The `#!` line of [text], with its newline, when the name does not fix the format and the first
/// line names one; else nothing.
String configHeader(String text, {String? path}) {
  final firstLine = withoutBom(text).split('\n').first;
  return fixedConfigFormat(path) == null && firstLine.startsWith('#!')
      ? '$firstLine\n'
      : '';
}

/// ` at line L, column C` of the file for an offset into its [body], counting a removed first line.
String _where(String text, String body, int? offset) {
  if (offset == null || offset < 0 || offset > body.length) return '';
  final before = body.substring(0, offset);
  final removed = withoutBom(text).length == body.length ? 0 : 1;
  final line = '\n'.allMatches(before).length + 1 + removed;
  final column = offset - (before.lastIndexOf('\n') + 1) + 1;
  return ' at line $line, column $column';
}

/// What a document holds that no format here may, at [offset] into its body when it is known.
class _Refused implements Exception {
  const _Refused(this.offset, this.reason);
  final int? offset;
  final String reason;
}

const _notFinite = 'a non-finite number is not accepted';

/// `jsonDecode` keeps the last of a repeated key, so they are looked for first.
Object? _readJson(String body) {
  final decoded = jsonDecode(body);
  _refuseRepeatedKeys(body);
  return decoded;
}

/// Walks a JSON text that [jsonDecode] has accepted, and throws [_Refused] at the second of any
/// key an object holds twice.
void _refuseRepeatedKeys(String text) {
  // One entry per open container: the keys of an object, null for an array.
  final open = <Set<String>?>[];
  var expectKey = false;
  for (var at = 0; at < text.length; at++) {
    switch (text[at]) {
      case '{':
        open.add(<String>{});
        expectKey = true;
      case '[':
        open.add(null);
        expectKey = false;
      case '}' || ']':
        open.removeLast();
        expectKey = false;
      case ',':
        expectKey = open.isNotEmpty && open.last != null;
      case ':':
        expectKey = false;
      case '"':
        var end = at + 1;
        while (text[end] != '"') {
          end += text[end] == r'\' ? 2 : 1;
        }
        if (expectKey) {
          final key = jsonDecode(text.substring(at, end + 1)) as String;
          if (!open.last!.add(key)) throw _Refused(at, 'duplicate key');
          expectKey = false;
        }
        at = end;
    }
  }
}

/// [value] itself, when no number in it is infinite or not a number.
Object? _finite(Object? value) {
  switch (value) {
    case double() when !value.isFinite:
      throw const _Refused(null, _notFinite);
    case Map():
      value.values.forEach(_finite);
    case List():
      value.forEach(_finite);
  }
  return value;
}

/// The words YAML 1.1 reads as a boolean when they stand plain.
const _yesWords = {'y', 'yes', 'on', 'true'};
const _noWords = {'n', 'no', 'off', 'false'};
final _underscored = RegExp(r'^[-+]?[0-9][0-9_]*$');
final _binary = RegExp(r'^([-+]?)0b([01][01_]*)$');

/// A YAML node as plain maps, lists and scalars.
Object? _yamlNode(YamlNode node) => switch (node) {
  YamlMap map => _yamlMap(map),
  YamlList list => [for (final item in list.nodes) _yamlNode(item)],
  YamlScalar scalar => _yamlScalar(scalar),
  _ => node.value,
};

Object? _yamlScalar(YamlScalar scalar) {
  final value = scalar.value;
  if (value is double && !value.isFinite) {
    throw _Refused(scalar.span.start.offset, _notFinite);
  }
  if (value is! String || scalar.style != ScalarStyle.PLAIN) return value;
  // A plain scalar written as it is: a tag in front of it, or a quote, leaves it text.
  if (scalar.span.text != value) return value;
  final lower = value.toLowerCase();
  if (value.length <= 5 && _isCase(value, lower)) {
    if (_yesWords.contains(lower)) return true;
    if (_noWords.contains(lower)) return false;
  }
  if (_underscored.hasMatch(value)) {
    return int.tryParse(value.replaceAll('_', '')) ?? value;
  }
  if (_binary.firstMatch(value) case final match?) {
    final digits = int.parse(match[2]!.replaceAll('_', ''), radix: 2);
    return match[1] == '-' ? -digits : digits;
  }
  return value;
}

/// Whether [value] is written in one case, or capitalised, as YAML 1.1 reads a word.
bool _isCase(String value, String lower) =>
    value == lower ||
    value == value.toUpperCase() ||
    value == '${lower[0].toUpperCase()}${lower.substring(1)}';

Map<String, Object?> _yamlMap(YamlMap map) {
  final out = <String, Object?>{};
  final merged = <String, Object?>{};
  for (final MapEntry(:key, :value) in map.nodes.entries) {
    final name = '${key.value}';
    if (key is YamlScalar && key.style == ScalarStyle.PLAIN && name == '<<') {
      for (final source in value is YamlList ? value.nodes : [value]) {
        final taken = _yamlNode(source);
        if (taken is! Map) {
          throw _Refused(source.span.start.offset, 'a merge takes tables');
        }
        for (final MapEntry(:key, value: held) in taken.entries) {
          merged.putIfAbsent('$key', () => held);
        }
      }
    } else {
      out[name] = _yamlNode(value);
    }
  }
  return {...merged, ...out};
}

/// [document] as text in [format], for a person to read and edit; it reads back to the same
/// document through [readConfig].
///
/// Throws a [FormatException] when the document has no form in [format], such as a null in a list
/// in TOML.
String writeConfig(Map<String, Object?> document, ConfigFormat format) {
  switch (format) {
    case ConfigFormat.json:
      return '${const JsonEncoder.withIndent('  ').convert(document)}\n';
    case ConfigFormat.toml:
      try {
        return TomlDocument.fromMap(document).toString();
      } on Object {
        throw const FormatException('a null or a value TOML cannot hold');
      }
    case ConfigFormat.yaml:
      return document.isEmpty ? '{}\n' : _block(document, 0);
  }
}

/// A YAML key or word that reads back as text: letters, digits and a few marks, and not a word
/// YAML reads as another type.
final _plainWord = RegExp(r'^[A-Za-z_][A-Za-z0-9_.-]*$');
const _typedWords = {..._yesWords, ..._noWords, 'null'};

String _scalar(Object? value) => switch (value) {
  null => 'null',
  bool() || int() => '$value',
  double() when value.isFinite => '$value',
  double() => throw const FormatException('a number YAML cannot hold'),
  String()
      when _plainWord.hasMatch(value) &&
          !_typedWords.contains(value.toLowerCase()) =>
    value,
  // A JSON string is a YAML double-quoted one.
  String() => jsonEncode(value),
  _ => throw const FormatException('a value YAML cannot hold'),
};

String _inline(Object? value) => switch (value) {
  Map() => '{}',
  List() => '[]',
  _ => _scalar(value),
};

bool _hasItems(Object? value) =>
    (value is Map && value.isNotEmpty) || (value is List && value.isNotEmpty);

/// A map or a list as block lines at [indent] spaces, each ending in a newline.
String _block(Object value, int indent) {
  final pad = ' ' * indent;
  final out = StringBuffer();
  if (value is Map) {
    for (final MapEntry(:key, value: held) in value.entries) {
      final name = _scalar('$key');
      if (_hasItems(held)) {
        out.write('$pad$name:\n${_block(held!, indent + 2)}');
      } else {
        out.write('$pad$name: ${_inline(held)}\n');
      }
    }
  } else if (value is List) {
    for (final item in value) {
      if (_hasItems(item)) {
        // The item's first line shares the dash's.
        out.write('$pad- ${_block(item!, indent + 2).substring(indent + 2)}');
      } else {
        out.write('$pad- ${_inline(item)}\n');
      }
    }
  }
  return out.toString();
}
