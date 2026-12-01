import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/charges/charges_page.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/roster/roster_page.dart';
import 'package:outer_office/shell/oo_link.dart';
import 'package:outer_office/stations/station_hub.dart';
import 'package:outer_office/stations/station_pairing.dart';

import 'routes_test.dart' show browserBackTo, locations;

const _hq = 'station-control-01';
const _remote = 'station-remote-02';

/// The demo board opened at the web location [location], in a window [width] wide; [prepare]
/// changes the board first.
Future<List<MethodCall>> _open(
  WidgetTester tester,
  String location, {
  double width = 1400,
  void Function(MissionBoard board)? prepare,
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
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    demo: true,
    pollInterval: null,
  );
  addTearDown(board.dispose);
  prepare?.call(board);
  await tester.pumpWidget(OuterOfficeApp(board: board, desktopWindows: false));
  await tester.pumpAndSettle();
  return reported;
}

/// The label of the tab the hub shows.
String _shown(WidgetTester tester) {
  final bar = tester.widget<TabBar>(find.byType(TabBar));
  final tab = bar.tabs[bar.controller!.index] as Tab;
  return tab.text!;
}

StationSummary _station(Map<String, dynamic> config, {bool healthy = true}) =>
    StationSummary.fromJson({
      'station_id': 'worker',
      'healthy': healthy,
      'headquarters': false,
      'seen': 1000,
      'roles': ['execution'],
      'running': 0,
      'capacity': 2,
      'operations': <String>[],
      'config': config,
    });

AuditEntrySummary _refusal(String target, {String station = 'worker'}) =>
    AuditEntrySummary(
      id: 'a-$target',
      actor: 'station:$station',
      action: 'config.refused',
      operation: '',
      resource: 'station:$station',
      target: target,
      at: 900,
    );

Future<void> _pump(WidgetTester tester, Widget body) async {
  tester.view
    ..physicalSize = const Size(1000, 900)
    ..devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(home: Scaffold(body: body)));
  await tester.pumpAndSettle();
}

