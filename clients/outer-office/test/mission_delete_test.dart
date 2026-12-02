import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart' show FilledButton;
import 'package:outer_office/main.dart';

/// The Mission's UID.
const uid = '019a1b2c-3d4e-7f00-8123-456789abcdef';
const runUid = '019a1b2c-3d4e-7f00-8123-000000000001';

/// The revision the gateway names for the Mission; a test moves it on.
class Revision {
  int value = 7;
}

/// A gateway that knows one Mission of Operation G in [state], with one ended Run, and deletes
/// either on request unless [refusal] is set; every request is kept in [requests].
MissionBoard gateway(
  List<http.Request> requests, {
  String state = 'failed',
  List<String> actions = const ['mission.read', 'mission.delete', 'run.delete'],
  String? refusal,
  Revision? revision,
}) {
  var deleted = false;
  final at = revision ?? Revision();
  return MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    pollInterval: null,
    client: MockClient((request) async {
      requests.add(request);
      final path = request.url.path;
      if (path == '/v1/auth/login') {
        return http.Response(jsonEncode({'token': 'user-token'}), 201);
      }
      if (request.method == 'DELETE') {
        if (refusal != null) {
          return http.Response(
            jsonEncode({'error': refusal}),
            409,
            headers: {'content-type': 'application/json'},
          );
        }
        final asked = request.url.queryParameters['if_revision'];
        if (asked != null && asked != '${at.value}') {
          return http.Response(
            jsonEncode({
              'error': 'the record has moved on to revision ${at.value}',
              'revision': at.value,
            }),
            409,
            headers: {'content-type': 'application/json'},
          );
        }
        if (path == '/v1/user/operations/G/missions/$uid') deleted = true;
        return http.Response(
          jsonEncode({
            'removed': {'briefs': 1},
          }),
          200,
          headers: {'content-type': 'application/json'},
        );
      }
      if (path == '/v1/operations/G/missions/$uid') {
        return http.Response(
          jsonEncode({
            'operation_id': 'G',
            'mission_id': uid,
            'handle': 'G-1',
            'runs': const [],
            'history': const [],
            'revision': at.value,
          }),
          200,
          headers: {'content-type': 'application/json'},
        );
      }
      if (path == '/v1/missions') {
        return http.Response(
          jsonEncode([
            if (!deleted)
              {
                'operation_id': 'G',
                'mission_id': uid,
                'handle': 'G-1',
                'runs': const [],
                'brief': null,
                'usage': null,
                'history': [
                  {
                    'number': 1,
                    'run_id': runUid,
                    'handle': 'G-1.1',
                    'station': 'hq',
                    'status': 'ended',
                  },
                ],
              },
          ]),
          200,
          headers: {'content-type': 'application/json'},
        );
      }
      return http.Response(
        switch (path) {
          '/v1/board' => jsonEncode([
            if (!deleted)
              {
                'operation_id': 'G',
                'mission_id': uid,
                'run_id': 'provider-id-1',
                'state': state,
                'sequence': 1,
                'updated_at': 100.0,
                'station_id': 'hq',
              },
          ]),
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
            ],
            'stations': [],
          }),
          _ => '[]',
        },
        200,
        headers: {'content-type': 'application/json'},
      );
    }),
  );
}

Future<void> openAt(
  WidgetTester tester,
  MissionBoard board,
  String location,
) async {
  tester.view.physicalSize = const Size(1400, 1000);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  tester.binding.platformDispatcher.defaultRouteNameTestValue = location;
  addTearDown(tester.binding.platformDispatcher.clearDefaultRouteNameTestValue);
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
    SystemChannels.navigation,
    (call) async => null,
  );
  addTearDown(
    () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.navigation,
      null,
    ),
  );
  await board.login('operator', 'secret');
  await tester.pumpWidget(OuterOfficeApp(board: board, desktopWindows: false));
  await tester.pumpAndSettle();
}

Iterable<http.Request> deletes(List<http.Request> requests) =>
    requests.where((request) => request.method == 'DELETE');

