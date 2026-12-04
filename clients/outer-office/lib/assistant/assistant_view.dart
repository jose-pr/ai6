import 'dart:convert';
import 'dart:math' as math;

import 'package:a2ui_core/a2ui_core.dart';
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../forms/form_host.dart' show OoFormModel, OoFormView, ooFormModel;
import '../held/held_briefs_page.dart' show revealInvisible;
import '../routes/oo_route.dart';
import '../shell/oo_markdown.dart';
import '../shell/oo_shell.dart' show OoPage;
import '../shell/operation_names.dart';
import 'ai6_catalog.dart';
import 'charts.dart';
import 'entry_kind.dart';

/// The bounds Universal Exports holds views to. It sends its own with each conversation
/// (`view_limits` in the `ready` frame); the defaults are its defaults.
@immutable
class ViewLimits {
  const ViewLimits({
    this.blocks = 24,
    this.viewBytes = 65536,
    this.textBytes = 8192,
    this.shortBytes = 512,
    this.columns = 12,
    this.rows = 200,
    this.items = 100,
    this.series = 8,
    this.points = 200,
    this.pieSlices = 12,
    this.diffBytes = 16384,
    this.fields = 20,
    this.scheduleRows = 50,
    this.graphNodes = 60,
    this.graphEdges = 120,
    this.svgBytes = 32768,
    this.svgElements = 2000,
    this.svgDepth = 16,
    this.components = 256,
    this.messages = 32,
    this.depth = 16,
    this.layouts = 48,
    this.identifierBytes = 256,
  });

  /// The `view_limits` Universal Exports sent; a missing or unusable one keeps its default.
  factory ViewLimits.fromJson(Object? json) {
    final limits = json is Map ? json : const {};
    int read(String key, int fallback) => switch (limits[key]) {
      final int value when value >= 1 => value,
      _ => fallback,
    };
    return ViewLimits(
      blocks: read('blocks', 24),
      viewBytes: read('view_bytes', 65536),
      textBytes: read('text_bytes', 8192),
      shortBytes: read('short_bytes', 512),
      columns: read('columns', 12),
      rows: read('rows', 200),
      items: read('items', 100),
      series: read('series', 8),
      points: read('points', 200),
      pieSlices: read('pie_slices', 12),
      diffBytes: read('diff_bytes', 16384),
      fields: read('fields', 20),
      scheduleRows: read('schedule_rows', 50),
      graphNodes: read('graph_nodes', 60),
      graphEdges: read('graph_edges', 120),
      svgBytes: read('svg_bytes', 32768),
      svgElements: read('svg_elements', 2000),
      svgDepth: read('svg_depth', 16),
      components: read('components', 256),
      messages: read('messages', 32),
      depth: read('depth', 16),
      layouts: read('layouts', 48),
      identifierBytes: read('identifier_bytes', 256),
    );
  }

  final int blocks;
  final int viewBytes;
  final int textBytes;
  final int shortBytes;
  final int columns;
  final int rows;
  final int items;
  final int series;
  final int points;
  final int pieSlices;
  final int diffBytes;
  final int fields;
  final int scheduleRows;
  final int graphNodes;
  final int graphEdges;
  final int svgBytes;
  final int svgElements;
  final int svgDepth;

  /// Components a view defines across its messages.
  final int components;

  /// Messages in one view.
  final int messages;

  /// How deep components nest from the root; the root is at depth 0.
  final int depth;

  /// Layout components (Column and Row) in one view.
  final int layouts;

  /// Bytes of an identifier: a graph node's, a form's field name, an entity ID.
  final int identifierBytes;
}

/// The limits of the view currently being validated; [_compile] sets and restores it.
ViewLimits _limits = const ViewLimits();

/// Validated A2UI v1.0 view surface ready to render (or checked and disposed when only
/// validating).
class AssistantView {
  AssistantView._({
    required this.title,
    required this.surface,
    required this._processor,
  });

  final String? title;
  final SurfaceModel<ComponentImplementation> surface;
  final MessageProcessor<ComponentImplementation> _processor;

  /// Validates an A2UI v1.0 view payload against `dev.coqui.ai6/views/1.0`, [limits], and
  /// all AI6 semantic rules. Throws [FormatException] or [A2uiError] on refusal.
  static AssistantView parse(
    Object? json, {
    ViewLimits limits = const ViewLimits(),
  }) {
    final compiled = compile(json, limits: limits);
    final title = compiled.title;
    compiled.dispose();
    return AssistantView._summary(title: title, surface: compiled.surface);
  }

  AssistantView._summary({required this.title, required this.surface})
    : _processor = MessageProcessor<ComponentImplementation>(
        catalogs: const [],
      );

  /// Parses, validates, and builds a live [SurfaceModel] with [builders] attached. Callers
  /// must invoke [dispose] when done rendering.
  ///
  /// With [live] the surface is a live report's: the gateway checked its components when it
  /// was published, and what they bind to is not there until the feeds answer, so only the
  /// messages are checked here and not what the components draw from data.
  static AssistantView compile(
    Object? json, {
    ViewLimits limits = const ViewLimits(),
    CatalogImplementation? catalog,
    bool live = false,
  }) {
    final outer = _limits;
    _limits = limits;
    try {
      return _compileInternal(json, catalog ?? _noopCatalog, live: live);
    } finally {
      _limits = outer;
    }
  }

  /// Writes [value] at the JSON pointer [path] of the surface's data model, which every
  /// component bound to it redraws from: what a live report's feed answers.
  void setData(String path, Object? value) =>
      surface.dataModel.set(path, value);

  void dispose() => _processor.dispose();
}

final CatalogImplementation _noopCatalog = ai6Catalog({
  for (final name in ai6CatalogApi.components.keys)
    name: (_, _, _, _) => const SizedBox.shrink(),
});

