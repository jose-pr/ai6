import 'dart:convert';
import 'dart:ui' show Size;

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart'
    show Dialog, Key, MaterialApp, Scaffold, Tab, TextField;
import 'package:outer_office/forms/form_host.dart'
    show flutterMaterialLocalizations;
import 'package:outer_office/green_ink/green_ink_page.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/shell/oo_shell.dart' show OoPage;

import 'shell_navigation.dart';

const requestId = 'green-ink-0123';
const classId = 'class-77';

Map<String, Object?> pendingRequest() => {
  'id': requestId,
  'operation': 'G',
  'mission': 'mission-007',
  'run': 'provider-id-007',
  'agent': '007',
  'scope': {'kind': 'push', 'target': 'origin:refs/heads/main'},
  'reason': 'The release branch passed review.',
  'requested_at': 1_798_000_000.0,
  'expires_at': 1_798_086_400.0,
};

Map<String, Object?> classAuthorization({Map<String, Object?>? revoked}) => {
  'id': classId,
  'operation': 'G',
  'kinds': ['push'],
  'target_pattern': 'origin:refs/heads/ai6/*',
  'agents': ['007'],
  'roles': <String>[],
  'clearance_min': 'field',
  'max_uses': 3,
  'uses': 1,
  'expires_at': 4_000_000_000.0,
  'signer': 'operator-m',
  'created_at': 1_798_000_000.0,
  'revoked': ?revoked,
};

/// A gateway with one request waiting for green ink in Operation G and one class
/// authorisation; every request is kept in [requests].
class FakeGreenInk {
  final requests = <http.Request>[];
  Map<String, Object?>? customRequest;
  bool decided = false;
  bool revoked = false;
  bool rearmed = false;

  /// Whether the Operation holds a rejected request and no expired one.
  bool rejection = false;

  /// Operations whose routes answer 503.
  final failing = <String>{};

  Map<String, Object?> _current() => customRequest ?? pendingRequest();

  http.Response answer(http.Request request) {
    final path = request.url.path;
    if (failing.contains(request.url.pathSegments[3])) {
      return http.Response('{"error":"down"}', 503);
    }
    if (path.endsWith('/green-ink')) {
      return http.Response(jsonEncode(decided ? [] : [_current()]), 200);
    }
    if (path.endsWith('/green-ink/questions')) {
      final current = _current();
      final list = (!decided && current['question'] == true)
          ? [current]
          : const <Object>[];
      return http.Response(jsonEncode(list), 200);
    }
    if (path.endsWith('/green-ink/sources')) {
      return http.Response(jsonEncode(const <Object>[]), 200);
    }
    if (path.endsWith('/green-ink/rejected')) {
      return http.Response(
        jsonEncode(
          rejection && !rearmed
              ? [
                  {
                    'request': _current(),
                    'decision': 'rejected',
                    'signer': 'operator-007',
                    'at': 1_798_086_400.0,
                    'note': 'no such tag',
                  },
                ]
              : [],
        ),
        200,
      );
    }
    if (path.endsWith('/green-ink/expired')) {
      return http.Response(
        jsonEncode(
          rearmed || rejection
              ? []
              : [
                  {
                    'request': _current(),
                    'decision': 'expired',
                    'signer': 'expiry',
                    'at': 1_798_086_400.0,
                  },
                ],
        ),
        200,
      );
    }
    if (path.endsWith('/rearm')) {
      rearmed = true;
      return http.Response(jsonEncode(_current()), 200);
    }
    if (path.endsWith('/rework')) {
      final body = jsonDecode(request.body) as Map<String, dynamic>;
      final updated = Map<String, Object?>.from(_current())
        ..['awaiting'] = 'agent'
        ..['thread'] = [
          ...(_current()['thread'] as List<dynamic>? ?? const []),
          {
            'at': 1_798_000_100.0,
            'by': 'operator-007',
            'kind': 'rework',
            'text': body['note'],
            'revision': _current()['revision'] ?? 1,
          },
        ];
      customRequest = updated;
      return http.Response(jsonEncode(updated), 200);
    }
    if (path.endsWith('/say')) {
      final body = jsonDecode(request.body) as Map<String, dynamic>;
      final updated = Map<String, Object?>.from(_current())
        ..['awaiting'] = 'agent'
        ..['thread'] = [
          ...(_current()['thread'] as List<dynamic>? ?? const []),
          {
            'at': 1_798_000_200.0,
            'by': 'operator-007',
            'kind': 'say',
            'text': body['text'],
            'revision': _current()['revision'] ?? 1,
          },
        ];
      customRequest = updated;
      return http.Response(jsonEncode(updated), 200);
    }
    if (path.endsWith('/approve') ||
        path.endsWith('/reject') ||
        path.endsWith('/answer')) {
      decided = true;
      return http.Response(jsonEncode({}), 200);
    }
    if (path.endsWith('/class-authorizations')) {
      return http.Response(
        jsonEncode([
          classAuthorization(
            revoked: revoked ? {'by': 'operator-007', 'at': 1.0} : null,
          ),
        ]),
        200,
      );
    }
    if (request.method == 'DELETE') {
      revoked = true;
      return http.Response(jsonEncode(classAuthorization()), 200);
    }
    throw StateError('unexpected request to $path');
  }
}