void main() {
  const where = '/missions?operation_id=G&mission_id=$uid';

  testWidgets('a settled Mission is deleted only after the confirmation, which '
      'says what goes', (tester) async {
    final requests = <http.Request>[];
    final board = gateway(requests);
    addTearDown(board.dispose);
    await openAt(tester, board, where);

    await tester.tap(find.text('Delete').first);
    await tester.pumpAndSettle();
    expect(find.text('Delete Mission G-1?'), findsOneWidget);
    expect(find.textContaining('and its 1 Run'), findsOneWidget);
    expect(find.textContaining('audit log keeps the record'), findsOneWidget);
    expect(deletes(requests), isEmpty, reason: 'nothing before Confirm');

    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(deletes(requests), isEmpty, reason: 'Cancel deletes nothing');

    await tester.tap(find.text('Delete').first);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(deletes(requests).map((request) => request.url.path), [
      '/v1/user/operations/G/missions/$uid',
    ]);
    expect(find.text('Delete Mission G-1?'), findsNothing);
    expect(
      deletes(requests).single.url.queryParameters['if_revision'],
      '7',
      reason: 'the delete names the revision the person was shown',
    );
    expect(
      find.text('Mission G-1'),
      findsNothing,
      reason: 'the page of a deleted Mission is left',
    );
  });

  testWidgets('a Mission changed by someone else after the confirmation opened '
      'is not deleted', (tester) async {
    final requests = <http.Request>[];
    final revision = Revision();
    final board = gateway(requests, revision: revision);
    addTearDown(board.dispose);
    await openAt(tester, board, where);
    await tester.tap(find.text('Delete').first);
    await tester.pumpAndSettle();
    revision.value = 8;
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(
      find.text('the record has moved on to revision 8'),
      findsOneWidget,
      reason: 'the gateway refused the stale revision in its own words',
    );
    expect(find.text('Delete Mission G-1?'), findsOneWidget);
    expect(deletes(requests).single.url.queryParameters['if_revision'], '7');
  });

  testWidgets('a refusal shows in the gateway\'s own words and keeps the '
      'dialog', (tester) async {
    final requests = <http.Request>[];
    final board = gateway(
      requests,
      refusal: 'the Mission\'s Run is still live',
    );
    addTearDown(board.dispose);
    await openAt(tester, board, where);
    await tester.tap(find.text('Delete').first);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(find.text('the Mission\'s Run is still live'), findsOneWidget);
    expect(find.text('Delete Mission G-1?'), findsOneWidget);
  });

  testWidgets('a Mission that is still working cannot be deleted', (
    tester,
  ) async {
    final requests = <http.Request>[];
    final board = gateway(requests, state: 'working');
    addTearDown(board.dispose);
    await openAt(tester, board, where);
    expect(
      find.byTooltip('Only a done or failed Mission can be deleted'),
      findsOneWidget,
    );
    await tester.tap(find.text('Delete').first, warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(find.byType(FilledButton), findsNothing);
    expect(deletes(requests), isEmpty);
  });

  testWidgets('without mission.delete the action shows what it needs', (
    tester,
  ) async {
    final requests = <http.Request>[];
    final board = gateway(requests, actions: const ['mission.read']);
    addTearDown(board.dispose);
    await openAt(tester, board, where);
    expect(
      find.byTooltip('Needs mission.delete in Operation G'),
      findsOneWidget,
    );
    await tester.tap(find.text('Delete').first, warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(deletes(requests), isEmpty);
  });

  testWidgets('an ended Run is deleted on its own, after a confirmation', (
    tester,
  ) async {
    final requests = <http.Request>[];
    final board = gateway(requests);
    addTearDown(board.dispose);
    await openAt(tester, board, '$where&tab=runs');
    await tester.tap(find.text('Delete Run'));
    await tester.pumpAndSettle();
    expect(deletes(requests), isEmpty, reason: 'nothing before Confirm');
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(deletes(requests).map((request) => request.url.path), [
      '/v1/user/runs/$runUid',
    ]);
  });
}