AssistantView _compileInternal(
  Object? raw,
  CatalogImplementation catalog, {
  bool live = false,
}) {
  if (raw is! Map) {
    throw const FormatException(
      'the view must be an A2UI v1.0 payload: {"messages": [...]}',
    );
  }
  final json = raw.cast<String, Object?>();
  if (json.length != 1 || !json.containsKey('messages')) {
    throw const FormatException(
      'show takes an A2UI v1.0 payload: {"messages": [...]}',
    );
  }
  final encodedBytes = utf8.encode(jsonEncode(json)).length;
  if (encodedBytes > _limits.viewBytes) {
    throw FormatException('a view is at most ${_limits.viewBytes} bytes');
  }
  final messages = json['messages'];
  if (messages is! List || messages.isEmpty) {
    throw const FormatException('messages must be a non-empty list');
  }
  if (messages.length > _limits.messages) {
    throw FormatException('a view has at most ${_limits.messages} messages');
  }
  var defined = 0;
  for (final msg in messages) {
    if (msg is! Map) continue;
    for (final key in const ['createSurface', 'updateComponents']) {
      final body = msg[key];
      if (body is Map && body['components'] is List) {
        defined += (body['components'] as List).length;
      }
    }
  }
  if (defined > _limits.components) {
    throw FormatException(
      'a view defines at most ${_limits.components} components',
    );
  }

  String? surfaceId;
  var seenCreate = false;
  for (var i = 0; i < messages.length; i++) {
    final msg = messages[i];
    if (msg is! Map) {
      throw FormatException('message $i: must be an object');
    }
    if (msg['version'] != '1.0') {
      throw FormatException(
        'message $i: version must be "1.0" (A2UI v1.0), not ${jsonEncode(msg['version'])}',
      );
    }
    if (msg.containsKey('callRendererFunction') ||
        msg.containsKey('deleteSurface') ||
        msg.containsKey('agentFunctionResponse')) {
      throw FormatException(
        'message $i: only createSurface, updateComponents and updateDataModel are allowed',
      );
    }
    final cs = msg['createSurface'];
    if (cs is Map) {
      if (cs.containsKey('theme')) {
        throw FormatException(
          'message $i: createSurface.theme is a v0.9 field and not allowed in A2UI v1.0',
        );
      }
      if (seenCreate) {
        throw FormatException(
          'message $i: only one createSurface message is allowed per view',
        );
      }
      seenCreate = true;
      final sid = cs['surfaceId'];
      if (sid is! String || sid.isEmpty) {
        throw FormatException('message $i: surfaceId must not be empty');
      }
      if (cs['catalogId'] != ai6CatalogId) {
        throw FormatException('message $i: catalogId must be "$ai6CatalogId"');
      }
      surfaceId = sid;
    } else if (msg['updateComponents'] case final Map uc) {
      if (!seenCreate || uc['surfaceId'] != surfaceId) {
        throw FormatException(
          'message $i: surfaceId must match a prior createSurface',
        );
      }
    } else if (msg['updateDataModel'] case final Map udm) {
      if (!seenCreate || udm['surfaceId'] != surfaceId) {
        throw FormatException(
          'message $i: surfaceId must match a prior createSurface',
        );
      }
    }
    _checkCatalogRefs(msg);
  }
  if (!seenCreate || surfaceId == null) {
    throw const FormatException('messages must start with createSurface');
  }

  final AgentToRendererMessagePayload payload;
  try {
    payload = AgentToRendererMessagePayload.fromJson(
      json,
      protocolVersion: A2uiProtocolVersion.v1_0,
    );
  } on A2uiError catch (error) {
    throw FormatException(error.message);
  }

  final processor = MessageProcessor<ComponentImplementation>(
    catalogs: [catalog],
    defaultVersion: A2uiProtocolVersion.v1_0,
    validationConfig: ValidationConfig(maxDepth: _limits.depth),
  );
  try {
    processor.processMessages(payload.messages);
  } catch (_) {
    processor.dispose();
    rethrow;
  }

  final surface = processor.model.getSurface(surfaceId);
  if (surface == null) {
    processor.dispose();
    throw const FormatException('surface was not created');
  }
  if (surface.componentsModel.get('root') == null) {
    processor.dispose();
    throw const FormatException('a view must define a "root" component');
  }

  final String? title;
  final resolver = NodeResolver<ComponentImplementation>(surface);
  try {
    final root = resolver.rootNode.peek();
    if (root == null) {
      throw const FormatException('a view must define a "root" component');
    }
    if (root.type != 'Ai6View') {
      throw FormatException(
        'root component must be "Ai6View", not "${root.type}"',
      );
    }
    if (!live) {
      final state = _ValidationState();
      _validateNodeTree(root, state);
      if (state.blocks == 0 || state.blocks > _limits.blocks) {
        throw FormatException('a view has 1 to ${_limits.blocks} blocks');
      }
      if (state.forms > 1) {
        throw const FormatException('a view has at most one form');
      }
      if (state.layouts > _limits.layouts) {
        throw FormatException(
          'a view has at most ${_limits.layouts} layout components',
        );
      }
    }
    final rawTitle = _unwrapDeep(root.props.peek()['title']);
    title = rawTitle is String ? _short(rawTitle, 'title') : null;
  } catch (_) {
    resolver.dispose();
    processor.dispose();
    rethrow;
  }
  resolver.dispose();

  return AssistantView._(title: title, surface: surface, processor: processor);
}

void _checkCatalogRefs(Object? value) {
  if (value is List) {
    for (final item in value) {
      _checkCatalogRefs(item);
    }
    return;
  }
  if (value is Map) {
    if (value['catalogId'] case final Object cat when cat != ai6CatalogId) {
      throw FormatException(
        'catalogId must be "$ai6CatalogId", not ${jsonEncode(cat)}',
      );
    }
    if (value['@catalogId'] case final Object cat when cat != ai6CatalogId) {
      throw FormatException(
        '@catalogId must be "$ai6CatalogId", not ${jsonEncode(cat)}',
      );
    }
    for (final entry in value.values) {
      _checkCatalogRefs(entry);
    }
  }
}

class _ValidationState {
  int blocks = 0;
  int layouts = 0;
  int forms = 0;
}

