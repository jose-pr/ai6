import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart'
    show DropdownButton, LinearProgressIndicator;
import 'package:outer_office/main.dart';

import 'shell_navigation.dart';

Map<String, Object?> account(
  String name, {
  List<String> missions = const [],
  int others = 0,
  int? max,
  int? used,
  double? limitedUntil,
  int tokens = 0,
  List<String> models = const [],
  double? observedAt,
}) => {
  'pool': 'team',
  'account': name,
  'handler': 'claude',
  'kind': 'claude-oauth-token',
  'priority': 0,
  'max_concurrent': max,
  'labels': <String, String>{},
  'active': [
    for (final mission in missions)
      {'station_id': 'station-alpha', 'mission_id': mission, 'since': 1.0},
  ],
  'other_runs': others,
  'windows': [
    if (used != null)
      {
        'name': 'five_hour',
        'used_permille': used,
        'resets_at': 1_900_000_000.0,
        'status': null,
        'models': models,
        'observed_at': ?observedAt,
      },
  ],
  'limited_until': limitedUntil,
  'last_used': null,
  'tokens_today': tokens,
};

Future<MissionBoard> signedIn(
  List<Uri> asked, {
  List<String> actions = const ['mission.read', 'pool.read'],
  List<String> roster = const [],
}) async {
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    pollInterval: null,
    client: MockClient((request) async {
      final path = request.url.path;
      if (path == '/v1/auth/login') {
        return http.Response(jsonEncode({'token': 'user-token'}), 201);
      }
      expect(request.headers['authorization'], 'Bearer user-token');
      if (path.endsWith('/pools')) {
        asked.add(request.url);
        final operation = request.url.pathSegments[3];
        return http.Response(
          jsonEncode({
            'operation_id': operation,
            'accounts': operation == 'G'
                ? [
                    account(
                      'alpha',
                      missions: ['mission-1'],
                      others: 1,
                      max: 2,
                      used: 425,
                      tokens: 1200,
                    ),
                    account(
                      'beta',
                      used: 1000,
                      limitedUntil: 1_900_000_000,
                      models: const ['opus'],
                      observedAt:
                          DateTime.now().millisecondsSinceEpoch / 1000 - 90,
                    ),
                  ]
                : [],
          }),
          200,
        );
      }
      if (path == '/v1/user/models') {
        return http.Response(
          jsonEncode([
            {
              'station': 'station-alpha',
              'source': 'team/alpha',
              'handler': 'claude',
              'at': 2.0,
              'options': {
                'models': {
                  'state': 'known',
                  'value': [
                    {
                      'id': 'opus',
                      'name': 'Opus',
                      'efforts': ['low', 'high'],
                    },
                    {'id': 'haiku'},
                  ],
                },
                'efforts': {
                  'state': 'known',
                  'value': [
                    {'id': 'low'},
                    {'id': 'high'},
                  ],
                },
                'modes': {
                  'state': 'unknown',
                  'reason': 'the handler could not ask',
                },
                'config': {'state': 'not_supported'},
                'sessions': {
                  'state': 'known',
                  'value': {
                    'sessions': [
                      {'id': 's-1', 'title': 'Fix the leak'},
                    ],
                    'incomplete': 'the page limit was reached',
                  },
                },
              },
            },
            {
              'station': 'station-alpha',
              'source': '007/acp/-',
              'handler': 'acp',
              'at': 1.0,
              'options': {
                'models': {
                  'state': 'unknown',
                  'reason': 'this handler has no way to list models',
                },
                'efforts': {'state': 'not_supported'},
                'modes': {'state': 'not_supported'},
                'config': {'state': 'not_supported'},
                'sessions': {'state': 'not_supported'},
              },
            },
          ]),
          200,
        );
      }
      return http.Response(switch (path) {
        '/v1/board' || '/v1/missions' || '/v1/user/audit' => '[]',
        '/v1/stations' => jsonEncode({
          'headquarters_station': null,
          'stations': [],
        }),
        '/v1/user/profile' => jsonEncode({
          'person_id': 'operator-007',
          'name': 'operator',
          'display_name': null,
          'groups': [],
          'expires_at': 1_900_000_000,
          'operations': [
            {'operation_id': 'G', 'actions': actions},
            {'operation_id': 'L', 'actions': actions},
          ],
          'roster': roster,
          'stations': [],
        }),
        _ => throw StateError('unexpected request to $path'),
      }, 200);
    }),
  );
  await board.login('operator', 'secret');
  return board;
}