Future<MissionBoard> signedIn(
  FakeGreenInk gateway, {
  List<String> actions = const [
    'mission.read',
    'approval.decide',
    'approval.class',
  ],
  List<String> operations = const ['G'],
}) async {
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    pollInterval: null,
    client: MockClient((request) async {
      gateway.requests.add(request);
      final path = request.url.path;
      if (path == '/v1/auth/login') {
        return http.Response(jsonEncode({'token': 'user-token'}), 201);
      }
      expect(request.headers['authorization'], 'Bearer user-token');
      if (path.startsWith('/v1/user/operations/')) {
        return gateway.answer(request);
      }
      return http.Response(switch (path) {
        '/v1/board' => jsonEncode([
          {
            'operation_id': 'G',
            'mission_id': 'mission-007',
            'run_id': 'provider-id-007',
            'state': 'blocked',
            'reason': 'green-ink',
            'sequence': 3,
            'updated_at': 100.0,
          },
        ]),
        '/v1/missions' => '[]',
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
            for (final operation in operations)
              {'operation_id': operation, 'actions': actions},
          ],
          'stations': [],
        }),
        _ => throw StateError('unexpected request to $path'),
      }, 200);
    }),
  );
  await board.login('operator', 'secret');
  return board;
}

Future<void> openAdministration(WidgetTester tester, MissionBoard board) async {
  tester.view.physicalSize = const Size(1400, 1000);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(OuterOfficeApp(board: board, desktopWindows: false));
  await openPage(tester, 'Green Ink');
}