void _validateNodeTree(
  ComponentNode<ComponentImplementation> node,
  _ValidationState state,
) {
  final type = node.type;
  if (type != 'Ai6View' && type != 'Column' && type != 'Row') {
    state.blocks++;
  }
  if (type == 'Column' || type == 'Row') {
    state.layouts++;
  }
  if (type == 'Ai6Form') {
    state.forms++;
  }
  final resolved = _unwrapMap(node.props.peek());
  switch (type) {
    case 'Ai6View':
      _optionalShort(resolved, 'title');
    case 'Column' || 'Row':
      break;
    case 'Ai6Text':
      final markdown = resolved['markdown'];
      if (markdown is! String ||
          markdown.trim().isEmpty ||
          utf8.encode(markdown).length > _limits.textBytes) {
        throw FormatException('text is 1 to ${_limits.textBytes} bytes');
      }
      _checkMarkdownLinks(markdown);
    case 'Ai6Table':
      _parseTable(resolved);
    case 'Ai6KeyValues':
      _pairs(resolved['items'], 'a key-value list', _limits.items, min: 1);
    case 'Ai6Chart':
      ChartBlock.fromProps(resolved);
    case 'Ai6Schedule':
      ScheduleBlock.fromProps(resolved);
    case 'Ai6Graph':
      GraphBlock.fromProps(resolved);
    case 'Ai6Svg':
      SvgBlock.fromProps(resolved);
    case 'Ai6Card':
      _CardData.fromProps(resolved);
    case 'Ai6Timeline':
      _parseTimeline(resolved);
    case 'Ai6Diff':
      _parseDiff(resolved);
    case 'Ai6Form':
      _validateFormProps(resolved);
    default:
      throw FormatException('unknown component $type');
  }
  final rawChildren = node.props.peek()['children'];
  if (rawChildren is List) {
    for (final child in rawChildren) {
      if (child is ComponentNode<ComponentImplementation>) {
        if (child.type == 'Ai6View') {
          throw const FormatException('Ai6View may only appear as root');
        }
        _validateNodeTree(child, state);
      }
    }
  }
}

/// Unwraps any [ResolvedBinding] inside dynamic component props cleanly into plain JSON
/// primitives, lists, and maps.
Object? _unwrapDeep(Object? value) {
  final unwrapped = ComponentProps.unwrap(value);
  if (unwrapped is List) {
    return [for (final item in unwrapped) _unwrapDeep(item)];
  }
  if (unwrapped is Map) {
    return {
      for (final entry in unwrapped.entries)
        entry.key.toString(): _unwrapDeep(entry.value),
    };
  }
  return unwrapped;
}

Map<String, Object?> _unwrapMap(Map<String, Object?> raw) => {
  for (final entry in raw.entries) entry.key: _unwrapDeep(entry.value),
};

String _short(Object? value, String what) {
  if (value is! String) throw FormatException('$what must be text');
  if (utf8.encode(value).length > _limits.shortBytes ||
      value.codeUnits.any((c) => (c < 0x20 && c != 0x0A) || c == 0x7F)) {
    throw FormatException(
      '$what is longer than ${_limits.shortBytes} bytes or has control characters',
    );
  }
  return value;
}

String? _optionalShort(Map<String, Object?> map, String key) =>
    map[key] == null ? null : _short(map[key], key);

/// An identifier by the rule Universal Exports holds identities to: 1 to `identifier_bytes`
/// bytes (the limit it sends) without a control character, which is Unicode's `Cc`: the C0
/// and C1 ranges and DEL.
String _identifier(Object? value, String what) {
  if (value is! String ||
      value.isEmpty ||
      utf8.encode(value).length > _limits.identifierBytes ||
      value.codeUnits.any((c) => c < 0x20 || (c >= 0x7F && c <= 0x9F))) {
    throw FormatException('$what is not an identifier');
  }
  return value;
}

Object? _scalar(Object? value, String what) {
  if (value == null || value is bool) return value;
  if (value is num) {
    if (!value.isFinite) throw FormatException('$what must be a finite number');
    return value;
  }
  if (value is String) return _short(value, what);
  throw FormatException('$what must be text, a number, true, false or null');
}

String? _optionalLink(Map<String, Object?> map, String key) {
  final link = _optionalShort(map, key);
  if (link == null) return null;
  if (!link.startsWith('app:/')) {
    throw const FormatException(
      'a link must point into the app (app:/...); outside links are not shown',
    );
  }
  try {
    OoRoute.parseUri(link);
  } on FormatException catch (error) {
    throw FormatException('a link is not an app route: ${error.message}');
  }
  return link;
}

void _checkMarkdownLinks(String markdown) {
  var rest = markdown;
  while (true) {
    final at = rest.indexOf('](');
    if (at < 0) return;
    final target = rest.substring(at + 2);
    if (!target.startsWith('app:/')) {
      throw const FormatException(
        'a link must point into the app (app:/...); outside links are not shown',
      );
    }
    final close = target.indexOf(')');
    final uri = close < 0 ? target : target.substring(0, close);
    try {
      OoRoute.parseUri(uri);
    } on FormatException catch (error) {
      throw FormatException('a link is not an app route: ${error.message}');
    }
    rest = target;
  }
}

(List<String>, List<List<Object?>>) _parseTable(Map<String, Object?> map) {
  final rawCols = map['columns'];
  if (rawCols is! List || rawCols.isEmpty || rawCols.length > _limits.columns) {
    throw FormatException('a table has 1 to ${_limits.columns} columns');
  }
  final cols = [for (final c in rawCols) _short(c, 'a column')];
  final rawRows = map['rows'];
  if (rawRows is! List || rawRows.length > _limits.rows) {
    throw FormatException('a table has at most ${_limits.rows} rows');
  }
  final rows = <List<Object?>>[];
  for (final row in rawRows) {
    if (row is! List) throw const FormatException('a row must be a list');
    if (row.length != cols.length) {
      throw const FormatException('every row has one cell per column');
    }
    rows.add([for (final cell in row) _scalar(cell, 'a cell')]);
  }
  return (cols, rows);
}

List<(String, Object?)> _pairs(
  Object? raw,
  String what,
  int max, {
  int min = 0,
}) {
  if (raw is! List || raw.length < min || raw.length > max) {
    throw FormatException('$what has $min to $max items');
  }
  final out = <(String, Object?)>[];
  for (final item in raw) {
    if (item is! Map) throw const FormatException('a pair must be an object');
    out.add((_short(item['key'], 'a key'), _scalar(item['value'], 'a value')));
  }
  return out;
}

@immutable
class ChartSeries {
  const ChartSeries({required this.name, required this.points});

  final String name;
  final List<(Object?, double)> points;
}

class ChartBlock {
  const ChartBlock({
    required this.chart,
    required this.stacked,
    required this.title,
    required this.xLabel,
    required this.yLabel,
    required this.series,
  });

  final String chart;
  final bool stacked;
  final String? title;
  final String? xLabel;
  final String? yLabel;
  final List<ChartSeries> series;