void main() {
  testWidgets('account pools show use, limits and tokens per Operation', (
    tester,
  ) async {
    final asked = <Uri>[];
    final board = await signedIn(asked);
    addTearDown(board.dispose);
    await tester.pumpWidget(
      OuterOfficeApp(board: board, desktopWindows: false),
    );
    await openPage(tester, 'Account Pools');
    await tester.pumpAndSettle();

    expect(asked.map((url) => url.path).toSet(), {
      '/v1/user/operations/G/pools',
      '/v1/user/operations/L/pools',
    }, reason: 'All Operations is the default');
    expect(find.text('All Operations'), findsOneWidget);
    expect(
      find.text('G'),
      findsWidgets,
      reason: 'G has accounts and names itself on their rows; L has none',
    );
    expect(find.text('Operation L'), findsNothing);
    expect(find.text('team/alpha'), findsOneWidget);
    expect(
      find.text('2/2 Runs · five hour 42.5% · 1200 tokens today'),
      findsOneWidget,
    );
    expect(find.text('Used by'), findsOneWidget);
    expect(find.text('Mission mission-1'), findsOneWidget);
    expect(
      find.textContaining(
        '0 Runs · five hour (opus) 100.0% · 0 tokens today · Limited, back in ',
      ),
      findsOneWidget,
      reason: 'a window names the models it covers',
    );
    expect(
      find.textContaining('Usage read '),
      findsOneWidget,
      reason: 'only the account whose usage was read says when',
    );
    expect(find.byType(LinearProgressIndicator), findsNWidgets(2));

    await tester.tap(find.byType(DropdownButton<String>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('L').last);
    await tester.pumpAndSettle();
    expect(asked.last.path, '/v1/user/operations/L/pools');
    expect(
      find.textContaining('No pool account serves this Operation.'),
      findsOneWidget,
    );
  });

  testWidgets(
    'the models each account may use show only to who reads the roster',
    (tester) async {
      final board = await signedIn(<Uri>[]);
      addTearDown(board.dispose);
      await tester.pumpWidget(
        OuterOfficeApp(board: board, desktopWindows: false),
      );
      await openPage(tester, 'Account Pools');
      await tester.pumpAndSettle();
      expect(find.text('Models by account'), findsNothing);

      final reader = await signedIn(<Uri>[], roster: const ['roster.read']);
      addTearDown(reader.dispose);
      await tester.pumpWidget(
        OuterOfficeApp(board: reader, desktopWindows: false),
      );
      await openPage(tester, 'Account Pools');
      await tester.pumpAndSettle();
      await tester.tap(find.text('Models by account'));
      await tester.pumpAndSettle();
      expect(find.text('team/alpha · claude · station-alpha'), findsOneWidget);
      expect(find.text('Models: opus (low, high), haiku'), findsOneWidget);
      expect(find.text('Efforts: low, high'), findsOneWidget);
      expect(
        find.text('Modes: Unknown: the handler could not ask'),
        findsOneWidget,
      );
      expect(
        find.text('Options: Not supported: this handler cannot be asked'),
        findsWidgets,
      );
      expect(
        find.text(
          'Sessions: Fix the leak (incomplete: the page limit was reached)',
        ),
        findsOneWidget,
      );
      expect(find.text('007/acp/- · acp · station-alpha'), findsOneWidget);
      expect(
        find.text('Models: Unknown: this handler has no way to list models'),
        findsOneWidget,
        reason: 'a handler that cannot list says unknown, never a guess',
      );
    },
  );

  testWidgets('account pools need pool.read', (tester) async {
    final asked = <Uri>[];
    final board = await signedIn(asked, actions: const ['mission.read']);
    addTearDown(board.dispose);
    await tester.pumpWidget(
      OuterOfficeApp(board: board, desktopWindows: false),
    );
    expect(await offersPage(tester, 'Account Pools'), isFalse);
    expect(asked, isEmpty);
  });
}