void main() {
  const tabs = {
    'overview': ('Overview', 'CONFIGURATION'),
    'theaters': ('Theaters', 'Theater build-box'),
    'charge': ('Charge', 'No charge keeps this area.'),
    'settings': ('Runtime settings', 'Execution'),
    'placement': ('Runs and placement', 'RUNS HERE'),
    'audit': ('Audit', null),
  };

  for (final MapEntry(:key, :value) in tabs.entries) {
    testWidgets('the $key tab of a Station deep-links', (tester) async {
      await _open(tester, '/stations?station_id=$_hq&tab=$key');
      expect(_shown(tester), value.$1);
      if (value.$2 case final marker?) {
        expect(find.text(marker), findsWidgets, reason: key);
      } else {
        expect(find.byKey(const ValueKey('filter-station_id')), findsOneWidget);
      }
    });
  }

  testWidgets('a tab pick is a history entry of its own and Back returns', (
    tester,
  ) async {
    final reported = await _open(tester, '/stations?station_id=$_hq');
    expect(_shown(tester), 'Overview');
    await tester.tap(find.widgetWithText(Tab, 'Charge'));
    await tester.pumpAndSettle();
    expect(locations(reported).last, (
      '/stations?station_id=$_hq&tab=charge',
      false,
    ));
    await tester.ensureVisible(find.widgetWithText(Tab, 'Audit'));
    await tester.tap(find.widgetWithText(Tab, 'Audit'));
    await tester.pumpAndSettle();
    expect(locations(reported).last, (
      '/stations?station_id=$_hq&tab=audit',
      false,
    ));
    await browserBackTo(tester, '/stations?station_id=$_hq&tab=charge');
    expect(_shown(tester), 'Charge');
  });

  testWidgets('an online Headquarters Station shows its chips', (tester) async {
    await _open(tester, '/stations?station_id=$_hq');
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('hub-online')),
        matching: find.text('Online'),
      ),
      findsOneWidget,
    );
    expect(find.byKey(const ValueKey('hub-hq')), findsOneWidget);
    expect(find.byKey(const ValueKey('hub-config')), findsNothing);
  });

  testWidgets('an offline Station shows Dark, with no Headquarters chip', (
    tester,
  ) async {
    await _open(tester, '/stations?station_id=$_remote');
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('hub-online')),
        matching: find.text('Dark'),
      ),
      findsOneWidget,
    );
    expect(find.byKey(const ValueKey('hub-hq')), findsNothing);
  });

  testWidgets('the config chip says refused, restart needed or the revision', (
    tester,
  ) async {
    for (final (config, label) in [
      (
        {
          'revision': '9',
          'refused': ['bad table'],
        },
        'Config refused',
      ),
      (
        {
          'revision': '9',
          'needs_restart': ['theaters'],
        },
        'Restart needed',
      ),
      ({'revision': '9'}, 'Config rev 9'),
    ]) {
      await _open(
        tester,
        '/stations?station_id=worker',
        prepare: (board) => board.stationBoard = StationBoardSummary(
          headquartersStation: 'worker',
          stations: [_station(config)],
        ),
      );
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('hub-config')),
          matching: find.text(label),
        ),
        findsOneWidget,
        reason: label,
      );
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('a refusal the Station no longer reports is labelled historical, '
      'one it reports is current', (tester) async {
    await _pump(
      tester,
      StationRefusals(
        station: _station({'revision': '9'}),
        history: [
          _refusal('roster revision 8: bad table'),
          _refusal('elsewhere', station: 'other'),
        ],
      ),
    );
    expect(
      find.textContaining('Historical: roster revision 8'),
      findsOneWidget,
    );
    expect(
      find.textContaining('A later revision was accepted (now 9)'),
      findsOneWidget,
    );
    expect(find.textContaining('elsewhere'), findsNothing);
    expect(find.textContaining('Refused now'), findsNothing);

    await _pump(
      tester,
      StationRefusals(
        station: _station({
          'revision': '9',
          'refused': ['roster revision 10: bad table'],
        }),
        history: [
          _refusal('roster revision 10: bad table'),
          _refusal('roster revision 8: older'),
        ],
      ),
    );
    expect(
      find.textContaining(
        'Refused now: roster revision 10: bad table It keeps revision 9.',
      ),
      findsOneWidget,
    );
    expect(find.textContaining('Historical: roster revision 10'), findsNothing);
    expect(
      find.textContaining('Historical: roster revision 8: older A newer'),
      findsOneWidget,
    );
  });

  testWidgets('at 1400 px the Stations and the hub are side by side; at 800 px '
      'the hub takes the page and a link to the Stations returns', (
    tester,
  ) async {
    await _open(tester, '/stations?station_id=$_hq');
    expect(find.byKey(const ValueKey('station-row-$_remote')), findsOneWidget);
    expect(find.text('Station $_hq'), findsWidgets);
    expect(find.byKey(const ValueKey('hub-id')), findsOneWidget);

    await _open(tester, '/stations?station_id=$_hq', width: 800);
    expect(find.byKey(const ValueKey('station-row-$_remote')), findsNothing);
    expect(find.byKey(const ValueKey('hub-id')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('crumb-Stations')));
    await tester.pumpAndSettle();
    expect(
      find.ancestor(of: find.text(_remote), matching: find.byType(OoLink)),
      findsOneWidget,
      reason: 'the Stations again, as cards',
    );
    expect(find.byKey(const ValueKey('hub-id')), findsNothing);
  });

  testWidgets('a Station card opens its hub, a new history entry', (
    tester,
  ) async {
    final reported = await _open(tester, '/stations');
    expect(find.byKey(const ValueKey('hub-id')), findsNothing);
    await tester.tap(
      find.ancestor(of: find.text(_remote), matching: find.byType(OoLink)),
    );
    await tester.pumpAndSettle();
    expect(locations(reported).last, ('/stations?station_id=$_remote', false));
    expect(find.byKey(const ValueKey('hub-id')), findsOneWidget);
  });

  testWidgets('beside a hub the Stations are one row each, and a row opens '
      'that Station on the same tab', (tester) async {
    final reported = await _open(tester, '/stations?station_id=$_hq&tab=audit');
    expect(
      find.ancestor(of: find.text(_remote), matching: find.byType(OoLink)),
      findsNothing,
      reason: 'a row, not a card',
    );
    await tester.tap(find.byKey(const ValueKey('station-row-$_remote')));
    await tester.pumpAndSettle();
    expect(locations(reported).last, (
      '/stations?station_id=$_remote&tab=audit',
      false,
    ));
    expect(_shown(tester), 'Audit');
  });

  testWidgets('a tab without a Station opens the Station that runs Missions '
      'for settings', (tester) async {
    await _open(tester, '/stations?tab=settings');
    expect(find.byKey(const ValueKey('hub-id')), findsOneWidget);
    expect(_shown(tester), 'Runtime settings');
  });

  testWidgets('a Station that is not on the board says so', (tester) async {
    await _open(tester, '/stations?station_id=gone');
    expect(find.text('Station gone is not on this board.'), findsOneWidget);
  });

  group('Overrides', () {
    final requests = <http.Request>[];

    MissionBoard board() {
      final board = MissionBoard(
        apiOrigin: Uri.parse('https://oo.example'),
        pollInterval: null,
        client: MockClient((request) async {
          requests.add(request);
          final path = request.url.path;
          if (path == '/v1/user/roster/theaters' && request.method == 'GET') {
            final own = request.url.queryParameters['station'] == 'worker';
            return http.Response(
              jsonEncode({
                'kind': 'theaters',
                'revision': '12',
                'writable': true,
                'records': own
                    ? [
                        {
                          'key': 'local',
                          'revision': '5',
                          'definition': {'access': 'local', 'limit': 2},
                        },
                      ]
                    : [
                        {
                          'key': 'local',
                          'revision': '1',
                          'definition': {'access': 'local', 'limit': 4},
                        },
                        {
                          'key': 'shared',
                          'revision': '1',
                          'definition': {'access': 'ssh'},
                        },
                      ],
              }),
              200,
            );
          }
          if (request.method == 'DELETE') {
            return http.Response(jsonEncode({'revision': '13'}), 200);
          }
          return http.Response('[]', 200);
        }),
      );
      board.accessToken = 'user-token';
      board.loading = false;
      board.userSession = const UserSessionSummary(
        personId: 'op',
        name: 'op',
        displayName: null,
        groups: [],
        expiresAt: 1e12,
        operations: [],
        config: {
          'theaters': ['config.read', 'config.manage'],
        },
      );
      addTearDown(board.dispose);
      return board;
    }

    setUp(requests.clear);

    test('rows say which records are global, overridden and only here', () {
      RosterRecords records(Map<String, Map<String, Object?>> byKey) =>
          RosterRecords(
            kind: 'theaters',
            revision: '1',
            writable: true,
            records: [
              for (final MapEntry(:key, :value) in byKey.entries)
                RosterRecord(key: key, definition: value.cast()),
            ],
          );
      final rows = stationRecordRows(
        'theaters',
        records({
          'a': {'x': 1},
          'b': {'x': 1},
        }),
        records({
          'b': {'x': 2},
          'c': {'y': 1},
        }),
      );
      expect(rows.map((row) => (row.key, row.state)), [
        ('a', StationRecordState.inherited),
        ('b', StationRecordState.overridden),
        ('c', StationRecordState.onlyHere),
      ]);
      expect(rows[1].diff, ['x: 1 -> 2']);
      expect(rows[2].diff, ['y: unset -> 1']);
    });

    testWidgets('the tab lists them, shows the diff and reverts one', (
      tester,
    ) async {
      await _pump(
        tester,
        StationOverrides(
          board: board(),
          stationId: 'worker',
          kinds: const ['theaters'],
        ),
      );
      expect(find.text('Overridden here'), findsOneWidget);
      expect(find.text('Global'), findsOneWidget);

      await tester.tap(
        find.byKey(const ValueKey('override-diff-theaters-local')),
      );
      await tester.pumpAndSettle();
      expect(find.text('limit: 4 -> 2'), findsOneWidget);
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();

      expect(
        find.byKey(const ValueKey('override-revert-theaters-shared')),
        findsNothing,
        reason: 'a record the Station does not override has nothing to revert',
      );
      await tester.tap(
        find.byKey(const ValueKey('override-revert-theaters-local')),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('override-revert-confirm')));
      await tester.pumpAndSettle();
      final delete = requests.singleWhere((r) => r.method == 'DELETE');
      expect(delete.url.path, '/v1/user/roster/theaters/local');
      expect(delete.url.queryParameters['station'], 'worker');
      expect(delete.headers['if-match'], '"5"');
    });
  });

  testWidgets('the charge tab draws the Station\'s charge', (tester) async {
    final board = MissionBoard(
      apiOrigin: Uri.parse('https://oo.example'),
      pollInterval: null,
      client: MockClient(
        (request) async => http.Response(
          jsonEncode(
            request.url.path == '/v1/user/charges'
                ? [
                    {
                      'scope': 'station:worker',
                      'agent': '007',
                      'route': {'handler': 'claude', 'model': 'opus'},
                      'configured': true,
                      'station': 'worker',
                      'held': true,
                      'last_wake': 1000.0,
                      'turns_last_hour': 1,
                      'can_converse': false,
                      'can_interrupt': false,
                    },
                  ]
                : [],
          ),
          200,
        ),
      ),
    );
    board.accessToken = 'user-token';
    board.loading = false;
    addTearDown(board.dispose);
    await _pump(tester, ChargeOfScope(board: board, scope: 'station:worker'));
    expect(find.textContaining("'s charge"), findsOneWidget);
    expect(find.byKey(const ValueKey('charge-tab-logbook')), findsOneWidget);
    await _pump(tester, ChargeOfScope(board: board, scope: 'station:other'));
    expect(find.text('No charge keeps this area.'), findsOneWidget);
  });

  testWidgets('a Theater that reports a weakened setting says so on the '
      'Theaters tab', (tester) async {
    await _open(
      tester,
      '/stations?station_id=worker&tab=theaters',
      prepare: (board) => board.stationBoard = StationBoardSummary(
        headquartersStation: 'worker',
        stations: [
          StationSummary.fromJson({
            'station_id': 'worker',
            'healthy': true,
            'headquarters': true,
            'seen': 1000,
            'roles': ['execution'],
            'running': 0,
            'capacity': 2,
            'operations': <String>[],
            'theaters': [
              {
                'id': 'box',
                'access': 'ssh',
                'agents': 'auto',
                'egress': 'direct',
                'weakened': ['existing wire format'],
                'settings_status': [
                  {
                    'class': 'configured',
                    'text': 'cables is set to optional (default required)',
                  },
                  {
                    'class': 'risk_status',
                    'text': 'SSH trusts the first host key',
                  },
                  {
                    'class': 'fallback',
                    'text': 'ambient credential on the Theater: shell login',
                  },
                ],
              },
            ],
          }),
        ],
      ),
    );
    expect(find.text('Settings that differ from the default'), findsOneWidget);
    expect(
      find.text('cables is set to optional (default required)'),
      findsOneWidget,
    );
    expect(
      find.widgetWithText(Chip, 'Risk status: SSH trusts the first host key'),
      findsOneWidget,
    );
    expect(
      find.text('Warning: ambient credential on the Theater: shell login'),
      findsOneWidget,
    );
  });

  testWidgets(
    'Station settings displays defaults, risk badges and fallback warnings',
    (tester) async {
      await _open(
        tester,
        '/stations?station_id=$_hq&tab=settings',
        prepare: (board) {
          board.stationBoard = StationBoardSummary(
            headquartersStation: _hq,
            stations: [
              StationSummary.fromJson({
                'station_id': _hq,
                'healthy': true,
                'headquarters': true,
                'seen': 1000,
                'roles': ['execution'],
                'running': 0,
                'capacity': 2,
                'operations': <String>[],
                'settings_status': [
                  {
                    'class': 'configured',
                    'text': 'invitation_uses is set to 8 (default 1)',
                  },
                  {
                    'class': 'risk_status',
                    'text': 'The Agent inherits the credential',
                  },
                  {
                    'class': 'fallback',
                    'text': 'Handler settings could not be applied',
                  },
                ],
              }),
            ],
          );
        },
      );
      expect(
        find.text('invitation_uses is set to 8 (default 1)'),
        findsOneWidget,
      );
      expect(
        find.widgetWithText(
          Chip,
          'Risk status: The Agent inherits the credential',
        ),
        findsOneWidget,
      );
      expect(
        find.text('Warning: Handler settings could not be applied'),
        findsOneWidget,
      );
    },
  );

  testWidgets('a Station that reports peers_weakened shows it in the hub', (
    tester,
  ) async {
    await _open(
      tester,
      '/stations?station_id=worker&tab=overview',
      prepare: (board) => board.stationBoard = StationBoardSummary(
        headquartersStation: 'worker',
        stations: [
          StationSummary.fromJson({
            'station_id': 'worker',
            'healthy': true,
            'headquarters': true,
            'seen': 1000,
            'roles': ['execution'],
            'running': 0,
            'capacity': 2,
            'operations': <String>[],
            'peers_weakened': ['station.peers.pin = true'],
          }),
        ],
      ),
    );
    expect(find.byKey(const ValueKey('hub-posture')), findsOneWidget);
    final chip = tester.widget<Tooltip>(
      find.ancestor(
        of: find.byKey(const ValueKey('hub-posture')),
        matching: find.byType(Tooltip),
      ),
    );
    expect(chip.message, contains('station.peers.pin = true'));
  });

  testWidgets(
    'pairing panel inspects a device-flow joiner, warns label is claimed, and approves it against a fake gateway',
    (tester) async {
      final calls = <(String, String)>[];
      final hqStation = StationSummary.fromJson({
        'station_id': 'hq',
        'healthy': true,
        'headquarters': true,
        'seen': 1000,
        'roles': ['control', 'execution'],
        'running': 0,
        'capacity': 4,
        'operations': <String>[],
        'peers_weakened': ['station.peers.pin = true'],
      });
      final board = MissionBoard(
        apiOrigin: Uri.parse('https://oo.example'),
        pollInterval: null,
        client: MockClient((request) async {
          calls.add((request.method, request.url.toString()));
          if (request.url.path == '/v1/user/stations/pairing' &&
              request.method == 'GET') {
            return http.Response(
              jsonEncode({
                'station_id': 'hq',
                'listening': true,
                'peer_id': 'sha256:hq11',
                'listen': '127.0.0.1:7443',
                'options': {
                  'invitation': true,
                  'device': true,
                  'pin': false,
                  'pin_attempts': 1,
                },
                'pin': null,
                'slots': <dynamic>[],
                'peers_weakened': ['station.peers.pin = true'],
              }),
              200,
            );
          }
          if (request.url.path == '/v1/user/stations/pairing/devices/inspect' &&
              request.method == 'POST') {
            expect(jsonDecode(request.body), {'code': 'JOINCODE'});
            return http.Response(
              jsonEncode({
                'station_id': 'hq',
                'id': 'sha256:joiner99',
                'source': '10.2.3.4:5678',
                'label': 'lab worker',
                'expires': 2000000000.0,
              }),
              200,
            );
          }
          if (request.url.path == '/v1/user/stations/pairing/devices/approve' &&
              request.method == 'POST') {
            expect(jsonDecode(request.body), {
              'code': 'JOINCODE',
              'expected_peer_id': 'sha256:joiner99',
            });
            return http.Response(
              jsonEncode({
                'station_id': 'hq',
                'id': 'sha256:joiner99',
                'source': '10.2.3.4:5678',
                'label': 'lab worker',
                'expires': 2000000000.0,
              }),
              200,
            );
          }
          return http.Response(jsonEncode({'error': 'unexpected'}), 404);
        }),
      );
      board.accessToken = 'user-token';
      board.loading = false;
      board.userSession = const UserSessionSummary(
        personId: 'person-op',
        name: 'Operator',
        displayName: 'Operator',
        groups: [],
        expiresAt: 0,
        operations: [],
        stations: [
          UserStationAccess(
            stationId: 'hq',
            actions: ['station.read', 'station.enroll'],
          ),
        ],
      );
      addTearDown(board.dispose);

      await _pump(
        tester,
        StationPairingPanel(board: board, station: hqStation),
      );
      expect(find.text('Listening on 127.0.0.1:7443'), findsOneWidget);
      expect(
        find.text('Risk status: station.peers.pin = true'),
        findsOneWidget,
      );

      await tester.enterText(
        find.byKey(const ValueKey('pairing-device-code-input')),
        'JOINCODE',
      );
      await tester.tap(
        find.byKey(const ValueKey('pairing-inspect-device-button')),
      );
      await tester.pumpAndSettle();

      expect(find.text('Joiner ID: sha256:joiner99'), findsOneWidget);
      expect(find.text('From: 10.2.3.4:5678'), findsOneWidget);
      expect(
        find.text(
          'Claimed label (unverified — the joiner\'s own word): lab worker',
        ),
        findsOneWidget,
      );

      final code = find.byKey(const ValueKey('pairing-device-code-input'));
      final inspect = find.byKey(
        const ValueKey('pairing-inspect-device-button'),
      );
      final approve = find.byKey(
        const ValueKey('pairing-approve-device-button'),
      );
      await tester.enterText(code, 'OTHER-CODE');
      await tester.pump();
      expect(approve, findsNothing);
      await tester.enterText(code, 'JOINCODE');
      await tester.tap(inspect);
      await tester.pumpAndSettle();
      await tester.tap(approve);
      await tester.pumpAndSettle();

      expect(find.text('Approved sha256:joiner99.'), findsOneWidget);
      expect(
        calls.any(
          (call) =>
              call.$1 == 'POST' &&
              call.$2.endsWith(
                '/v1/user/stations/pairing/devices/approve?station=hq',
              ),
        ),
        isTrue,
      );

      // Without station.enroll, the panel refuses to load pairing status.
      final blocked = MissionBoard(
        apiOrigin: Uri.parse('https://oo.example'),
        pollInterval: null,
      );
      blocked.accessToken = 'viewer-token';
      blocked.loading = false;
      blocked.userSession = const UserSessionSummary(
        personId: 'person-v',
        name: 'Viewer',
        displayName: 'Viewer',
        groups: [],
        expiresAt: 0,
        operations: [],
        stations: [
          UserStationAccess(stationId: 'hq', actions: ['station.read']),
        ],
      );
      addTearDown(blocked.dispose);
      await _pump(
        tester,
        StationPairingPanel(board: blocked, station: hqStation),
      );
      expect(
        find.text('Requires station.enroll on station:hq.'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'pairing panel clears invitation links and shown PINs on Refresh and at expiry',
    (tester) async {
      final hqStation = StationSummary.fromJson({
        'station_id': 'hq',
        'healthy': true,
        'headquarters': true,
        'seen': 1000,
        'roles': ['control', 'execution'],
        'running': 0,
        'capacity': 4,
        'operations': <String>[],
      });
      final board = MissionBoard(
        apiOrigin: Uri.parse('https://oo.example'),
        pollInterval: null,
        client: MockClient((request) async {
          final nowSecs = DateTime.now().millisecondsSinceEpoch / 1000.0;
          if (request.url.path == '/v1/user/stations/pairing' &&
              request.method == 'GET') {
            return http.Response(
              jsonEncode({
                'station_id': 'hq',
                'listening': true,
                'peer_id': 'sha256:hq11',
                'listen': '127.0.0.1:7443',
                'options': {
                  'invitation': true,
                  'device': true,
                  'pin': true,
                  'pin_attempts': 1,
                },
                'pin': null,
                'slots': <dynamic>[],
                'peers_weakened': <String>[],
              }),
              200,
            );
          }
          if (request.url.path == '/v1/user/stations/pairing/invite' &&
              request.method == 'POST') {
            return http.Response(
              jsonEncode({
                'station_id': 'hq',
                'id': 'inv-42',
                'link': 'ai6-join:sha256:hq11/SUPERSECRETINVITE@127.0.0.1:7443',
                'uses': 1,
                'valid_for': '5s',
                'expires': nowSecs + 5.0,
              }),
              200,
            );
          }
          if (request.url.path == '/v1/user/stations/pairing/pin' &&
              request.method == 'POST') {
            return http.Response(
              jsonEncode({
                'station_id': 'hq',
                'pin': '847291',
                'expires': nowSecs + 4.0,
                'pin_attempts': 1,
              }),
              200,
            );
          }
          return http.Response(jsonEncode({'error': 'unexpected'}), 404);
        }),
      );
      board.accessToken = 'user-token';
      board.loading = false;
      board.userSession = const UserSessionSummary(
        personId: 'person-op',
        name: 'Operator',
        displayName: 'Operator',
        groups: [],
        expiresAt: 0,
        operations: [],
        stations: [
          UserStationAccess(
            stationId: 'hq',
            actions: ['station.read', 'station.enroll'],
          ),
        ],
      );
      addTearDown(board.dispose);

      await _pump(
        tester,
        StationPairingPanel(board: board, station: hqStation),
      );

      // Mint invitation and show PIN, then press Refresh -> both secrets must clear.
      await tester.tap(find.text('Mint invitation link'));
      await tester.pumpAndSettle();
      await tester.ensureVisible(find.text('Show PIN'));
      await tester.tap(find.text('Show PIN'));
      await tester.pumpAndSettle();
      expect(
        find.text('ai6-join:sha256:hq11/SUPERSECRETINVITE@127.0.0.1:7443'),
        findsOneWidget,
      );
      expect(find.text('PIN: 847291 (1 attempts)'), findsOneWidget);

      await tester.ensureVisible(find.text('Refresh'));
      await tester.tap(find.text('Refresh'));
      await tester.pumpAndSettle();
      expect(
        find.text('ai6-join:sha256:hq11/SUPERSECRETINVITE@127.0.0.1:7443'),
        findsNothing,
      );
      expect(find.text('PIN: 847291 (1 attempts)'), findsNothing);

      // Mint invitation and show PIN again, then advance past expiry -> both secrets must clear.
      await tester.ensureVisible(find.text('Mint invitation link'));
      await tester.tap(find.text('Mint invitation link'));
      await tester.pumpAndSettle();
      await tester.ensureVisible(find.text('Show PIN'));
      await tester.tap(find.text('Show PIN'));
      await tester.pumpAndSettle();
      expect(
        find.text('ai6-join:sha256:hq11/SUPERSECRETINVITE@127.0.0.1:7443'),
        findsOneWidget,
      );
      expect(find.text('PIN: 847291 (1 attempts)'), findsOneWidget);

      await tester.pump(const Duration(seconds: 6));
      await tester.pumpAndSettle();
      expect(
        find.text('ai6-join:sha256:hq11/SUPERSECRETINVITE@127.0.0.1:7443'),
        findsNothing,
      );
      expect(find.text('PIN: 847291 (1 attempts)'), findsNothing);
    },
  );
}
