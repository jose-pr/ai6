import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/agents/agent_hub.dart';
import 'package:outer_office/main.dart';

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

http.Response _json(Object body) => http.Response(
  jsonEncode(body),
  200,
  headers: {'content-type': 'application/json'},
);

Map<String, Object?> _account(String pool, String account, {num? limited}) => {
  'pool': pool,
  'account': account,
  'handler': 'claude',
  'kind': 'claude-oauth-token',
  'active': <Object>[],
  'other_runs': 0,
  'windows': [
    {'name': 'five_hour', 'used_permille': 640},
  ],
  'limited_until': limited,
  'tokens_today': 10,
};

/// A signed-in board of a person with [actions] in Operation G and [roster] and [config]
/// actions; the gateway answers Agent 008's record and holds, G's pool `team`, Moneypenny's
/// roster record and, unless [assistantPools] is false, her pool `grok-free` with a limit.
MissionBoard _signedIn(
  List<String> actions, {
  List<String> roster = const [],
  Map<String, List<String>> config = const {},
  bool assistantPools = true,
  List<http.Request>? requests,
}) {
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    pollInterval: null,
    client: MockClient((request) async {
      requests?.add(request);
      final path = request.url.path;
      if (request.method == 'DELETE') return http.Response('{}', 200);
      return switch (path) {
        '/v1/user/operations/G/agents' => _json([
          {
            'agent': '008',
            'posted': true,
            'operation': {'done': 2},
            'routes': [
              {'handler': 'claude', 'model': 'opus', 'pool': 'team'},
            ],
            'holds': [
              {
                'reason': 'slow',
                'by': 'alice',
                'route': {'handler': 'claude', 'model': 'opus', 'pool': 'team'},
              },
            ],
            'clearance': 'field',
            'configured_clearance': 'field',
          },
        ]),
        '/v1/user/operations/G/pools' => _json({
          'operation_id': 'G',
          'accounts': [_account('team', 'alice', limited: 4e9)],
        }),
        '/v1/user/assistant/pools' =>
          assistantPools
              ? _json({
                  'operation_id': '',
                  'accounts': [_account('grok-free', 'free', limited: 4e9)],
                })
              : http.Response('{}', 403),
        '/v1/user/roster/agents' => _json({
          'kind': 'agents',
          'revision': '3',
          'writable': false,
          'records': [
            {
              'key': 'moneypenny',
              'definition': {
                'route': [
                  {'handler': 'acp', 'model': 'grok-4.7', 'pool': 'grok-free'},
                  {'handler': 'claude', 'model': 'gemini-free'},
                ],
              },
            },
          ],
        }),
        _ => http.Response('[]', 200),
      };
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
    operations: [UserOperationAccess(operationId: 'G', actions: actions)],
    roster: roster,
    config: config,
    moneypenny: true,
  );
  return board;
}

void main() {
  const demoTabs = {
    'standing': 'Standing',
    'routes': 'Routes and quota',
    'scorecard': 'Scorecard',
    'loadout': 'Loadout and MCP',
    'missions': 'Missions and reviews',
    'configuration': 'Configuration',
  };

  for (final MapEntry(:key, :value) in demoTabs.entries) {
    testWidgets('the $key tab of an Agent deep-links', (tester) async {
      await _open(tester, _demo(), '/agents?agent=007&tab=$key');
      expect(_shown(tester), value);
      switch (key) {
        case 'standing':
          expect(find.textContaining('Works at field'), findsOneWidget);
        case 'routes':
          expect(find.byKey(const ValueKey('route-0')), findsOneWidget);
        case 'scorecard':
          expect(find.textContaining('Scorecard ·'), findsOneWidget);
        case 'loadout':
          expect(find.textContaining('litellm'), findsOneWidget);
        case 'missions':
          expect(
            find.byKey(const ValueKey('agent-all-missions')),
            findsOneWidget,
          );
        case 'configuration':
          expect(
            find.byKey(const ValueKey('agent-edit-record')),
            findsOneWidget,
          );
      }
    });
  }

  testWidgets('a tab change writes tab= and Back returns to the tab before', (
    tester,
  ) async {
    final reported = await _open(tester, _demo(), '/agents?agent=007');
    expect(_shown(tester), 'Standing');
    await tester.tap(find.text('Routes and quota'));
    await tester.pumpAndSettle();
    expect(_shown(tester), 'Routes and quota');
    expect(locations(reported).last, ('/agents?tab=routes&agent=007', false));
    await browserBackTo(tester, '/agents?agent=007');
    expect(_shown(tester), 'Standing');
  });

  testWidgets("a row of the Agents table opens that Agent's hub", (
    tester,
  ) async {
    await _open(tester, _demo(), '/agents');
    await tester.tap(find.byKey(const ValueKey('agent-open-007')));
    await tester.pumpAndSettle();
    expect(tester.widget<AgentHub>(find.byType(AgentHub)).agent, '007');
    expect(_shown(tester), 'Standing');
  });

  testWidgets('Moneypenny is the first row of the Agents page', (tester) async {
    await _open(tester, _demo(), '/agents');
    final pinned = find.byKey(const ValueKey('agent-row-moneypenny'));
    expect(pinned, findsOneWidget);
    final firstRow = find.text('007').first;
    expect(
      tester.getTopLeft(pinned).dy,
      lessThan(tester.getTopLeft(firstRow).dy),
    );
    await tester.tap(pinned);
    await tester.pumpAndSettle();
    expect(find.byType(AgentHub), findsOneWidget);
    expect(find.byKey(const ValueKey('hub-assistant')), findsOneWidget);
  });

  testWidgets('her Routes tab shows each route and the limit on its pool', (
    tester,
  ) async {
    await _open(tester, _demo(), '/agents?agent=moneypenny&tab=routes');
    expect(_shown(tester), 'Routes and quota');
    expect(
      find.textContaining('acp · grok-4.7 · pool grok-free'),
      findsOneWidget,
    );
    expect(find.byKey(const ValueKey('limit-grok-free-free')), findsOneWidget);
    expect(find.textContaining('Limited, back'), findsOneWidget);
    expect(find.textContaining('tokens 91.0%'), findsOneWidget);
    expect(
      find.textContaining('No pool'),
      findsOneWidget,
      reason: 'her second route names no pool',
    );
  });

  testWidgets(
    'her limits read from the gateway; a refusal is told, not hidden',
    (tester) async {
      await _open(
        tester,
        _signedIn(const ['agent.read'], roster: const ['roster.read']),
        '/agents?agent=moneypenny&tab=routes',
      );
      expect(find.textContaining('claude · gemini-free'), findsOneWidget);
      expect(find.textContaining('Limited, back'), findsOneWidget);
    },
  );

  testWidgets('a limit she may not read is told, not hidden', (tester) async {
    await _open(
      tester,
      _signedIn(
        const ['agent.read'],
        roster: const ['roster.read'],
        assistantPools: false,
      ),
      '/agents?agent=moneypenny&tab=routes',
    );
    expect(find.textContaining('not open to this account'), findsOneWidget);
    expect(find.textContaining('Limited, back'), findsNothing);
  });

  testWidgets('a route\'s hold and its pool limit show on that route, and a '
      'configurer lifts the hold from the hub', (tester) async {
    final requests = <http.Request>[];
    await _open(
      tester,
      _signedIn(const ['agent.read', 'agent.configure'], requests: requests),
      '/agents?agent=008&tab=routes',
    );
    expect(find.text('claude · opus · pool team'), findsOneWidget);
    expect(find.textContaining('Limited, back'), findsOneWidget);
    expect(
      find.text('Route claude · opus · pool team held by alice: slow'),
      findsOneWidget,
    );
    await tester.tap(find.text('Lift hold'));
    await tester.pumpAndSettle();
    final lifted = requests.lastWhere((request) => request.method == 'DELETE');
    expect(lifted.url.path, '/v1/user/operations/G/agents/008/hold');
    expect(lifted.url.queryParameters, {
      'handler': 'claude',
      'model': 'opus',
      'pool': 'team',
    });
  });

  test('a tab shows only to a person who may read what it holds', () {
    final reader = _signedIn(const ['agent.read']);
    expect(agentHubTabs(reader, '008'), ['standing', 'routes', 'missions']);
    expect(agentHubTabs(reader, moneypennyAgent), ['routes']);
    final admin = _signedIn(
      const ['agent.read', 'mission.read'],
      roster: const ['roster.read'],
      config: const {
        'loadouts': ['config.read'],
      },
    );
    expect(agentHubTabs(admin, '008'), [
      'standing',
      'routes',
      'scorecard',
      'loadout',
      'missions',
      'configuration',
    ]);
    expect(agentHubTabs(admin, moneypennyAgent), [
      'routes',
      'loadout',
      'configuration',
    ]);
    reader.dispose();
    admin.dispose();
  });

  testWidgets('wide, the Agents list stands beside the hub; narrow, the hub '
      'is alone', (tester) async {
    await _open(tester, _demo(), '/agents?agent=007');
    expect(find.byKey(const ValueKey('master')), findsOneWidget);
    expect(find.byKey(const ValueKey('agent-row-moneypenny')), findsOneWidget);
    await _open(tester, _demo(), '/agents?agent=007', width: 800);
    expect(find.byKey(const ValueKey('master')), findsNothing);
    expect(find.byType(AgentHub), findsOneWidget);
  });
}
