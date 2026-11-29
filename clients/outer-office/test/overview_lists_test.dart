import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/held/held_briefs_page.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/shell/oo_link.dart';
import 'package:outer_office/shell/oo_shell.dart';
import 'package:outer_office/shell/overview_page.dart';
import 'package:outer_office/theme/oo_decor.dart';
import 'package:outer_office/theme/oo_theme.dart';

/// A signed-in preview board with [operations] Operations and [stations] Stations, every
/// third Station dark, and [held] held briefs.
MissionBoard _board({int operations = 40, int stations = 30, int held = 0}) {
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    demo: true,
    pollInterval: null,
  );
  addTearDown(board.dispose);
  String id(String prefix, int n) => '$prefix-${n.toString().padLeft(2, '0')}';
  board.userSession = UserSessionSummary(
    personId: 'operator-007',
    name: 'operator-007',
    displayName: null,
    groups: const [],
    expiresAt: 1e12,
    operations: [
      for (var n = 0; n < operations; n++)
        UserOperationAccess(operationId: id('op', n), actions: const []),
    ],
  );
  board.stationBoard = StationBoardSummary(
    headquartersStation: null,
    stations: [
      for (var n = 0; n < stations; n++)
        StationSummary(
          stationId: id('station', n),
          healthy: n % 3 != 0,
          headquarters: n == 1,
          seen: 0,
          roles: const [],
          running: 1,
          capacity: 4,
          operations: const [],
        ),
    ],
  );
  board.heldBriefs = [
    for (var n = 0; n < held; n++)
      HeldBriefSummary(
        key: id('brief', n),
        operationId: 'op-00',
        title: 'Brief number $n',
        body: '',
        source: 'github',
        url: null,
        findings: const [],
        heldAt: 1000.0 + n,
      ),
  ];
  board.attention = null;
  return board;
}

