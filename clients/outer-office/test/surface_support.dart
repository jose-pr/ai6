import 'dart:convert';
import 'dart:io';

import 'package:a2ui_flutter/a2ui_flutter.dart' show A2uiSurface;
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart' show ValueKey;

/// The shared fixture's valid text view, an A2UI v1.0 payload: its one block says
/// "The Run stopped writing for ten minutes".
Map<String, Object?> validSurface() =>
    ((jsonDecode(File('test/fixtures/assistant_views.json').readAsStringSync())
                as Map)['valid']
            as Map)['text']
        as Map<String, Object?>;

/// [validSurface] with a component the catalog does not have.
Map<String, Object?> brokenSurface() {
  final view = jsonDecode(jsonEncode(validSurface())) as Map<String, Object?>;
  final message = (view['messages'] as List).first as Map;
  final components = (message['createSurface'] as Map)['components'] as List;
  (components[1] as Map)['component'] = 'Html';
  return view;
}

/// A call of a renderer function, which no record may carry.
Map<String, Object?> functionSurface() => {
  'messages': [
    {
      'version': '1.0',
      'callRendererFunction': {'surfaceId': 's', 'name': 'x'},
    },
  ],
};

/// [view] as the fenced block an agent writes it in.
String fenced(Map<String, Object?> view) => '```a2ui\n${jsonEncode(view)}\n```';

/// What [validSurface] shows once drawn.
final Finder drawnSurface = find.byType(A2uiSurface);

/// The words the valid surface draws.
final Finder surfaceWords = find.textContaining(
  'stopped writing',
  findRichText: true,
);

/// The notice that stands where a surface was not drawn.
final Finder surfaceNotice = find.byKey(const ValueKey('surface-notice'));