  factory ChartBlock.fromProps(Map<String, Object?> map) {
    final chart = map['chart'];
    if (chart != 'bar' && chart != 'line' && chart != 'pie') {
      throw const FormatException('chart is bar, line or pie');
    }
    final stacked = map['stacked'] ?? false;
    if (stacked is! bool) {
      throw const FormatException('stacked must be true or false');
    }
    if (stacked && chart != 'bar') {
      throw const FormatException('only a bar chart is stacked');
    }
    final seriesList = map['series'];
    if (seriesList is! List ||
        seriesList.isEmpty ||
        seriesList.length > _limits.series) {
      throw FormatException('a chart has 1 to ${_limits.series} series');
    }
    final parsed = <ChartSeries>[];
    for (final s in seriesList) {
      if (s is! Map) throw const FormatException('a series must be an object');
      final name = _short(s['name'], 'a series name');
      final pointsList = s['points'];
      if (pointsList is! List ||
          pointsList.isEmpty ||
          pointsList.length > _limits.points) {
        throw FormatException('a series has 1 to ${_limits.points} points');
      }
      final seen = <String>{};
      final points = <(Object?, double)>[];
      for (final p in pointsList) {
        if (p is! Map) throw const FormatException('a point must be an object');
        final x = _scalar(p['x'], 'x');
        final y = p['y'];
        if (y is! num || !y.isFinite) {
          throw const FormatException('y must be a finite number');
        }
        final yd = y.toDouble();
        if (chart != 'line' && !seen.add(jsonEncode(x))) {
          throw FormatException('a series names each x once, not $x twice');
        }
        if (stacked && yd < 0) {
          throw const FormatException("a stacked bar's values are 0 or more");
        }
        points.add((x, yd));
      }
      parsed.add(ChartSeries(name: name, points: points));
    }
    if (chart == 'pie') {
      if (parsed.length != 1) {
        throw const FormatException('a pie has one series');
      }
      final slices = parsed.first.points;
      if (slices.length > _limits.pieSlices) {
        throw FormatException('a pie has at most ${_limits.pieSlices} slices');
      }
      if (slices.any((p) => p.$2 < 0)) {
        throw const FormatException("a pie's values are 0 or more");
      }
      if (slices.every((p) => p.$2 == 0)) {
        throw const FormatException('a pie has a value above 0');
      }
    }
    return ChartBlock(
      chart: chart as String,
      stacked: stacked,
      title: _optionalShort(map, 'title'),
      xLabel: _optionalShort(map, 'x_label'),
      yLabel: _optionalShort(map, 'y_label'),
      series: parsed,
    );
  }
}

final _rfc3339Pattern = RegExp(
  r'^(\d{4})-(\d{2})-(\d{2})[Tt](\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(?:[Zz]|([+-])(\d{2}):(\d{2}))$',
);

