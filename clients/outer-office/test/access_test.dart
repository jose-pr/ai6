import 'dart:convert';
import 'dart:io';

// Guatiao uses Flutter's Material controls.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' as flutter;
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/access/access_api.dart';
import 'package:outer_office/forms/form_host.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/routes/oo_route.dart';

import 'shell_navigation.dart';

const _chiefActions = [
  'access.manage',
  'access.read',
  'assistant.memory.admin',
  'mission.read',
  'pool.manage',
];

Map<String, Object?> _view({
  String revision = 'r1',
  List<String> delegable = const ['mission.read', 'pool.read'],
}) => {
  'revision': revision,
  'writable': true,
  'roles': [
    {
      'name': 'chief',
      'built_in': true,
      'editable': false,
      'actions': _chiefActions,
    },
    {
      'name': 'operator',
      'built_in': true,
      'editable': true,
      'actions': ['mission.read'],
    },
  ],
  'rules': [
    {'subject': 'group:ops', 'scope': 'operation:G', 'role': 'operator'},
  ],
  'delegable': {
    'actions': delegable,
    'default': true,
    'weakenings': <String>[],
  },
  'chief': {
    'stored': ['account:boss'],
    'host': ['account:root'],
  },
};

/// A board signed in with `global` actions on the policy and the accounts, and `operations`
/// as (id, actions); the gateway answers with `respond`.
MissionBoard board(
  List<http.Request> requests,
  List<String> global,
  http.Response Function(http.Request) respond, {
  List<(String, List<String>)> operations = const [],
  List<String> roster = const [],
}) {
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    pollInterval: null,
    client: MockClient((request) async {
      requests.add(request);
      final path = request.url.path;
      if (path.contains('/access') ||
          path.startsWith('/v1/user/accounts') ||
          path.startsWith('/v1/user/account-forms/') ||
          path.contains('/agent-role') ||
          path == '/v1/user/principals') {
        return respond(request);
      }
      return http.Response('[]', 200);
    }),
  );
  board.accessToken = 'token';
  board.loading = false;
  board.userSession = UserSessionSummary(
    personId: 'p-1',
    name: 'p-1',
    displayName: null,
    groups: const [],
    expiresAt: 1e12,
    operations: [
      for (final (id, actions) in operations)
        UserOperationAccess(operationId: id, actions: actions),
    ],
    roster: roster,
    globalActions: global,
  );
  return board;
}

Future<void> openAccess(WidgetTester tester, MissionBoard board) async {
  tester.view.physicalSize = const Size(1400, 1200);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  addTearDown(board.dispose);
  await tester.pumpWidget(OuterOfficeApp(board: board, desktopWindows: false));
  await openPage(tester, 'Access');
  await tester.pumpAndSettle();
}

http.Response json(Object? body, [int status = 200]) =>
    http.Response(jsonEncode(body), status);

final _forms = jsonDecode(
  File('assets/record_forms.json').readAsStringSync(),
) as Map<String, dynamic>;

Finder _field(String path) => find.byKey(ValueKey('form-field-$path'));

