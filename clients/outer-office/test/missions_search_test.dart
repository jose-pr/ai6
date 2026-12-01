import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/shell/missions_page.dart';
import 'package:outer_office/shell/oo_shell.dart' show OoPage;
import 'package:outer_office/shell/runs_page.dart';
import 'package:outer_office/theme/oo_theme.dart';
import 'package:shared_preferences/shared_preferences.dart';

MissionBoard _board(http.Response Function(Uri) answer) {
  final board =
      MissionBoard(
          apiOrigin: Uri.parse('https://oo.example'),
          pollInterval: null,
          client: MockClient((request) async => answer(request.url)),
        )
        ..accessToken = 'user-token'
        ..loading = false;
  addTearDown(board.dispose);
  return board;
}

http.Response _json(Object body) => http.Response(jsonEncode(body), 200);

Future<void> _show(WidgetTester tester, Widget page) async {
  tester.view.physicalSize = const Size(1400, 1000);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      theme: ooTheme(OoThemeId.values.first),
      home: Scaffold(body: page),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  setUp(() => SharedPreferences.setMockInitialValues({}));

  testWidgets(
    'searching by ticket key finds a Mission the board does not hold',
    (tester) async {
      final queries = <Map<String, String>>[];
      final board = _board((url) {
        if (url.path != '/v1/missions/search') return http.Response('', 404);
        queries.add(url.queryParameters);
        return _json({
          'missions': [
            {
              'operation_id': 'G',
              'mission_id': 'historic',
              'handle': 'G-17',
              'title': 'Repair the build',
              'state': 'done',
            },
          ],
          'more': true,
        });
      });
      OoRoute? route;
      await _show(
        tester,
        MissionsPage(
          board: board,
          route: const OoRoute(OoPage.missions),
          onRoute: (selected) => route = selected,
          desktopWindows: false,
          pages: const [OoPage.missions],
        ),
      );
      final search = find.text('Search the Registry');
      await tester.tap(search);
      await tester.pumpAndSettle();
      Finder field(String label) => find.byWidgetPredicate(
        (widget) =>
            widget is TextField && widget.decoration?.labelText == label,
      );
      await tester.enterText(field('Ticket key'), 'PROJECT#17');
      await tester.enterText(field('Operation'), 'G');
      await tester.enterText(field('Agent'), '007');
      await tester.tap(find.text('Search'));
      await tester.pumpAndSettle();
      expect(queries, [
        {'ticket': 'PROJECT#17', 'operation': 'G', 'agent': '007'},
      ]);
      expect(
        find.text('More Missions matched. Refine your search.'),
        findsOneWidget,
      );
      await tester.tap(find.text('G-17 · Repair the build'));
      expect(route?['operation_id'], 'G');
      expect(route?['mission_id'], 'historic');
    },
  );

  testWidgets(
    'a selected Mission missing from the board is looked up in the Registry before it is called absent',
    (tester) async {
      final reads = <String>[];
      final board = _board((url) {
        reads.add(url.path);
        return switch (url.path) {
          '/v1/operations/G/missions/G-17' => _json({
            'operation_id': 'G',
            'mission_id': 'historic',
            'handle': 'G-17',
            'runs': [],
            'history': [],
            'pending': {
              'state': 'done',
              'kind': 'filed',
              'failures': 0,
              'name': 'Repair the build',
            },
          }),
          _ => http.Response('', 404),
        };
      });
      await _show(
        tester,
        MissionsPage(
          board: board,
          route: const OoRoute(OoPage.missions)
              .withField('operation_id', 'G')
              .withField('mission_id', 'G-17'),
          onRoute: (_) {},
          desktopWindows: false,
          pages: const [OoPage.missions],
        ),
      );
      expect(reads, contains('/v1/operations/G/missions/G-17'));
      expect(find.text('Loaded from the Registry.'), findsOneWidget);
      expect(find.text('Repair the build'), findsOneWidget);
    },
  );

  testWidgets('a Run missing from the board opens from the Registry', (
    tester,
  ) async {
    final board = _board(
      (url) => url.path == '/v1/runs/old-run'
          ? _json({
              'operation_id': 'G',
              'mission_id': 'historic',
              'run_id': 'old-run',
              'state': 'done',
              'sequence': 0,
            })
          : http.Response('', 404),
    );
    await _show(
      tester,
      RunsPage(
        board: board,
        route: const OoRoute(OoPage.runs).withField('run_id', 'old-run'),
        onRoute: (_) {},
        onOpen: (_) {},
      ),
    );
    expect(find.text('Run old-run'), findsOneWidget);
    expect(find.text('Loaded from the Registry.'), findsOneWidget);
  });
}