/// Exact RFC 3339 timestamp parser (refuses Feb 29 on non-leap years and space separators).
DateTime? parseRfc3339(String text) {
  final m = _rfc3339Pattern.firstMatch(text);
  if (m == null) return null;
  final year = int.parse(m.group(1)!);
  final month = int.parse(m.group(2)!);
  final day = int.parse(m.group(3)!);
  final hour = int.parse(m.group(4)!);
  final minute = int.parse(m.group(5)!);
  final second = int.parse(m.group(6)!);
  if (month < 1 || month > 12 || hour > 23 || minute > 59 || second > 59) {
    return null;
  }
  const monthDays = [0, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  var maxDay = monthDays[month];
  if (month == 2 && (year % 4 == 0 && (year % 100 != 0 || year % 400 == 0))) {
    maxDay = 29;
  }
  if (day < 1 || day > maxDay) return null;
  var fractionUs = 0;
  final frac = m.group(7);
  if (frac != null) {
    final padded = frac.padRight(6, '0').substring(0, 6);
    fractionUs = int.parse(padded);
  }
  var offset = Duration.zero;
  if (m.group(8) != null) {
    final oh = int.parse(m.group(9)!);
    final om = int.parse(m.group(10)!);
    if (oh > 23 || om > 59) return null;
    final dur = Duration(hours: oh, minutes: om);
    offset = m.group(8) == '+' ? dur : -dur;
  }
  return DateTime.utc(
    year,
    month,
    day,
    hour,
    minute,
    second,
    0,
    fractionUs,
  ).subtract(offset);
}

sealed class ScheduleTime {
  const ScheduleTime();
  double get value;
}

class ScheduleDate extends ScheduleTime {
  const ScheduleDate(this.at);
  final DateTime at;
  @override
  double get value => at.microsecondsSinceEpoch / 1e6;
}

class ScheduleNumber extends ScheduleTime {
  const ScheduleNumber(this.number);
  final double number;
  @override
  double get value => number;
}

ScheduleTime _scheduleTime(Object? value) => switch (value) {
  final String text => switch (parseRfc3339(text)) {
    final DateTime at => ScheduleDate(at),
    null => throw FormatException(
      '${jsonEncode(text)} is not an RFC 3339 time',
    ),
  },
  final num number when number.isFinite => ScheduleNumber(number.toDouble()),
  num() => throw const FormatException('a time is a finite number'),
  _ => throw const FormatException(
    'start and end are RFC 3339 times or numbers',
  ),
};

@immutable
class ScheduleRow {
  const ScheduleRow({
    required this.label,
    required this.start,
    required this.end,
    required this.state,
    required this.link,
  });

  final String label;
  final ScheduleTime start;
  final ScheduleTime end;
  final String? state;
  final String? link;
}

class ScheduleBlock {
  const ScheduleBlock({required this.title, required this.rows});

  final String? title;
  final List<ScheduleRow> rows;

  bool get dates => rows.first.start is ScheduleDate;

  factory ScheduleBlock.fromProps(Map<String, Object?> map) {
    final rows = map['rows'];
    if (rows is! List || rows.isEmpty || rows.length > _limits.scheduleRows) {
      throw FormatException('a schedule has 1 to ${_limits.scheduleRows} rows');
    }
    bool? isDates;
    final parsed = <ScheduleRow>[];
    for (final item in rows) {
      if (item is! Map) throw const FormatException('a row must be an object');
      final r = item.cast<String, Object?>();
      final label = _short(r['label'], 'a label');
      final state = _optionalShort(r, 'state');
      final link = _optionalLink(r, 'link');
      final start = _scheduleTime(r['start']);
      final end = _scheduleTime(r['end']);
      final rowIsDate = start is ScheduleDate;
      if ((end is ScheduleDate) != rowIsDate ||
          (isDates ??= rowIsDate) != rowIsDate) {
        throw const FormatException(
          "a schedule's times are all RFC 3339 times or all numbers",
        );
      }
      if (start.value >= end.value) {
        throw FormatException(
          'every row starts before it ends (${jsonEncode(label)})',
        );
      }
      parsed.add(
        ScheduleRow(
          label: label,
          start: start,
          end: end,
          state: state,
          link: link,
        ),
      );
    }
    return ScheduleBlock(title: _optionalShort(map, 'title'), rows: parsed);
  }
}

const graphNodeKinds = {
  'operation',
  'station',
  'theater',
  'mission',
  'run',
  'agent',
  'other',
};

@immutable
class GraphNode {
  const GraphNode({
    required this.id,
    required this.label,
    required this.kind,
    required this.state,
    required this.link,
  });

  final String id;
  final String label;
  final String kind;
  final String? state;
  final String? link;
}

@immutable
class GraphEdge {
  const GraphEdge({required this.from, required this.to, required this.label});

  final String from;
  final String to;
  final String? label;
}

class GraphBlock {
  const GraphBlock({
    required this.title,
    required this.nodes,
    required this.edges,
    required this.layout,
  });

  final String? title;
  final List<GraphNode> nodes;
  final List<GraphEdge> edges;
  final String layout;

  factory GraphBlock.fromProps(Map<String, Object?> map) {
    final layout = map['layout'] ?? 'layered';
    if (layout != 'layered' && layout != 'tree') {
      throw const FormatException('layout is layered or tree');
    }
    final rawNodes = map['nodes'];
    if (rawNodes is! List ||
        rawNodes.isEmpty ||
        rawNodes.length > _limits.graphNodes) {
      throw FormatException('a graph has 1 to ${_limits.graphNodes} nodes');
    }
    final rawEdges = map['edges'] ?? const <Object?>[];
    if (rawEdges is! List || rawEdges.length > _limits.graphEdges) {
      throw FormatException('a graph has at most ${_limits.graphEdges} edges');
    }
    final ids = <String>{};
    final nodes = <GraphNode>[];
    for (final item in rawNodes) {
      if (item is! Map) throw const FormatException('a node must be an object');
      final n = item.cast<String, Object?>();
      final id = _identifier(n['id'], 'a node id');
      if (!ids.add(id)) {
        throw FormatException('the node id ${jsonEncode(id)} is used twice');
      }
      final kind = n['kind'] ?? 'other';
      if (!graphNodeKinds.contains(kind)) {
        throw const FormatException(
          "a node's kind is operation, station, theater, mission, run, agent or other",
        );
      }
      nodes.add(
        GraphNode(
          id: id,
          label: _short(n['label'], 'a node label'),
          kind: kind as String,
          state: _optionalShort(n, 'state'),
          link: _optionalLink(n, 'link'),
        ),
      );
    }
    final parents = <String, String>{};
    final edges = <GraphEdge>[];
    for (final item in rawEdges) {
      if (item is! Map) {
        throw const FormatException('an edge must be an object');
      }
      final e = item.cast<String, Object?>();
      final from = _identifier(e['from'], 'from');
      final to = _identifier(e['to'], 'to');
      if (!ids.contains(from)) {
        throw FormatException(
          'an edge names an unknown node ${jsonEncode(from)}',
        );
      }
      if (!ids.contains(to)) {
        throw FormatException(
          'an edge names an unknown node ${jsonEncode(to)}',
        );
      }
      if (from == to) {
        throw FormatException(
          'an edge joins two nodes, not ${jsonEncode(from)} to itself',
        );
      }
      if (layout == 'tree' && parents.containsKey(to)) {
        throw FormatException(
          'in a tree each node has at most one parent; ${jsonEncode(to)} has two',
        );
      }
      if (layout == 'tree') parents[to] = from;
      edges.add(
        GraphEdge(from: from, to: to, label: _optionalShort(e, 'label')),
      );
    }
    if (layout == 'tree') {
      for (final start in ids) {
        var at = start;
        for (var i = 0; i < nodes.length; i++) {
          final parent = parents[at];
          if (parent == null) break;
          at = parent;
        }
        if (parents.containsKey(at)) {
          throw const FormatException('a tree has no cycle');
        }
      }
      final roots = ids.where((id) => !parents.containsKey(id)).length;
      if (roots != 1) {
        throw FormatException('a tree has one root, not $roots');
      }
    }
    return GraphBlock(
      title: _optionalShort(map, 'title'),
      nodes: nodes,
      edges: edges,
      layout: layout as String,
    );
  }
}

class SvgBlock {
  const SvgBlock({required this.title, required this.svg});

  final String title;
  final String svg;

  factory SvgBlock.fromProps(Map<String, Object?> map) {
    final title = _short(map['title'], 'title');
    if (title.trim().isEmpty) throw const FormatException('an SVG has a title');
    final svg = map['svg'];
    if (svg is! String || utf8.encode(svg).length > _limits.svgBytes) {
      throw FormatException('an SVG is at most ${_limits.svgBytes} bytes');
    }
    final body = svg
        .trimLeft()
        .replaceFirst(RegExp(r'^<\?xml[^>]*\?>'), '')
        .trimLeft();
    if (!RegExp(r'^<svg[\s/>]').hasMatch(body)) {
      throw const FormatException('the root element of an SVG is <svg>');
    }
    return SvgBlock(title: title, svg: svg);
  }
}

class _CardData {
  const _CardData({
    required this.card,
    required this.entityId,
    required this.operationId,
    required this.state,
    required this.fields,
  });

  final String card;
  final String entityId;
  final String? operationId;
  final String? state;
  final List<(String, Object?)> fields;

  String get link => _cardRoute(card, entityId, operationId).toUri();

  factory _CardData.fromProps(Map<String, Object?> map) {
    final card = map['card'];
    if (card != 'mission' && card != 'station' && card != 'theater') {
      throw const FormatException('card is mission, station or theater');
    }
    final operationId = map['operation_id'] == null
        ? null
        : _identifier(map['operation_id'], 'operation_id');
    if (card == 'mission' && operationId == null) {
      throw const FormatException('a Mission card names its operation_id');
    }
    final entityId = _identifier(map['entityId'], 'entityId');
    _cardRoute(card as String, entityId, operationId);
    return _CardData(
      card: card,
      entityId: entityId,
      operationId: operationId,
      state: _optionalShort(map, 'state'),
      fields: map['fields'] == null
          ? const []
          : _pairs(map['fields'], 'a card', _limits.fields),
    );
  }
}

OoRoute _cardRoute(String card, String id, String? operationId) =>
    switch (card) {
      'mission' => const OoRoute(
        OoPage.missions,
      ).withField('operation_id', operationId).withField('mission_id', id),
      'station' => const OoRoute(OoPage.stations).withField('station_id', id),
      _ => const OoRoute(OoPage.stations).withField('tab', 'theaters'),
    };

List<(double, String, String?)> _parseTimeline(Map<String, Object?> map) {
  final items = map['items'];
  if (items is! List || items.isEmpty || items.length > _limits.items) {
    throw FormatException('a timeline has 1 to ${_limits.items} items');
  }
  return [
    for (final item in items)
      () {
        if (item is! Map) {
          throw const FormatException('an item must be an object');
        }
        final m = item.cast<String, Object?>();
        final at = m['at'];
        if (at is! num || !at.isFinite || at < 0) {
          throw const FormatException('at is Unix seconds');
        }
        return (
          at.toDouble(),
          _short(m['label'], 'a label'),
          _optionalShort(m, 'detail'),
        );
      }(),
  ];
}

({String? title, String before, String after}) _parseDiff(
  Map<String, Object?> map,
) {
  final before = map['before'];
  final after = map['after'];
  if (before is! String ||
      after is! String ||
      utf8.encode(before).length > _limits.diffBytes ||
      utf8.encode(after).length > _limits.diffBytes) {
    throw FormatException(
      'each side of a diff is text of at most ${_limits.diffBytes} bytes',
    );
  }
  return (title: _optionalShort(map, 'title'), before: before, after: after);
}

void _validateFormProps(Map<String, Object?> map) {
  final tool = map['tool'];
  if (tool is! String || !tool.startsWith('propose_')) {
    throw FormatException(
      'a form drafts one of the propose_* tools, not ${jsonEncode(tool)}',
    );
  }
  final title = _short(map['title'], 'title');
  if (title.trim().isEmpty) throw const FormatException('a form has a title');
  final fixed =
      (map['fixed'] as Map?)?.cast<String, Object?>() ??
      const <String, Object?>{};
  final schema = (map['schema'] as Map?)?.cast<String, Object?>();
  final props = schema?['properties'];
  if (schema == null ||
      props is! Map ||
      props.isEmpty ||
      props.length > _limits.fields) {
    throw FormatException('a form has 1 to ${_limits.fields} fields');
  }
  for (final key in props.keys) {
    final name = _identifier(key, 'a field name');
    if (fixed.containsKey(name)) {
      throw FormatException('$name is both fixed and a field');
    }
  }
  final form = (map['form'] as Map?)?.cast<String, Object?>();
  final initial = (map['value'] as Map?)?.cast<String, Object?>();
  OoFormModel? probe;
  try {
    probe = ooFormModel(schema: schema, form: form, value: initial ?? const {});
  } catch (error) {
    throw FormatException('invalid guatiao-intake form schema: $error');
  } finally {
    probe?.dispose();
  }
}

/// What a value shows as in a cell, a key-value list or a card.
String showValue(Object? value) => switch (value) {
  null => '—',
  bool() => value ? 'yes' : 'no',
  num() => value.toString(),
  _ => revealInvisible(value.toString()),
};

/// Renders an A2UI v1.0 view (`dev.coqui.ai6/views/1.0`) through `a2ui_flutter`'s [A2uiSurface]
/// and AI6's custom [CatalogImplementation] under `material_ui`, or [RefusedView] on rejection.
class AssistantViewCard extends StatefulWidget {
  const AssistantViewCard({
    required this.json,
    this.marked = false,
    this.limits = const ViewLimits(),
    this.onOpen,
    this.onSubmit,
    this.onCompiled,
    this.live = false,
    super.key,
  });

  final Object? json;
  final bool marked;
  final ViewLimits limits;
  final void Function(String link)? onOpen;
  final void Function(Map<String, Object?> values)? onSubmit;

  /// Told the view each time it is compiled, and `null` when there is none (it was refused, or
  /// the card is gone), so a live report can write feed data into its data model.
  final void Function(AssistantView? view)? onCompiled;

  /// Whether this is a live report's surface, whose data arrives after it is compiled: a
  /// component that cannot draw what it is given says so and the rest still draw.
  final bool live;

  @override
  State<AssistantViewCard> createState() => _AssistantViewCardState();
}

class _AssistantViewCardState extends State<AssistantViewCard> {
  AssistantView? _compiled;
  String? _error;

  @override
  void initState() {
    super.initState();
    _rebuild();
  }

  @override
  void didUpdateWidget(AssistantViewCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.json, widget.json) ||
        oldWidget.limits != widget.limits ||
        oldWidget.marked != widget.marked) {
      _rebuild();
    }
  }

  @override
  void dispose() {
    widget.onCompiled?.call(null);
    _compiled?.dispose();
    super.dispose();
  }

  void _rebuild() {
    _compiled?.dispose();
    _compiled = null;
    _error = null;
    try {
      _compiled = AssistantView.compile(
        widget.json,
        limits: widget.limits,
        catalog: _buildCatalog(),
        live: widget.live,
      );
    } on FormatException catch (error) {
      _error = error.message;
    } on A2uiError catch (error) {
      _error = error.message;
    }
    widget.onCompiled?.call(_compiled);
  }

  CatalogImplementation _buildCatalog() =>
      ai6Catalog(widget.live ? _drawWhatItCan(_builders()) : _builders());

  Map<String, ComponentWidgetBuilder> _builders() => {
    'Ai6View': (context, _, props, buildChild) {
      final theme = Theme.of(context);
      final title = props.string('title');
      final children = props.children('children');
      return Card(
        margin: EdgeInsets.zero,
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.only(bottom: 8),
                child: Row(
                  spacing: 8,
                  children: [
                    const EntryKindIcon(EntryKind.view),
                    Expanded(
                      child: title == null
                          ? Text(
                              EntryKind.view.label,
                              style: theme.textTheme.bodySmall,
                            )
                          : Text(
                              revealInvisible(title),
                              style: theme.textTheme.titleMedium,
                            ),
                    ),
                  ],
                ),
              ),
              if (widget.marked)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: Text(
                    'Built after she read what an exposed Run wrote: its text '
                    'is unverified.',
                    key: const ValueKey('view-marked'),
                    style: theme.textTheme.bodySmall,
                  ),
                ),
              for (final child in children)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: KeyedSubtree(
                    key: NodeKey(child.instanceId),
                    child: buildChild(child),
                  ),
                ),
            ],
          ),
        ),
      );
    },
    'Column': (_, _, props, buildChild) {
      final children = props.children('children');
      return Column(
        mainAxisAlignment: _mainAxisAlignment(props.string('justify')),
        crossAxisAlignment: _crossAxisAlignment(props.string('align')),
        children: [
          for (final child in children)
            KeyedSubtree(
              key: NodeKey(child.instanceId),
              child: buildChild(child),
            ),
        ],
      );
    },
    'Row': (_, _, props, buildChild) {
      final children = props.children('children');
      return Row(
        spacing: 8,
        mainAxisAlignment: _mainAxisAlignment(props.string('justify')),
        crossAxisAlignment: _crossAxisAlignment(props.string('align')),
        children: [
          for (final child in children)
            Expanded(
              child: KeyedSubtree(
                key: NodeKey(child.instanceId),
                child: buildChild(child),
              ),
            ),
        ],
      );
    },
    'Ai6Text': (_, _, props, _) => OoMarkdown(
      props.string('markdown') ?? '',
      onOpen: widget.onOpen,
      webLinks: false,
      selectable: false,
    ),
    'Ai6Table': (_, _, props, _) {
      final (cols, rows) = _tableFromProps(props);
      return AssistantTable(cols, rows);
    },
    'Ai6KeyValues': (_, _, props, _) => _PairsView(_pairsFromProps(props)),
    'Ai6Chart': (_, _, props, _) =>
        ChartView(_withLimits(() => ChartBlock.fromProps(_rawProps(props)))),
    'Ai6Schedule': (_, _, props, _) => ScheduleView(
      _withLimits(() => ScheduleBlock.fromProps(_rawProps(props))),
      onOpen: widget.onOpen,
    ),
    'Ai6Graph': (_, _, props, _) => GraphBlockView(
      _withLimits(() => GraphBlock.fromProps(_rawProps(props))),
      onOpen: widget.onOpen,
    ),
    'Ai6Svg': (_, _, props, _) =>
        SvgView(_withLimits(() => SvgBlock.fromProps(_rawProps(props)))),
    'Ai6Card': (_, _, props, _) => _CardView(
      _withLimits(() => _CardData.fromProps(_rawProps(props))),
      onOpen: widget.onOpen,
    ),
    'Ai6Timeline': (_, _, props, _) =>
        _TimelineView(_withLimits(() => _parseTimeline(_rawProps(props)))),
    'Ai6Diff': (_, _, props, _) =>
        _DiffView(_withLimits(() => _parseDiff(_rawProps(props)))),
    'Ai6Form': (_, _, props, _) {
      final raw = _rawProps(props);
      return _FormView(
        title: (raw['title'] as String?) ?? '',
        fixed: (raw['fixed'] as Map?)?.cast<String, Object?>() ?? const {},
        schema: (raw['schema'] as Map).cast<String, Object?>(),
        form: (raw['form'] as Map?)?.cast<String, Object?>(),
        value: (raw['value'] as Map?)?.cast<String, Object?>(),
        onSubmit: widget.onSubmit,
      );
    },
  };

  T _withLimits<T>(T Function() fn) {
    final outer = _limits;
    _limits = widget.limits;
    try {
      return fn();
    } finally {
      _limits = outer;
    }
  }

  Map<String, Object?> _rawProps(ComponentProps props) =>
      _unwrapMap(props as Map<String, Object?>);

  (List<String>, List<List<Object?>>) _tableFromProps(ComponentProps props) =>
      _withLimits(() => _parseTable(_rawProps(props)));

  List<(String, Object?)> _pairsFromProps(ComponentProps props) => _withLimits(
    () => _pairs(
      _unwrapDeep(props['items']),
      'a key-value list',
      widget.limits.items,
      min: 1,
    ),
  );

  @override
  Widget build(BuildContext context) {
    if (_error != null) return RefusedView(reason: _error!);
    final surface = _compiled?.surface;
    if (surface == null) {
      return const RefusedView(reason: 'view surface missing');
    }
    return A2uiSurface(surface: surface);
  }
}

