import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' show A2uiError;
import 'package:material_ui/material_ui.dart';

import '../held/held_briefs_page.dart' show revealInvisible;
import '../routes/oo_route.dart';
import '../shell/oo_link.dart';
import '../theme/oo_tokens.dart';
import 'assistant_view.dart';

/// The info string that marks a fenced block as an A2UI surface.
const surfaceFenceInfo = 'a2ui';

/// A piece of a record's text: its words, or the body of a surface fence.
sealed class TextPiece {
  const TextPiece();
}

/// Words that are drawn as the record's text.
class Words extends TextPiece {
  const Words(this.text);

  final String text;
}

/// The body of a fenced block that carries an A2UI surface: what `show` takes.
class SurfaceFence extends TextPiece {
  const SurfaceFence(this.body);

  final String body;
}

/// The run of one fence character that starts [line] after up to three spaces, with the rest of
/// the line; null when [line] does not start a fence.
(String, int, String)? _fenceStart(String line) {
  var indent = 0;
  while (indent < line.length && line[indent] == ' ') {
    indent++;
  }
  if (indent > 3 || indent >= line.length) return null;
  final mark = line[indent];
  if (mark != '`' && mark != '~') return null;
  var length = 0;
  while (indent + length < line.length && line[indent + length] == mark) {
    length++;
  }
  if (length < 3) return null;
  return (mark, length, line.substring(indent + length));
}

/// [text] cut at its surface fences: a fenced block whose info string is `a2ui`. A fence nested
/// in another, one never closed and one indented as a code block stay words, so the pieces read
/// as the text does and the same fences are found as the gateway finds when it checks a filing
/// (`test/fixtures/surface_fences.json` holds the cases both read).
List<TextPiece> splitSurfaces(String text) {
  final pieces = <TextPiece>[];
  final words = <String>[];
  void flush() {
    if (words.isEmpty) return;
    pieces.add(Words(words.join('\n')));
    words.clear();
  }

  String? mark;
  var length = 0;
  var surface = false;
  final held = <String>[];
  final body = <String>[];
  for (final raw in text.split('\n')) {
    final line = raw.endsWith('\r') ? raw.substring(0, raw.length - 1) : raw;
    if (mark == null) {
      final start = _fenceStart(line);
      if (start != null && (start.$1 == '~' || !start.$3.contains('`'))) {
        mark = start.$1;
        length = start.$2;
        surface = mark == '`' && start.$3.trim() == surfaceFenceInfo;
        held
          ..clear()
          ..add(line);
        body.clear();
      } else {
        words.add(line);
      }
      continue;
    }
    final end = _fenceStart(line);
    final closes =
        end != null &&
        end.$1 == mark &&
        end.$2 >= length &&
        end.$3.trim().isEmpty;
    held.add(line);
    if (!closes) {
      body.add(line);
      continue;
    }
    if (surface) {
      flush();
      pieces.add(SurfaceFence(body.join('\n')));
    } else {
      words.addAll(held);
    }
    mark = null;
  }
  // A fence never closed is words, its opening line and all.
  if (mark != null) words.addAll(held);
  flush();
  // `split` yields one last empty line for a text that ends in a newline: no words of their own.
  if (pieces.isNotEmpty &&
      pieces.last is Words &&
      (pieces.last as Words).text.trim().isEmpty) {
    pieces.removeLast();
  }
  return pieces;
}

/// The bodies of the surface fences in [text], in order.
List<String> surfaceBodies(String text) => [
  for (final piece in splitSurfaces(text))
    if (piece is SurfaceFence) piece.body,
];

/// A record's text with the A2UI surfaces it carries drawn where they are written: the words
/// through [words], each surface as `AssistantViewCard` does after checking it against
/// `dev.coqui.ai6/views/1.0` here, as the gateway did when it took a person's filing. The text
/// is the record and is never changed: a surface that does not pass, or calls a function, is
/// left out with a notice and the words around it stay.
///
/// Text with no surface is drawn by [words] alone, as it was.
class SurfaceText extends StatelessWidget {
  const SurfaceText(
    this.text, {
    required this.words,
    this.onOpen,
    this.limits = const ViewLimits(),
    super.key,
  });

  final String text;

  /// Draws a run of the record's words.
  final Widget Function(String words) words;

  /// Opens an `app:/…` link in a surface; the app's links where not given.
  final void Function(String link)? onOpen;

  final ViewLimits limits;

  @override
  Widget build(BuildContext context) {
    final pieces = splitSurfaces(text);
    if (!pieces.any((piece) => piece is SurfaceFence)) return words(text);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 8,
      children: [
        for (final piece in pieces)
          switch (piece) {
            Words(:final text) =>
              text.trim().isEmpty ? const SizedBox.shrink() : words(text),
            SurfaceFence(:final body) => _SurfaceBlock(
              body,
              limits: limits,
              onOpen: onOpen ?? (link) => _openLink(context, link),
            ),
          },
      ],
    );
  }
}

void _openLink(BuildContext context, String link) {
  final OoRoute route;
  try {
    route = OoRoute.parseUri(link);
  } on FormatException {
    return;
  }
  OoLinks.opener(context, route)?.call();
}

/// One surface: checked once per body, drawn when it passes.
class _SurfaceBlock extends StatefulWidget {
  const _SurfaceBlock(this.body, {required this.limits, required this.onOpen});

  final String body;
  final ViewLimits limits;
  final void Function(String link) onOpen;

  @override
  State<_SurfaceBlock> createState() => _SurfaceBlockState();
}

class _SurfaceBlockState extends State<_SurfaceBlock> {
  Object? _json;
  String? _refusal;

  @override
  void initState() {
    super.initState();
    _check();
  }

  @override
  void didUpdateWidget(_SurfaceBlock oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.body != widget.body || oldWidget.limits != widget.limits) {
      _check();
    }
  }

  void _check() {
    _json = null;
    _refusal = null;
    try {
      final json = jsonDecode(widget.body);
      AssistantView.parse(json, limits: widget.limits);
      _json = json;
    } on FormatException catch (error) {
      _refusal = error.message;
    } on A2uiError catch (error) {
      _refusal = error.message;
    }
  }

  @override
  Widget build(BuildContext context) {
    final json = _json;
    if (json == null) {
      return _SurfaceNotice(_refusal ?? 'it cannot be read');
    }
    return AssistantViewCard(
      json: json,
      limits: widget.limits,
      onOpen: widget.onOpen,
    );
  }
}

/// What stands where a surface did not pass.
class _SurfaceNotice extends StatelessWidget {
  const _SurfaceNotice(this.reason);

  final String reason;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return Row(
      key: const ValueKey('surface-notice'),
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 8,
      children: [
        Icon(Icons.info_outline, size: 18, color: tokens.muted),
        Expanded(
          child: Text(
            'A surface in this text was not drawn: ${revealInvisible(reason)}',
            style: TextStyle(color: tokens.muted),
          ),
        ),
      ],
    );
  }
}