void main() {
  testWidgets('a field supplied by the role schema is rendered and saved', (
    tester,
  ) async {
    final requests = <http.Request>[];
    final controller = board(requests, ['access.read', 'access.manage'], (
      request,
    ) {
      if (request.url.path.endsWith('/forms/roles')) {
        final form = _forms['access_roles'] as Map<String, dynamic>;
        final schema = form['schema'] as Map<String, dynamic>;
        return json({
          ...form,
          'schema': {
            ...schema,
            'properties': {
              ...schema['properties'] as Map<String, dynamic>,
              'editor_note': {'type': 'string', 'title': 'Editor note'},
            },
          },
        });
      }
      if (request.method == 'PUT') return json({'revision': 'r2'});
      return json(_view());
    });
    await openAccess(tester, controller);
    await tester.tap(find.byTooltip('Edit operator'));
    await tester.pumpAndSettle();
    final note = find.byKey(const ValueKey('form-field-editor_note'));
    expect(note, findsOneWidget);
    await tester.enterText(note, 'Checked on Monday');
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    final write = requests.singleWhere((request) => request.method == 'PUT');
    expect(write.headers['if-match'], '"r1"');
    expect(jsonDecode(write.body), {
      'actions': ['mission.read'],
      'editor_note': 'Checked on Monday',
    });
  });

  test('the rail offers Access to whoever may read or manage something', () {
    final controller = board([], [
      'access.read',
      'access.manage',
      'account.manage',
    ], (_) => json({}));
    final auditor = board([], ['access.read'], (_) => json({}));
    final delegate = board(
      [],
      [],
      (_) => json({}),
      operations: [
        ('X', ['mission.read', 'access.read']),
      ],
    );
    final nobody = board(
      [],
      [],
      (_) => json({}),
      operations: [
        ('X', ['mission.read']),
      ],
      roster: ['roster.read'],
    );
    expect(controller.canOpenAccess, isTrue);
    expect(auditor.canOpenAccess, isTrue);
    expect(delegate.canOpenAccess, isTrue);
    expect(nobody.canOpenAccess, isFalse);
    for (final each in [controller, auditor, delegate, nobody]) {
      each.dispose();
    }
  });

  testWidgets(
    'a controller sees Access and may edit; an auditor sees it read-only',
    (tester) async {
      final controller = board([], [
        'access.read',
        'access.manage',
      ], (_) => json(_view()));
      await openAccess(tester, controller);
      expect(find.text('Roles'), findsOneWidget);
      expect(find.text('built in'), findsWidgets);
      expect(find.text('account:root'), findsOneWidget);
      expect(find.text(' (from ai6.cfg, fixed)'), findsOneWidget);
      expect(find.text('New role'), findsOneWidget);
      expect(find.byTooltip('Edit operator'), findsOneWidget);
      expect(
        find.byTooltip('Edit chief'),
        findsNothing,
        reason: 'chief is fixed',
      );
    },
  );

  testWidgets('an auditor reads and edits nothing', (tester) async {
    final auditor = board([], ['access.read'], (_) => json(_view()));
    await openAccess(tester, auditor);
    expect(find.text('Read only'), findsOneWidget);
    expect(find.text('New role'), findsNothing);
    expect(find.byTooltip('Edit operator'), findsNothing);
    expect(find.byTooltip('Delete operator'), findsNothing);
  });

  testWidgets(
    'the role editor greys what the person does not hold, with the reason',
    (tester) async {
      final requests = <http.Request>[];
      final controller = board(
        requests,
        ['access.read', 'access.manage', 'mission.read', 'pool.manage'],
        (request) {
          if (request.url.path.endsWith('/forms/roles')) {
            return json(_forms['access_roles']);
          }
          if (request.method == 'PUT') return json({'revision': 'r2'});
          return json(_view());
        },
      );
      await openAccess(tester, controller);
      await tester.tap(find.text('New role'));
      await tester.pumpAndSettle();
      Finder offer(String action) => find.ancestor(
        of: find.textContaining('$action ·'),
        matching: find.byType(flutter.ActionChip),
      );
      expect(offer('assistant.memory.admin'), findsOneWidget);
      final blocked = tester.widget<flutter.ActionChip>(
        offer('assistant.memory.admin'),
      );
      expect(blocked.onPressed, isNull);
      expect(
        blocked.tooltip,
        'You do not hold this action, so you cannot give it.',
      );
      final save = find.widgetWithText(FilledButton, 'Save');
      expect(tester.widget<FilledButton>(save).onPressed, isNull);
      await tester.tap(offer('pool.manage'));
      await tester.enterText(_field('name'), '  custom  ');
      await tester.pumpAndSettle();
      await tester.tap(save);
      await tester.pumpAndSettle();
      final write = requests.singleWhere((request) => request.method == 'PUT');
      expect(write.url.path, '/v1/user/access/roles/custom');
      expect(jsonDecode(write.body), {
        'actions': ['pool.manage'],
      });
    },
  );

  testWidgets("a delegate's Operation tab offers only actions within the cap", (
    tester,
  ) async {
    final requests = <http.Request>[];
    final delegate = board(
      requests,
      [],
      (_) => json({
        ..._view(),
        'roles': <Object>[],
        'delegable': ['mission.read', 'pool.read'],
      }),
      operations: [
        (
          'X',
          [
            'mission.read',
            'access.read',
            'access.manage',
            'approval.class',
            'pool.read',
          ],
        ),
      ],
    );
    expect(
      actionBlock(
        'approval.class',
        held: {'approval.class', 'mission.read'},
        operationScope: true,
        cap: {'mission.read'},
      ),
      contains('delegation cap'),
    );
    expect(
      actionBlock(
        'station.configure',
        held: {'station.configure'},
        operationScope: true,
        cap: {'station.configure'},
      ),
      contains('only Operation actions'),
    );
    expect(
      actionBlock(
        'mission.read',
        held: {'mission.read'},
        operationScope: true,
        cap: {'mission.read'},
      ),
      isNull,
    );
    await openAccess(tester, delegate);
    await tester.tap(find.text('Access').first);
    await tester.pumpAndSettle();
    expect(requests.any((r) => r.url.path == '/v1/user/access'), isFalse);
  });

  testWidgets('a rule looks up its subject and saves in list order', (
    tester,
  ) async {
    final requests = <http.Request>[];
    final controller = board(requests, ['access.read', 'access.manage'], (
      request,
    ) {
      final path = request.url.path;
      if (path.endsWith('/forms/rules')) return json(_forms['access_rules']);
      if (path.endsWith('/principals')) {
        return json({
          'groups': ['field agents'],
        });
      }
      if (request.method == 'PUT') return json({'revision': 'r2'});
      return json(_view());
    });
    await openAccess(tester, controller);
    await tester.tap(find.text('Rules'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Add rule'));
    await tester.pumpAndSettle();
    expect(_field('subject'), findsOneWidget);
    await tester.enterText(_field('subject'), 'field');
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    await tester.tap(find.text('field agents'));
    await tester.enterText(_field('scope'), '  operation:G  ');
    final propagate = _field('propagate');
    expect(tester.widget<flutter.SwitchListTile>(propagate).value, isTrue);
    await tester.tap(propagate);
    await tester.tap(find.widgetWithText(FilledButton, 'Add'));
    await tester.pumpAndSettle();
    expect(requests.where((request) => request.method == 'PUT'), isEmpty);
    await tester.tap(find.byTooltip('Move rule 2 up'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Save'));
    await tester.pumpAndSettle();
    final write = requests.singleWhere((request) => request.method == 'PUT');
    expect(write.headers['if-match'], '"r1"');
    expect(jsonDecode(write.body), {
      'rules': [
        {
          'subject': 'group:field agents',
          'scope': 'operation:G',
          'role': 'operator',
          'propagate': false,
        },
        {'subject': 'group:ops', 'scope': 'operation:G', 'role': 'operator'},
      ],
    });
  });

  testWidgets('the account dialogs create and change groups', (tester) async {
    final requests = <http.Request>[];
    final controller = board(requests, ['account.manage', 'access.manage'], (
      request,
    ) {
      final path = request.url.path;
      if (path == '/v1/user/account-forms/new') return json(_forms['accounts']);
      if (path == '/v1/user/account-forms/groups') {
        return json(_forms['account_groups']);
      }
      if (request.method == 'PUT') return json({});
      if (path.endsWith('/secret')) {
        return json({'secret': 'one-time-password'});
      }
      return json([
        {
          'name': 'ann',
          'groups': ['ops'],
          'disabled': false,
        },
      ]);
    });
    await openAccess(tester, controller);
    await tester.tap(find.text('New account'));
    await tester.pumpAndSettle();
    expect(_field('name'), findsOneWidget);
    await tester.enterText(_field('name'), '  ');
    await tester.tap(find.widgetWithText(FilledButton, 'Create'));
    await tester.pumpAndSettle();
    expect(requests.where((request) => request.method == 'PUT'), isEmpty);
    await tester.tap(find.text('New account'));
    await tester.pumpAndSettle();
    await tester.enterText(_field('name'), '  second  ');
    await tester.tap(find.widgetWithText(FilledButton, 'Create'));
    await tester.pumpAndSettle();
    expect(find.text('New password for second'), findsOneWidget);
    await tester.tap(find.text('Done'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Groups of ann'));
    await tester.pumpAndSettle();
    expect(
      tester.widget<flutter.TextField>(_field('groups')).controller!.text,
      'ops',
    );
    await tester.enterText(_field('groups'), ' ops, , readers ');
    await tester.tap(find.widgetWithText(FilledButton, 'Save'));
    await tester.pumpAndSettle();
    final writes = requests
        .where((request) => request.method == 'PUT')
        .toList();
    expect(writes.map((request) => request.url.path), [
      '/v1/user/accounts/second',
      '/v1/user/accounts/ann',
    ]);
    expect(jsonDecode(writes.first.body), {});
    expect(jsonDecode(writes.last.body), {
      'groups': ['ops', 'readers'],
    });
  });

  testWidgets('the Agent role form keeps its ID and validates before saving', (
    tester,
  ) async {
    final requests = <http.Request>[];
    final controller = board(
      requests,
      [],
      (request) {
        if (request.url.path.endsWith('/agent-role-form')) {
          return json(_forms['agent_roles']);
        }
        if (request.method == 'PUT') return http.Response('', 204);
        return json([
          {
            'id': 'reviewer',
            'purpose': 'Review work',
            'policy': 'Review carefully',
            'require_approval_before_done': true,
            'operation_override': true,
          },
        ]);
      },
      operations: [
        ('G', ['agent.read', 'agent.configure']),
      ],
    );
    addTearDown(controller.dispose);
    await tester.pumpWidget(
      MaterialApp(
        localizationsDelegates: const [flutterMaterialLocalizations],
        home: Scaffold(
          body: AgentRolesPage(
            board: controller,
            route: OoRoute.fromLocation(Uri.parse('/agents?tab=roles')),
            onRoute: (_) {},
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Edit reviewer'));
    await tester.pumpAndSettle();
    expect(_field('id'), findsOneWidget);
    expect(tester.widget<flutter.TextField>(_field('id')).enabled, isFalse);
    expect(
      find.text('The ID of an existing Agent role cannot be changed.'),
      findsOneWidget,
    );
    expect(_field('require_approval_before_done'), findsNothing);
    final save = find.widgetWithText(FilledButton, 'Save');
    await tester.enterText(_field('purpose'), ' ');
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(find.text('Required'), findsOneWidget);
    expect(requests.where((request) => request.method == 'PUT'), isEmpty);
    await tester.enterText(_field('purpose'), '  Review changes  ');
    await tester.tap(save);
    await tester.pumpAndSettle();
    final write = requests.singleWhere((request) => request.method == 'PUT');
    expect(write.url.path, '/v1/user/operations/G/agent-roles/reviewer');
    expect(jsonDecode(write.body), {
      'id': 'reviewer',
      'purpose': 'Review changes',
      'policy': 'Review carefully',
      'require_approval_before_done': true,
    });
  });

  testWidgets('a stale save shows the reload prompt and saves nothing', (
    tester,
  ) async {
    final requests = <http.Request>[];
    final controller = board(
      requests,
      ['access.read', 'access.manage'],
      (request) => request.method == 'GET'
          ? json(_view())
          : json({
              'error': 'the access policy changed since you read it; reload it',
            }, 409),
    );
    await openAccess(tester, controller);
    await tester.tap(find.byTooltip('Delete operator'));
    await tester.pumpAndSettle();
    expect(find.text('Reload'), findsOneWidget);
    final write = requests.firstWhere((r) => r.method == 'DELETE');
    expect(write.headers['if-match'], '"r1"');
    await tester.tap(find.text('Reload'));
    await tester.pumpAndSettle();
    expect(find.text('Reload'), findsNothing);
  });

  testWidgets(
    'a reset password is shown once and is gone when the dialog closes',
    (tester) async {
      final requests = <http.Request>[];
      final controller = board(requests, ['account.manage'], (request) {
        if (request.method == 'POST') {
          return json({'secret': 'n3w-s3cret'});
        }
        return json([
          {
            'name': 'ann',
            'groups': ['ops'],
            'disabled': false,
          },
        ]);
      });
      await openAccess(tester, controller);
      expect(find.text('ann'), findsOneWidget);
      await tester.tap(find.text('Reset password'));
      await tester.pumpAndSettle();
      expect(find.text('n3w-s3cret'), findsOneWidget);
      expect(find.text('Copy'), findsOneWidget);
      await tester.tap(find.text('Done'));
      await tester.pumpAndSettle();
      expect(find.text('n3w-s3cret'), findsNothing);
      expect(find.textContaining('n3w-s3cret'), findsNothing);
      expect(
        find.byTooltip('Groups of ann'),
        findsNothing,
        reason: 'groups need access.manage',
      );
    },
  );

  testWidgets('an account manager sees an account\'s pins and adds and removes '
      'them', (tester) async {
    const held =
        'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';
    const added =
        'spki-sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb';
    final pins = <String>[held];
    final matches = <Map<String, String>>[];
    final requests = <http.Request>[];
    final controller = board(requests, ['account.manage'], (request) {
      if (request.url.path.endsWith('/pins')) {
        if (request.method == 'POST') {
          final body = jsonDecode(request.body) as Map<String, dynamic>;
          pins.removeWhere((pin) => (body['remove'] as List).contains(pin));
          pins.addAll((body['add'] as List).cast<String>());
          matches.addAll(
            (body['match_add'] as List).cast<Map<String, String>>(),
          );
        }
        return json({'pins': pins, 'matches': matches, 'max_pins': 4});
      }
      return json([
        {'name': 'ann', 'groups': <String>[], 'disabled': false},
      ]);
    });
    await openAccess(tester, controller);
    await tester.tap(find.byTooltip('Certificate pins of ann'));
    await tester.pumpAndSettle();
    expect(find.text(held), findsOneWidget);
    expect(find.textContaining('1 of 4'), findsWidgets);
    await tester.enterText(find.widgetWithText(TextField, 'New pin'), added);
    await tester.tap(find.text('Add pin'));
    await tester.pumpAndSettle();
    expect(find.text(added), findsOneWidget);
    final post = requests.lastWhere((r) => r.method == 'POST');
    expect(jsonDecode(post.body)['add'], [added]);
    await tester.tap(find.byTooltip('Remove $held'));
    await tester.pumpAndSettle();
    expect(find.text(held), findsNothing);
    expect(pins, [added]);
  });
}