/// [builders] that draw a notice where a component cannot draw the data bound to it, in place
/// of an error: a live report's feeds answer after its surface is built, and with what they
/// answer.
Map<String, ComponentWidgetBuilder> _drawWhatItCan(
  Map<String, ComponentWidgetBuilder> builders,
) => {
  for (final entry in builders.entries)
    entry.key: (context, node, props, buildChild) {
      try {
        return entry.value(context, node, props, buildChild);
      } on Object catch (error) {
        final reason = error is FormatException ? ': ${error.message}' : '';
        return Text(
          'Nothing to draw here yet$reason',
          key: ValueKey('live-undrawn-${node.componentId}'),
          style: Theme.of(context).textTheme.bodySmall,
        );
      }
    },
};

MainAxisAlignment _mainAxisAlignment(String? justify) => switch (justify) {
  'center' => MainAxisAlignment.center,
  'end' => MainAxisAlignment.end,
  'spaceBetween' => MainAxisAlignment.spaceBetween,
  'spaceAround' => MainAxisAlignment.spaceAround,
  'spaceEvenly' => MainAxisAlignment.spaceEvenly,
  _ => MainAxisAlignment.start,
};

CrossAxisAlignment _crossAxisAlignment(String? align) => switch (align) {
  'center' => CrossAxisAlignment.center,
  'end' => CrossAxisAlignment.end,
  'stretch' => CrossAxisAlignment.stretch,
  _ => CrossAxisAlignment.start,
};

