import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/assistant/surface_text.dart';
import 'package:outer_office/theme/oo_theme.dart';

import 'surface_support.dart';

Future<void> _show(WidgetTester tester, String text) async {
  tester.view.physicalSize = const Size(1280, 1000);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      theme: ooTheme(OoThemeId.values.first),
      home: Scaffold(
        body: SingleChildScrollView(
          child: SurfaceText(text, words: (words) => Text('words:$words')),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  test('the fences are read as the gateway reads them', () {
    final cases = jsonDecode(
      File('test/fixtures/surface_fences.json').readAsStringSync(),
    ) as List;
    for (final one in cases) {
      final case_ = one as Map<String, dynamic>;
      expect(
        surfaceBodies(case_['text'] as String),
        case_['surfaces'],
        reason: case_['name'] as String,
      );
    }
  });

  test(
    'the words around a surface stay, and a fence never closed is words',
    () {
      final pieces = splitSurfaces('Before.\n```a2ui\n{}\n```\nAfter.');
      expect(
        [
          for (final piece in pieces)
            switch (piece) {
              Words(:final text) => 'words:$text',
              SurfaceFence(:final body) => 'surface:$body',
            },
        ],
        ['words:Before.', 'surface:{}', 'words:After.'],
      );
      final open = splitSurfaces('```a2ui\n{}\n');
      expect(open, hasLength(1));
      expect((open.single as Words).text, '```a2ui\n{}\n');
    },
  );

  testWidgets('text with no surface is drawn by its words alone', (
    tester,
  ) async {
    await _show(tester, 'Plain.\n```json\n{}\n```\n');
    expect(find.textContaining('words:Plain.'), findsOneWidget);
    expect(drawnSurface, findsNothing);
    expect(surfaceNotice, findsNothing);
  });

  testWidgets('a valid surface is drawn between the words around it', (
    tester,
  ) async {
    await _show(tester, 'Before.\n${fenced(validSurface())}\nAfter.');
    expect(drawnSurface, findsOneWidget);
    expect(surfaceWords, findsOneWidget);
    expect(find.text('words:Before.'), findsOneWidget);
    expect(find.text('words:After.'), findsOneWidget);
    expect(surfaceNotice, findsNothing);
  });

  testWidgets('a surface outside the catalog or a function call is dropped '
      'with a notice and the words stay', (tester) async {
    for (final bad in [brokenSurface(), functionSurface()]) {
      await _show(tester, 'Before.\n${fenced(bad)}\nAfter.');
      expect(drawnSurface, findsNothing);
      expect(surfaceNotice, findsOneWidget);
      expect(find.text('words:Before.'), findsOneWidget);
      expect(find.text('words:After.'), findsOneWidget);
    }
    await _show(tester, '```a2ui\nnot json\n```');
    expect(surfaceNotice, findsOneWidget);
  });
}