Future<void> _open(WidgetTester tester, MissionBoard board, Size size) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      theme: ooTheme(OoThemeId.light),
      home: Scaffold(
        body: OverviewPage(
          board: board,
          pages: OoPage.values,
          onOpen: (_) {},
          onRoute: (_) {},
          activityEvery: null,
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

Future<void> _show(WidgetTester tester, Finder finder) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
}

Finder _search(String noun) => find.byKey(ValueKey('overview-search-$noun'));

/// The scrolling list of the panel named [noun], not the page.
Finder _list(String noun) => find.descendant(
  of: find.byKey(ValueKey('overview-list-$noun')),
  matching: find.byType(Scrollable),
);

/// How far the page itself can scroll.
double _pageScroll(WidgetTester tester) => tester
    .state<ScrollableState>(
      find
          .descendant(
            of: find.byType(OverviewPage),
            matching: find.byType(Scrollable),
          )
          .first,
    )
    .position
    .maxScrollExtent;

void main() {
  testWidgets('the Missions tile counts a held Mission and opens it', (
    tester,
  ) async {
    final board = _board(operations: 2, stations: 2);
    board.runs = const [
      RunSummary(
        operationId: 'op-00',
        missionId: 'mission-1',
        runId: 'run-1',
        state: 'held',
        sequence: 1,
      ),
    ];
    final routes = <OoRoute>[];
    tester.view.physicalSize = const Size(1400, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(
        theme: ooTheme(OoThemeId.light),
        home: Scaffold(
          body: OoLinks(
            pages: OoPage.values,
            onRoute: routes.add,
            child: OverviewPage(
              board: board,
              pages: OoPage.values,
              onOpen: (_) {},
              onRoute: routes.add,
              activityEvery: null,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final tile = find
        .ancestor(of: find.text('Missions'), matching: find.byType(InkWell))
        .first;
    expect(
      find.descendant(of: tile, matching: find.text('1')),
      findsOneWidget,
      reason: 'the held Mission is on the tile',
    );
    await tester.tap(find.text('Missions').first);
    await tester.pumpAndSettle();
    expect(routes.last.states, contains('held'));
  });
  for (final (name, size) in [
    ('desktop', const Size(1400, 900)),
    ('phone', const Size(390, 844)),
  ]) {
    group('the Overview at $name width', () {
      testWidgets(
        'lists every Operation in a panel that scrolls, not the page',
        (tester) async {
          await _open(tester, _board(), size);
          await _show(tester, _search('Operations'));
          final panel = tester.getRect(
            find.ancestor(
              of: _search('Operations'),
              matching: find.byType(Card),
            ),
          );
          expect(panel.height, lessThanOrEqualTo(640), reason: 'bounded panel');
          // 40 Operations at about 70 px each would be 2800 px if the page held them.
          expect(
            _pageScroll(tester),
            lessThan(1600),
            reason: 'the page does not grow with the list',
          );
          expect(find.text('Operation op-00'), findsOneWidget);
          await tester.scrollUntilVisible(
            find.text('Operation op-39'),
            80,
            scrollable: _list('Operations'),
          );
          final last = tester.getRect(find.text('Operation op-39'));
          expect(last.bottom, lessThanOrEqualTo(panel.bottom));
          expect(last.top, greaterThanOrEqualTo(panel.top));
          expect(tester.takeException(), isNull);
        },
      );

      testWidgets('lists every Station, found by search and filter', (
        tester,
      ) async {
        await _open(tester, _board(), size);
        await _show(tester, _search('Stations'));
        await tester.scrollUntilVisible(
          find.text('station-29'),
          80,
          scrollable: _list('Stations'),
        );
        expect(find.text('station-29'), findsOneWidget);
        await tester.enterText(_search('Stations'), '17');
        await tester.pumpAndSettle();
        expect(find.text('station-17'), findsOneWidget);
        expect(find.text('station-18'), findsNothing);
        await tester.enterText(_search('Stations'), '');
        await tester.pumpAndSettle();
        // Ten Stations are dark: 0, 3, ... 27.
        await _show(tester, find.text('Dark  10'));
        await tester.tap(find.text('Dark  10'));
        await tester.pumpAndSettle();
        expect(find.text('station-27'), findsOneWidget);
        expect(find.text('station-28'), findsNothing);
        await tester.enterText(_search('Stations'), 'nothing like it');
        await tester.pumpAndSettle();
        expect(find.text('No Stations match.'), findsOneWidget);
      });

      testWidgets('finds an Operation by search and filters by status', (
        tester,
      ) async {
        await _open(tester, _board(), size);
        await _show(tester, _search('Operations'));
        await tester.enterText(_search('Operations'), 'op-3');
        await tester.pumpAndSettle();
        expect(find.text('Operation op-30'), findsOneWidget);
        expect(find.text('Operation op-12'), findsNothing);
        await tester.enterText(_search('Operations'), '');
        await _show(tester, find.text('Idle  40'));
        await tester.tap(find.text('Idle  40'));
        await tester.pumpAndSettle();
        expect(find.text('Operation op-00'), findsOneWidget);
        await _show(tester, find.text('Active  0'));
        await tester.tap(find.text('Active  0'));
        await tester.pumpAndSettle();
        expect(find.text('No Operations match.'), findsOneWidget);
      });

      testWidgets('Upcoming scrolls inside its own panel', (tester) async {
        await _open(tester, _board(held: 30), size);
        await _show(tester, find.text('UPCOMING'));
        final panel = tester.getRect(
          find.ancestor(of: find.text('UPCOMING'), matching: find.byType(Card)),
        );
        expect(panel.height, lessThanOrEqualTo(640));
        expect(_pageScroll(tester), lessThan(1600));
        final list = find
            .descendant(
              of: find.ancestor(
                of: find.text('UPCOMING'),
                matching: find.byType(Card),
              ),
              matching: find.byType(Scrollable),
            )
            .first;
        await tester.scrollUntilVisible(
          find.text('Brief number 29'),
          80,
          scrollable: list,
        );
        expect(find.text('Brief number 29'), findsOneWidget);
        expect(tester.takeException(), isNull);
      });

      testWidgets('shows each fact once, under its own tile', (tester) async {
        await _open(tester, _board(operations: 3, stations: 3), size);
        // The tile is the heading: no second title or count over its list.
        for (final title in ['OPERATIONS', 'STATIONS']) {
          expect(find.text(title), findsNothing);
        }
        for (final label in ['Operations', 'Stations', 'Missions']) {
          expect(
            find.descendant(
              of: find.byType(OverviewPage),
              matching: find.text(label),
            ),
            findsOneWidget,
            reason: label,
          );
        }
        // No page-level "All N Operations" link: the tile opens the page.
        expect(find.textContaining('All 3 Operations'), findsNothing);
        for (final operation in ['op-00', 'op-01', 'op-02']) {
          expect(find.text('Operation $operation'), findsOneWidget);
        }
        expect(find.byType(OoMapBackground), findsOneWidget);
        expect(find.text('Command overview'), findsOneWidget);
      });

      testWidgets('the map is the page background and keeps its shape', (
        tester,
      ) async {
        // The art's band, which the panels float over; it is the page's width and does not
        // stretch or shrink with what the panels hold.
        Future<Rect> band(MissionBoard board) async {
          await _open(tester, board, size);
          final map = find.descendant(
            of: find.byType(OoMapBackground),
            matching: find.byType(ShaderMask),
          );
          expect(map, findsOneWidget);
          return tester.getRect(map);
        }

        final few = await band(_board(operations: 2, stations: 2));
        final many = await band(_board(operations: 40, stations: 30, held: 12));
        expect(many, few);
        expect(few.left, 0);
        expect(few.top, 0);
        expect(few.width, size.width);
        expect(few.height, lessThan(size.height));
        // The heading is drawn over the map, not beside it.
        expect(
          tester.getRect(find.text('Command overview')).top,
          lessThan(few.bottom),
        );
      });
    });
  }
}
