import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/agents/agents_page.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/operations/operation_hub.dart';
import 'package:outer_office/reports/reports_page.dart';
import 'package:outer_office/shell/operation_names.dart';
import 'package:outer_office/timeline/timeline_page.dart';
import 'package:outer_office/widgets/oo_entity_hub.dart';

import 'routes_test.dart' show browserBackTo, locations;

/// [board] opened at the web location [location], in a window [width] wide.
Future<List<MethodCall>> _open(
  WidgetTester tester,
  MissionBoard board,
  String location, {
  double width = 1400,
}) async {
  tester.view
    ..physicalSize = Size(width, 900)
    ..devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  tester.binding.platformDispatcher.defaultRouteNameTestValue = location;
  addTearDown(tester.binding.platformDispatcher.clearDefaultRouteNameTestValue);
  final reported = <MethodCall>[];
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
    SystemChannels.navigation,
    (call) async {
      reported.add(call);
      return null;
    },
  );
  addTearDown(
    () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.navigation,
      null,
    ),
  );
  addTearDown(board.dispose);
  await tester.pumpWidget(OuterOfficeApp(board: board, desktopWindows: false));
  await tester.pumpAndSettle();
  return reported;
}

MissionBoard _demo() => MissionBoard(
  apiOrigin: Uri.parse('https://oo.example'),
  demo: true,
  pollInterval: null,
);

/// The label of the tab the hub shows.
String _shown(WidgetTester tester) {
  final bar = tester.widget<TabBar>(find.byType(TabBar).first);
  return (bar.tabs[bar.controller!.index] as Tab).text!;
}

/// A signed-in board of a person who reads the roster and has [actions] in Operation C, a
/// child of P; the gateway answers the effective policy of C.
MissionBoard _signedIn(List<String> actions) {
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    pollInterval: null,
    client: MockClient((request) async {
      if (request.url.path == '/v1/user/roster/operation/C/effective') {
        return http.Response(
          jsonEncode({
            'operation_id': 'C',
            'lineage': ['P'],
            'inherit': true,
            'definition': {'clearance': 'field', 'path': '/work/c'},
            'origins': {'clearance': 'P', 'path': 'C'},
          }),
          200,
        );
      }
      return http.Response('[]', 200);
    }),
  );
  board.accessToken = 'user-token';
  board.loading = false;
  board.userSession = UserSessionSummary(
    personId: 'op',
    name: 'op',
    displayName: null,
    groups: const [],
    expiresAt: 1e12,
    operations: [
      UserOperationAccess(operationId: 'C', actions: actions),
      const UserOperationAccess(operationId: 'P', actions: ['mission.read']),
    ],
    roster: const ['roster.read'],
  );
  return board;
}