/// A view the app would not render, with why.
class RefusedView extends StatelessWidget {
  const RefusedView({required this.reason, super.key});

  final String reason;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Card(
      margin: EdgeInsets.zero,
      color: colors.errorContainer,
      child: ListTile(
        leading: Icon(Icons.block, color: colors.onErrorContainer),
        title: const Text('View refused'),
        subtitle: Text(revealInvisible(reason)),
      ),
    );
  }
}

/// A table of plain values: a table block, or a chart, schedule or graph shown as one.
class AssistantTable extends StatelessWidget {
  const AssistantTable(this.columns, this.rows, {super.key});

  final List<String> columns;
  final List<List<Object?>> rows;

  @override
  Widget build(BuildContext context) => SingleChildScrollView(
    scrollDirection: Axis.horizontal,
    child: DataTable(
      columns: [
        for (final column in columns)
          DataColumn(label: Text(revealInvisible(column))),
      ],
      rows: [
        for (final row in rows)
          DataRow(
            cells: [for (final cell in row) DataCell(Text(showValue(cell)))],
          ),
      ],
    ),
  );
}

class _PairsView extends StatelessWidget {
  const _PairsView(this.items);

  final List<(String, Object?)> items;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      for (final (key, value) in items)
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 2),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: 160,
                child: Text(
                  revealInvisible(key),
                  style: const TextStyle(fontWeight: FontWeight.w600),
                ),
              ),
              Expanded(child: Text(showValue(value))),
            ],
          ),
        ),
    ],
  );
}