void main() {
  testWidgets('the board says a blocked Run waits for green ink', (
    tester,
  ) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(gateway);
    addTearDown(board.dispose);
    expect(board.runs.single.reason, 'green-ink');
    await tester.pumpWidget(
      OuterOfficeApp(board: board, desktopWindows: false),
    );
    await openPage(tester, 'Missions');
    await tester.pumpAndSettle();
    expect(find.text('BLOCKED · GREEN INK'), findsOneWidget);
  });

  testWidgets('an operator signs a step for a chosen time with a note', (
    tester,
  ) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(gateway);
    addTearDown(board.dispose);
    await openAdministration(tester, board);
    await tester.tap(find.widgetWithText(Tab, 'Inbox'));
    await tester.pumpAndSettle();

    expect(find.text('push · origin:refs/heads/main'), findsOneWidget);
    expect(find.text('Agent 007'), findsOneWidget);
    expect(find.text('Mission mission-007'), findsOneWidget);
    expect(find.textContaining('expires in '), findsOneWidget);
    expect(find.text('The release branch passed review.'), findsOneWidget);

    await tester.ensureVisible(find.text('Approve…'));
    await tester.tap(find.text('Approve…'));
    await tester.pumpAndSettle();
    expectNoBackdrop(find.byType(Dialog));
    expectNoBackdrop(find.byType(GreenInkPage));
    await tester.tap(find.text('1 hour'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('4 hours').last);
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'push only the tag');
    await tester.tap(find.text('Approve'));
    await tester.pumpAndSettle();

    final signed = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/approve'),
    );
    expect(
      signed.url.path,
      '/v1/user/operations/G/green-ink/$requestId/approve',
    );
    expect(jsonDecode(signed.body), {
      'expires_in_secs': 4 * 60 * 60,
      'note': 'push only the tag',
    });
    expect(find.text('Signed in green ink.'), findsOneWidget);
    expect(
      find.textContaining('No steps are waiting for green ink.'),
      findsOneWidget,
    );
  });

  testWidgets('the Expired tab lists what lapsed and re-arms it', (
    tester,
  ) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(gateway);
    addTearDown(board.dispose);
    await openAdministration(tester, board);
    await tester.tap(find.widgetWithText(Tab, 'Expired'));
    await tester.pumpAndSettle();

    expect(find.byType(ExpiredGreenInkPage), findsOneWidget);
    expect(find.text('push · origin:refs/heads/main'), findsOneWidget);
    expect(find.text('The release branch passed review.'), findsOneWidget);
    expect(find.textContaining('expired '), findsWidgets);

    await tester.tap(find.text('Re-arm…'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'back from leave');
    await tester.tap(find.text('Re-arm'));
    await tester.pumpAndSettle();

    final rearmed = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/rearm'),
    );
    expect(
      rearmed.url.path,
      '/v1/user/operations/G/green-ink/$requestId/rearm',
    );
    expect(jsonDecode(rearmed.body), {'note': 'back from leave'});
    expect(find.text('It is waiting for a decision again.'), findsOneWidget);
    expect(
      find.text('No step has expired without a decision.'),
      findsOneWidget,
    );
  });

  testWidgets('a rejected request is listed and reopened', (tester) async {
    final gateway = FakeGreenInk()..rejection = true;
    final board = await signedIn(gateway);
    addTearDown(board.dispose);
    await openAdministration(tester, board);
    await tester.tap(find.widgetWithText(Tab, 'Expired'));
    await tester.pumpAndSettle();

    expect(find.textContaining('A rejection stands'), findsOneWidget);
    expect(find.text('push · origin:refs/heads/main'), findsOneWidget);
    expect(find.textContaining('rejected '), findsWidgets);

    await tester.tap(find.text('Reopen'));
    await tester.pumpAndSettle();

    final reopened = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/rearm'),
    );
    expect(
      reopened.url.path,
      '/v1/user/operations/G/green-ink/$requestId/rearm',
    );
    expect(find.text('Reopen'), findsNothing);
    expect(find.textContaining('A rejection stands'), findsNothing);
  });

  testWidgets('All Operations is the inbox, each request signed in its own', (
    tester,
  ) async {
    final gateway = FakeGreenInk()..failing.add('L');
    final board = await signedIn(gateway, operations: const ['G', 'L']);
    addTearDown(board.dispose);
    await openAdministration(tester, board);
    await tester.tap(find.widgetWithText(Tab, 'Inbox'));
    await tester.pumpAndSettle();

    expect(find.text('All Operations'), findsOneWidget);
    expect(find.text('Operation G'), findsOneWidget);
    expect(find.textContaining('Operation L: '), findsOneWidget);
    await tester.ensureVisible(find.text('Approve…'));
    await tester.tap(find.text('Approve…'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Approve'));
    await tester.pumpAndSettle();
    expect(
      gateway.requests
          .singleWhere((request) => request.url.path.endsWith('/approve'))
          .url
          .path,
      '/v1/user/operations/G/green-ink/$requestId/approve',
    );
  });

  testWidgets('the inbox narrows by Mission from its menu, and widens again', (
    tester,
  ) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(gateway);
    addTearDown(board.dispose);
    await openAdministration(tester, board);
    await tester.tap(find.widgetWithText(Tab, 'Inbox'));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Add filter'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Mission'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('mission-007'));
    await tester.pumpAndSettle();
    expect(find.text('Mission: mission-007'), findsOneWidget);
    expect(find.text('push · origin:refs/heads/main'), findsOneWidget);

    await tester.tap(find.byTooltip('Remove this filter'));
    await tester.pumpAndSettle();
    expect(find.text('Mission: mission-007'), findsNothing);
    expect(find.text('push · origin:refs/heads/main'), findsOneWidget);
  });

  testWidgets('an operator rejects a step with a reason', (tester) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(
      gateway,
      actions: const ['mission.read', 'approval.decide'],
    );
    addTearDown(board.dispose);
    await openAdministration(tester, board);
    expect(find.text('Class authorisations'), findsNothing);

    await tester.tap(find.text('Reject…'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'not before the audit');
    await tester.tap(find.text('Reject'));
    await tester.pumpAndSettle();
    final refused = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/reject'),
    );
    expect(jsonDecode(refused.body), {'reason': 'not before the audit'});
  });

  testWidgets('class authorisations are listed and a live one is revoked', (
    tester,
  ) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(
      gateway,
      actions: const ['mission.read', 'approval.class'],
    );
    addTearDown(board.dispose);
    await openAdministration(tester, board);
    expect(find.text('Green ink'), findsNothing);

    expect(find.text('push · origin:refs/heads/ai6/*'), findsOneWidget);
    expect(find.textContaining('1/3 uses'), findsOneWidget);
    expect(find.textContaining('signed by operator-m'), findsOneWidget);
    await tester.tap(find.text('Revoke'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Revoke').last);
    await tester.pumpAndSettle();

    final revoke = gateway.requests.singleWhere(
      (request) => request.method == 'DELETE',
    );
    expect(
      revoke.url.path,
      '/v1/user/operations/G/class-authorizations/$classId',
    );
    expect(find.text('REVOKED'), findsOneWidget);
  });

  testWidgets('without approval permissions there is nothing to sign', (
    tester,
  ) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(gateway, actions: const ['mission.read']);
    addTearDown(board.dispose);
    expect(board.greenInkOperations, isEmpty);
    expect(board.classAuthorizationOperations, isEmpty);
    await tester.pumpWidget(
      OuterOfficeApp(board: board, desktopWindows: false),
    );
    await tester.pumpAndSettle();
    expect(await offersPage(tester, 'Green Ink'), isFalse);
    expect(
      gateway.requests.where(
        (request) => request.url.path.startsWith('/v1/user/operations/'),
      ),
      isEmpty,
    );
  });

  testWidgets('revisions show diff, rework and talk it over post to gateway', (
    tester,
  ) async {
    final gateway = FakeGreenInk()
      ..customRequest = {
        ...pendingRequest(),
        'scope': {'kind': 'push', 'target': 'origin:refs/heads/staging'},
        'reason': 'Push staging only after review.',
        'revision': 2,
        'earlier': [
          {
            'revision': 1,
            'target': 'origin:refs/heads/main',
            'reason': 'The release branch passed review.',
            'at': 1_798_000_000.0,
          },
        ],
        'thread': [
          {
            'at': 1_798_000_040.0,
            'by': 'operator-007',
            'kind': 'say',
            'text': 'Why main instead of staging?',
            'revision': 1,
          },
          {
            'at': 1_798_000_050.0,
            'by': '007',
            'kind': 'reply',
            'text': 'Staging is safer tonight.',
            'revision': 1,
          },
        ],
      };
    final board = await signedIn(
      gateway,
      actions: const ['mission.read', 'approval.decide'],
    );
    addTearDown(board.dispose);
    await openAdministration(tester, board);

    expect(find.text('Revision 2'), findsOneWidget);
    expect(find.text('Thread'), findsOneWidget);
    expect(find.text('Staging is safer tonight.'), findsOneWidget);

    await tester.tap(find.text('Show changes'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Changes from revision 1 to 2'), findsOneWidget);
    expect(find.text('- origin:refs/heads/main'), findsOneWidget);
    expect(find.text('+ origin:refs/heads/staging'), findsOneWidget);

    await tester.tap(find.text('Talk it over…'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'Check CI first.');
    await tester.tap(find.text('Send'));
    await tester.pumpAndSettle();

    final say = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/say'),
    );
    expect(jsonDecode(say.body), {'text': 'Check CI first.'});
    expect(find.text('Waiting for Agent'), findsOneWidget);
  });

  testWidgets('rework sends note back to the Agent', (tester) async {
    final gateway = FakeGreenInk();
    final board = await signedIn(
      gateway,
      actions: const ['mission.read', 'approval.decide'],
    );
    addTearDown(board.dispose);
    await openAdministration(tester, board);

    await tester.tap(find.text('Rework…'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'Narrow to staging branch');
    await tester.tap(find.text('Send back'));
    await tester.pumpAndSettle();

    final rework = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/rework'),
    );
    expect(jsonDecode(rework.body), {'note': 'Narrow to staging branch'});
    expect(find.text('Waiting for Agent'), findsOneWidget);
  });

  testWidgets('picking an offered option approves only that option', (
    tester,
  ) async {
    final gateway = FakeGreenInk()
      ..customRequest = {
        ...pendingRequest(),
        'options': [
          {
            'id': 'staging',
            'title': 'Push staging',
            'target': 'origin:refs/heads/staging',
            'detail': 'Safest choice',
          },
          {
            'id': 'main',
            'title': 'Push main',
            'target': 'origin:refs/heads/main',
          },
        ],
      };
    final board = await signedIn(
      gateway,
      actions: const ['mission.read', 'approval.decide'],
    );
    addTearDown(board.dispose);
    await openAdministration(tester, board);

    // Approve button stays disabled until an option is selected.
    await tester.ensureVisible(find.text('Approve…'));
    await tester.tap(find.text('Approve…'));
    await tester.pumpAndSettle();
    expect(find.byType(Dialog), findsNothing);

    await tester.tap(find.textContaining('Push staging'));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('Approve…'));
    await tester.tap(find.text('Approve…'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Approve'));
    await tester.pumpAndSettle();

    final signed = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/approve'),
    );
    expect(jsonDecode(signed.body), {
      'expires_in_secs': 3600,
      'option': 'staging',
    });
  });

  testWidgets(
    'ask_person form answers submit under mission.read without decide actions',
    (tester) async {
      final gateway = FakeGreenInk()
        ..customRequest = {
          ...pendingRequest(),
          'scope': {'kind': 'question', 'target': 'Deploy target'},
          'reason': 'Pick an environment before deploying.',
          'question': true,
          'title': 'Deploy target',
          'form': {
            'type': 'object',
            'required': ['env'],
            'properties': {
              'env': {
                'type': 'string',
                'title': 'Environment',
                'default': 'staging',
              },
            },
          },
        };
      final board = await signedIn(gateway, actions: const ['mission.read']);
      addTearDown(board.dispose);

      tester.view.physicalSize = const Size(1400, 1000);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      await tester.pumpWidget(
        MaterialApp(
          localizationsDelegates: const [flutterMaterialLocalizations],
          home: Scaffold(
            body: GreenInkPage(
              board: board,
              route: const OoRoute(OoPage.greenInk),
              onRoute: (_) {},
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Question · Deploy target'), findsOneWidget);
      expect(find.text('Submit answers'), findsOneWidget);
      expect(find.text('Approve…'), findsNothing);
      expect(find.text('Reject…'), findsNothing);
      expect(find.text('Rework…'), findsNothing);
      expect(find.text('Talk it over…'), findsNothing);

      await tester.enterText(
        find.byKey(const Key('form-field-env')),
        'production',
      );
      await tester.ensureVisible(find.text('Submit answers'));
      await tester.tap(find.text('Submit answers'));
      await tester.pumpAndSettle();

      final answered = gateway.requests.singleWhere(
        (request) => request.url.path.endsWith('/answer'),
      );
      expect(jsonDecode(answered.body), {
        'answers': {'env': 'production'},
      });
    },
  );

  testWidgets('approving a step with a form includes validated form answers', (
    tester,
  ) async {
    final gateway = FakeGreenInk()
      ..customRequest = {
        ...pendingRequest(),
        'form': {
          'type': 'object',
          'required': ['branch'],
          'properties': {
            'branch': {'type': 'string', 'title': 'Branch', 'default': 'main'},
          },
        },
      };
    final board = await signedIn(
      gateway,
      actions: const ['mission.read', 'approval.decide'],
    );
    addTearDown(board.dispose);
    await openAdministration(tester, board);

    await tester.ensureVisible(find.text('Approve…'));
    await tester.tap(find.text('Approve…'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Approve'));
    await tester.pumpAndSettle();

    final approved = gateway.requests.singleWhere(
      (request) => request.url.path.endsWith('/approve'),
    );
    expect(jsonDecode(approved.body), {
      'expires_in_secs': 3600,
      'answers': {'branch': 'main'},
    });
  });
}