void main() {
  tearDown(() => OperationNames.use(const {}));

  const demoTabs = {
    'overview': ('Overview', 'YOUR ACCESS'),
    'missions': ('Missions', null),
    'reports': ('Reports', null),
    'agents': ('Agents and roles', null),
    'charge': ('Charge', 'No charge keeps this area.'),
    'memory': ('Memory', null),
    'timeline': ('Timeline and audit', null),
  };

  for (final MapEntry(:key, :value) in demoTabs.entries) {
    testWidgets('the $key tab of an Operation deep-links', (tester) async {
      await _open(tester, _demo(), '/operations?operation_id=G&tab=$key');
      expect(_shown(tester), value.$1);
      if (value.$2 case final marker?) {
        expect(find.text(marker), findsWidgets);
      }
      switch (key) {
        case 'missions':
          expect(
            find.byKey(const ValueKey('operation-all-missions')),
            findsOneWidget,
          );
        case 'reports' || 'memory':
          expect(find.byType(ReportsPage), findsOneWidget);
        case 'agents':
          expect(find.byType(AgentsPage), findsOneWidget);
        case 'timeline':
          expect(find.byType(OperationTimelinePage), findsOneWidget);
      }
    });
  }

  test('a tab shows only to a person who may read what it holds', () {
    final board = _signedIn(const []);
    List<String> tabs(List<String> actions) => operationHubTabs(
      board,
      UserOperationAccess(operationId: 'C', actions: actions),
    );
    expect(tabs(const []), [
      'overview',
      'missions',
      'reports',
      'charge',
      'memory',
      'configuration',
    ]);
    expect(tabs(const ['access.read']), contains('access'));
    expect(tabs(const []), isNot(contains('access')));
    expect(tabs(const ['agent.read']), contains('agents'));
    expect(tabs(const ['audit.read']), contains('timeline'));
    board.userSession = null;
    expect(tabs(const []), isNot(contains('configuration')));
  });

  testWidgets('the header names the Operation by its name, the ID a chip', (
    tester,
  ) async {
    await _open(tester, _demo(), '/operations?operation_id=G');
    // The gateway's name for G, as the app shows it everywhere.
    final name = OperationNames.of('G');
    expect(
      find.descendant(
        of: find.byType(OoEntityHeader),
        matching: find.text(name),
      ),
      findsWidgets,
    );
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('hub-id')),
        matching: find.text('G'),
      ),
      findsOneWidget,
    );
  });

  testWidgets('a tab pick is a history entry of its own and Back returns', (
    tester,
  ) async {
    final reported = await _open(tester, _demo(), '/operations?operation_id=G');
    await tester.tap(find.widgetWithText(Tab, 'Missions'));
    await tester.pumpAndSettle();
    expect(locations(reported).last, (
      '/operations?operation_id=G&tab=missions',
      false,
    ));
    await browserBackTo(tester, '/operations?operation_id=G');
    expect(_shown(tester), 'Overview');
  });

  testWidgets('a Mission of the Missions tab opens on the Missions page', (
    tester,
  ) async {
    final reported = await _open(
      tester,
      _demo(),
      '/operations?operation_id=G&tab=missions',
    );
    await tester.tap(
      find.byKey(const ValueKey('operation-mission-mission-007')),
    );
    await tester.pumpAndSettle();
    expect(
      locations(reported).last.$1,
      '/missions?operation_id=G&mission_id=mission-007',
    );
  });

  testWidgets('the overview links the Sleepers of the Operation', (
    tester,
  ) async {
    final reported = await _open(tester, _demo(), '/operations?operation_id=G');
    await tester.ensureVisible(
      find.byKey(const ValueKey('operation-sleepers')),
    );
    await tester.tap(find.byKey(const ValueKey('operation-sleepers')));
    await tester.pumpAndSettle();
    expect(locations(reported).last.$1, '/sleepers?operation_id=G');
  });

  testWidgets('at 1400 px the Operations stand beside the hub; at 800 px the '
      'hub takes the page', (tester) async {
    await _open(tester, _demo(), '/operations?operation_id=G');
    expect(find.byKey(const ValueKey('operation-row-G')), findsOneWidget);
    expect(find.byKey(const ValueKey('hub-id')), findsOneWidget);

    await _open(tester, _demo(), '/operations?operation_id=G', width: 800);
    expect(find.byKey(const ValueKey('operation-row-G')), findsNothing);
    expect(find.byKey(const ValueKey('hub-id')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('crumb-Operations')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('hub-id')), findsNothing);
  });

  testWidgets('an Operation that is not open says so', (tester) async {
    await _open(tester, _demo(), '/operations?operation_id=gone');
    expect(
      find.text('Operation gone is not open to this account.'),
      findsOneWidget,
    );
  });

  testWidgets('a child Operation\'s Configuration tab shows a value inherited '
      'from its parent, naming the parent', (tester) async {
    await _open(
      tester,
      _signedIn(const ['mission.read']),
      '/operations?operation_id=C&tab=configuration',
    );
    expect(_shown(tester), 'Configuration');
    expect(find.text('Under P'), findsOneWidget);
    expect(find.text('clearance = "field"'), findsOneWidget);
    expect(
      find.descendant(of: find.byType(Chip), matching: find.text('from P')),
      findsOneWidget,
      reason: 'only the inherited key names a parent',
    );
    expect(find.text('path = "/work/c"'), findsOneWidget);
  });
}