class _CardView extends StatelessWidget {
  const _CardView(this.card, {this.onOpen});

  final _CardData card;
  final void Function(String link)? onOpen;

  @override
  Widget build(BuildContext context) {
    final icon = switch (card.card) {
      'mission' => Icons.assignment_outlined,
      'station' => Icons.hub_outlined,
      _ => Icons.dns_outlined,
    };
    final name = switch (card.card) {
      'mission' =>
        'Mission ${card.entityId} · Operation ${OperationNames.of(card.operationId ?? '')}',
      'station' => 'Station ${card.entityId}',
      _ => 'Theater ${card.entityId}',
    };
    return Card(
      margin: EdgeInsets.zero,
      child: ListTile(
        leading: Icon(icon),
        title: Text(revealInvisible(name)),
        subtitle: Text(
          [
            if (card.state != null) revealInvisible(card.state!),
            for (final (key, value) in card.fields)
              '${revealInvisible(key)}: ${showValue(value)}',
          ].join(' · '),
        ),
        trailing: const Icon(Icons.open_in_new),
        onTap: onOpen == null ? null : () => onOpen!(card.link),
      ),
    );
  }
}

class _TimelineView extends StatelessWidget {
  const _TimelineView(this.items);

  final List<(double, String, String?)> items;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      for (final (at, label, detail) in items)
        ListTile(
          dense: true,
          leading: const Icon(Icons.circle, size: 10),
          title: Text(revealInvisible(label)),
          subtitle: Text(
            [
              DateTime.fromMillisecondsSinceEpoch(
                (at * 1000).round(),
                isUtc: true,
              ).toIso8601String().replaceFirst(RegExp(r'\.\d+Z$'), 'Z'),
              if (detail != null) revealInvisible(detail),
            ].join(' · '),
          ),
        ),
    ],
  );
}

/// The lines of a diff: `' '` kept, `'-'` removed, `'+'` added, by the longest common
/// subsequence of lines (at most 400 a side; past that every line shows as changed).
List<(String, String)> diffLines(String before, String after) {
  final a = before.split('\n');
  final b = after.split('\n');
  if (a.length > 400 || b.length > 400) {
    return [
      for (final line in a) ('-', line),
      for (final line in b) ('+', line),
    ];
  }
  final lengths = List.generate(
    a.length + 1,
    (_) => List.filled(b.length + 1, 0),
  );
  for (var i = a.length - 1; i >= 0; i--) {
    for (var j = b.length - 1; j >= 0; j--) {
      lengths[i][j] = a[i] == b[j]
          ? lengths[i + 1][j + 1] + 1
          : math.max(lengths[i + 1][j], lengths[i][j + 1]);
    }
  }
  final lines = <(String, String)>[];
  var i = 0;
  var j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] == b[j]) {
      lines.add((' ', a[i]));
      i++;
      j++;
    } else if (lengths[i + 1][j] >= lengths[i][j + 1]) {
      lines.add(('-', a[i++]));
    } else {
      lines.add(('+', b[j++]));
    }
  }
  while (i < a.length) {
    lines.add(('-', a[i++]));
  }
  while (j < b.length) {
    lines.add(('+', b[j++]));
  }
  return lines;
}

class _DiffView extends StatelessWidget {
  const _DiffView(this.diff);

  final ({String? title, String before, String after}) diff;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (diff.title != null)
          Text(revealInvisible(diff.title!), style: theme.textTheme.titleSmall),
        for (final (mark, line) in diffLines(diff.before, diff.after))
          Container(
            color: switch (mark) {
              '-' => theme.colorScheme.errorContainer,
              '+' => theme.colorScheme.tertiaryContainer,
              _ => null,
            },
            child: Text(
              '$mark ${revealInvisible(line)}',
              style: const TextStyle(fontFamily: 'monospace'),
            ),
          ),
      ],
    );
  }
}

class _FormView extends StatefulWidget {
  const _FormView({
    required this.title,
    required this.fixed,
    required this.schema,
    required this.form,
    required this.value,
    this.onSubmit,
  });

  final String title;
  final Map<String, Object?> fixed;
  final Map<String, Object?> schema;
  final Map<String, Object?>? form;
  final Map<String, Object?>? value;
  final void Function(Map<String, Object?> values)? onSubmit;

  @override
  State<_FormView> createState() => _FormViewState();
}

class _FormViewState extends State<_FormView> {
  late OoFormModel _model;
  Map<String, String> _problems = const {};

  @override
  void initState() {
    super.initState();
    _model = ooFormModel(
      schema: widget.schema,
      form: widget.form,
      value: widget.value ?? const {},
    );
  }

  @override
  void didUpdateWidget(_FormView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.schema != widget.schema ||
        oldWidget.form != widget.form ||
        oldWidget.value != widget.value) {
      _model.dispose();
      _model = ooFormModel(
        schema: widget.schema,
        form: widget.form,
        value: widget.value ?? const {},
      );
      _problems = const {};
    }
  }

  @override
  void dispose() {
    _model.dispose();
    super.dispose();
  }

  void _submit() {
    final issues = <String, String>{};
    final raw = _model.value(issues: issues);
    if (issues.isNotEmpty) {
      setState(() => _problems = issues);
      return;
    }
    setState(() => _problems = const {});
    final submitted = <String, Object?>{
      for (final entry in raw.entries) entry.key.toString(): entry.value,
    };
    widget.onSubmit?.call(submitted);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 8,
      children: [
        Text(revealInvisible(widget.title), style: theme.textTheme.titleSmall),
        for (final entry in widget.fixed.entries)
          Text(
            '${revealInvisible(entry.key)}: ${showValue(entry.value is String || entry.value is num || entry.value is bool || entry.value == null ? entry.value : jsonEncode(entry.value))}',
          ),
        OoFormView(key: ObjectKey(_model), model: _model, problems: _problems),
        if (_problems.isNotEmpty)
          Text(
            _problems.values.first,
            style: TextStyle(color: theme.colorScheme.error),
          ),
        Align(
          alignment: Alignment.centerRight,
          child: FilledButton.tonal(
            onPressed: widget.onSubmit == null ? null : _submit,
            child: const Text('Draft a proposal'),
          ),
        ),
      ],
    );
  }
}
