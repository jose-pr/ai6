import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/quartermaster/loadouts_page.dart';
import 'package:outer_office/quartermaster/mcp_servers_page.dart';
import 'package:outer_office/quartermaster/overlays_page.dart';
import 'package:outer_office/quartermaster/quartermaster_api.dart';
import 'package:outer_office/shell/oo_shell.dart';

import 'shell_navigation.dart';

/// A gateway of the Quartermaster's records that remembers what it was asked.
class FakeQuartermaster implements QuartermasterApi {
  FakeQuartermaster({
    this.manage = true,
    this.read = true,
    Map<String, List<QmRecord>>? records,
  }) : stored =
           records ??
           {
             'loadouts': [
               const QmRecord(
                 key: '007',
                 definition: {
                   'sandbox': 'tight',
                   'mcp': ['filesystem'],
                   'overlays': ['engineering'],
                   'secrets': ['registry-token'],
                 },
               ),
             ],
             'mcps': [
               const QmRecord(
                 key: 'filesystem',
                 definition: {
                   'command': ['serve-files', '--root', 'work'],
                   'deny': ['delete_file'],
                 },
               ),
             ],
             'overlays': [
               const QmRecord(
                 key: 'engineering',
                 definition: {
                   'source': 'git+https://example.invalid/engineering@main',
                   'pin': 'sha256:abc',
                 },
               ),
             ],
             'operations': [
               const QmRecord(
                 key: 'G',
                 definition: {
                   'overlays': ['engineering'],
                 },
               ),
             ],
           };

  final bool manage;
  final bool read;
  final Map<String, List<QmRecord>> stored;
  final calls = <String>[];
  Object? toolsAnswer;
  List<OverlayStore> stores = const [];

  @override
  bool canRead(String kind) => read;

  @override
  bool canManage(String kind) => manage;

  @override
  Future<List<QmRecord>> records(String kind) async {
    calls.add('records $kind');
    return stored[kind] ?? const [];
  }

  @override
  Future<bool> edit(BuildContext context, String kind, String? key) async {
    calls.add('edit $kind ${key ?? '(new)'}');
    return true;
  }

  @override
  Future<bool> remove(
    BuildContext context,
    String kind,
    QmRecord record,
  ) async {
    calls.add('remove $kind ${record.key}');
    if (record.key == 'held') {
      throw const QmRefused('a loadout still issues it');
    }
    return true;
  }

  @override
  Future<McpTools> listTools(String name) async {
    calls.add('tools $name');
    return switch (toolsAnswer) {
      final McpTools tools => tools,
      final String why => throw QmRefused(why),
      _ => throw StateError('no answer'),
    };
  }

  @override
  Future<List<OverlayStore>> overlayStores() async => stores;
}

Future<void> show(WidgetTester tester, Widget page) async {
  tester.view.physicalSize = const Size(1000, 1400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(home: Scaffold(body: page)));
  await tester.pumpAndSettle();
}

void main() {
  for (final (name, page) in <(String, Widget Function(QuartermasterApi))>[
    ('loadouts', (api) => LoadoutsPage(api: api)),
    ('MCP servers', (api) => McpServersPage(api: api)),
    ('overlays', (api) => OverlaysPage(api: api)),
  ]) {
    testWidgets('$name lay out on a phone with long names', (tester) async {
      final long = 'a-very-long-name-' * 6;
      final api = FakeQuartermaster(
        records: {
          for (final kind in ['loadouts', 'mcps', 'overlays', 'operations'])
            kind: [
              QmRecord(
                key: long,
                definition: {
                  'source': 'git+https://example.invalid/$long',
                  'command': [long, long],
                  'mcp': [long],
                  'overlays': [long],
                  'secrets': [long],
                },
              ),
            ],
        },
      );
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      await tester.pumpWidget(MaterialApp(home: Scaffold(body: page(api))));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.text(long), findsWidgets);
    });
  }

  test(
    'the rail has one Quartermaster group, with the account pools in it',
    () {
      expect(OoRailGroup.quartermaster.label, 'Quartermaster');
      expect(OoRailGroup.quartermaster.pages, [
        OoPage.loadouts,
        OoPage.overlays,
        OoPage.mcpServers,
        OoPage.pools,
        OoPage.sandboxes,
        OoPage.secrets,
      ]);
      expect(
        OoRailGroup.operationsAndPeople.pages,
        isNot(contains(OoPage.pools)),
      );
    },
  );

  group('loadouts', () {
    testWidgets('show what is issued, with secrets by name only', (
      tester,
    ) async {
      await show(tester, LoadoutsPage(api: FakeQuartermaster()));
      expect(find.text('007'), findsWidgets);
      expect(find.textContaining('tight'), findsOneWidget);
      expect(find.textContaining('filesystem'), findsOneWidget);
      expect(find.textContaining('registry-token'), findsOneWidget);
    });

    testWidgets('add, edit and remove go through the record editor', (
      tester,
    ) async {
      final api = FakeQuartermaster();
      await show(tester, LoadoutsPage(api: api));
      await tester.tap(find.text('Add loadout'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Edit 007'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Remove 007'));
      await tester.pumpAndSettle();
      expect(api.calls.where((call) => !call.startsWith('records')), [
        'edit loadouts (new)',
        'edit loadouts 007',
        'remove loadouts 007',
      ]);
      expect(
        api.calls.where((call) => call == 'records loadouts'),
        hasLength(4),
        reason: 'each saved change reads the list again',
      );
    });

    testWidgets('a reader without manage sees no way to change them', (
      tester,
    ) async {
      await show(tester, LoadoutsPage(api: FakeQuartermaster(manage: false)));
      expect(find.text('Add loadout'), findsNothing);
      expect(find.byTooltip('Edit 007'), findsNothing);
      expect(find.byTooltip('Remove 007'), findsNothing);
    });

    testWidgets('a person who may not read them is told so', (tester) async {
      final api = FakeQuartermaster(read: false);
      await show(tester, LoadoutsPage(api: api));
      expect(find.text('This account may not read the Loadouts.'), findsOne);
      expect(api.calls, isEmpty);
    });

    testWidgets('a refused removal shows the refusal', (tester) async {
      final api = FakeQuartermaster(
        records: {
          'loadouts': [const QmRecord(key: 'held', definition: {})],
        },
      );
      await show(tester, LoadoutsPage(api: api));
      await tester.tap(find.byTooltip('Remove held'));
      await tester.pumpAndSettle();
      expect(find.text('Refused: a loadout still issues it'), findsOne);
    });
  });

  group('MCP servers', () {
    testWidgets('show the command and which loadouts issue it', (tester) async {
      await show(tester, McpServersPage(api: FakeQuartermaster()));
      expect(find.textContaining('serve-files --root work'), findsOneWidget);
      expect(find.textContaining('delete_file'), findsOneWidget);
      expect(find.text('Issued by loadouts: 007'), findsOneWidget);
    });

    testWidgets('add, edit and remove go through the record editor', (
      tester,
    ) async {
      final api = FakeQuartermaster();
      await show(tester, McpServersPage(api: api));
      await tester.tap(find.text('Add MCP server'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Edit filesystem'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Remove filesystem'));
      await tester.pumpAndSettle();
      expect(api.calls.where((call) => !call.startsWith('records')), [
        'edit mcps (new)',
        'edit mcps filesystem',
        'remove mcps filesystem',
      ]);
    });

    testWidgets('List tools draws each tool as plain text', (tester) async {
      final api = FakeQuartermaster()
        ..toolsAnswer = const McpTools(
          server: 'filesystem',
          station: 'station-a',
          serverName: 'serve-files',
          serverVersion: '2.1',
          tools: [
            McpTool(
              name: 'read_file',
              description: 'Reads **one** file, see [docs](https://x.invalid)',
              inputSchema: {
                'type': 'object',
                'properties': {
                  'path': {'type': 'string'},
                },
              },
            ),
          ],
        );
      await show(tester, McpServersPage(api: api));
      await tester.tap(find.text('List tools'));
      await tester.pumpAndSettle();
      expect(api.calls, contains('tools filesystem'));
      expect(find.text('read_file'), findsOneWidget);
      expect(
        find.text('Reads **one** file, see [docs](https://x.invalid)'),
        findsOneWidget,
        reason: 'the server\'s words are data, never Markdown',
      );
      expect(find.textContaining('"path"'), findsOneWidget);
      expect(
        find.textContaining('1 tool from serve-files 2.1, listed on station-a'),
        findsOneWidget,
      );
    });

    testWidgets('a failure shows the reason, a refusal its words', (
      tester,
    ) async {
      final api = FakeQuartermaster()
        ..toolsAnswer = const McpTools(
          server: 'filesystem',
          tools: [],
          error: 'serve-files exited with status 2 before it answered',
        );
      await show(tester, McpServersPage(api: api));
      await tester.tap(find.text('List tools'));
      await tester.pumpAndSettle();
      expect(
        find.text(
          'Could not list: serve-files exited with status 2 before it answered',
        ),
        findsOneWidget,
      );
      api.toolsAnswer = 'listing tools needs config.read on config:mcps';
      await tester.tap(find.text('List tools'));
      await tester.pumpAndSettle();
      expect(
        find.text(
          'Could not list: listing tools needs config.read on config:mcps',
        ),
        findsOneWidget,
      );
    });
  });

  group('overlays', () {
    testWidgets('show who issues each and what each Station fetched', (
      tester,
    ) async {
      final api = FakeQuartermaster()
        ..stores = const [
          OverlayStore(
            station: 'station-a',
            overlays: [
              FetchedOverlay(
                name: 'engineering',
                digest: 'sha256:feed',
                commit: 'a1b2c3d',
                skills: ['plans'],
                hasBin: true,
              ),
            ],
          ),
        ];
      await show(tester, OverlaysPage(api: api));
      expect(find.text('Pin: sha256:abc'), findsOneWidget);
      expect(find.text('Issued by loadouts: 007'), findsOneWidget);
      expect(find.text('Issued by Operations: G'), findsOneWidget);
      expect(find.text('Skills: plans'), findsOneWidget);
      expect(find.text('Holds: bin/'), findsOneWidget);
      expect(
        find.text('Station station-a: sha256:feed at a1b2c3d'),
        findsOneWidget,
      );
    });

    testWidgets('say when no Station has fetched one', (tester) async {
      await show(tester, OverlaysPage(api: FakeQuartermaster()));
      expect(find.text('No Station has fetched it yet.'), findsOneWidget);
    });

    testWidgets('add, edit and remove go through the record editor', (
      tester,
    ) async {
      final api = FakeQuartermaster();
      await show(tester, OverlaysPage(api: api));
      await tester.tap(find.text('Add overlay'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Edit engineering'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Remove engineering'));
      await tester.pumpAndSettle();
      expect(api.calls.where((call) => !call.startsWith('records')), [
        'edit overlays (new)',
        'edit overlays engineering',
        'remove overlays engineering',
      ]);
    });
  });

  group('the board', () {
    MissionBoard board(
      List<http.Request> asked,
      http.Response Function(http.Request) answer, {
      Map<String, List<String>> config = const {
        'mcps': ['config.read'],
      },
    }) {
      final board = MissionBoard(
        apiOrigin: Uri.parse('https://oo.example'),
        pollInterval: null,
        client: MockClient((request) async {
          asked.add(request);
          return answer(request);
        }),
      );
      board.accessToken = 'operator-token';
      board.loading = false;
      board.userSession = UserSessionSummary(
        personId: 'operator-007',
        name: 'operator-007',
        displayName: null,
        groups: const [],
        expiresAt: 1e12,
        operations: const [],
        config: config,
      );
      return board;
    }

    test(
      'listMcpTools posts to the tools route and reads the answer',
      () async {
        final asked = <http.Request>[];
        final tools = await board(
          asked,
          (_) => http.Response(
            jsonEncode({
              'server': 'filesystem',
              'station_id': 'station-a',
              'at': 1.0,
              'server_info': {'name': 'serve-files', 'version': '2'},
              'tools': [
                {'name': 'read_file', 'description': 'd', 'input_schema': {}},
              ],
              'error': null,
            }),
            200,
          ),
        ).listMcpTools('filesystem');
        expect(asked.single.method, 'POST');
        expect(asked.single.url.path, '/v1/user/mcp/filesystem/tools');
        expect(tools.tools.single.name, 'read_file');
        expect(tools.serverVersion, '2');
      },
    );

    test('listMcpTools gives the gateway\'s words when it refuses', () async {
      final refused = board(
        [],
        (_) => http.Response(jsonEncode({'error': 'no Station answered'}), 504),
      ).listMcpTools('filesystem');
      await expectLater(
        refused,
        throwsA(
          isA<QmRefused>().having(
            (e) => e.message,
            'message',
            'no Station answered',
          ),
        ),
      );
    });

    test('loadOverlayStores reads each Station\'s overlays', () async {
      final stores = await board(
        [],
        (_) => http.Response(
          jsonEncode({
            'stations': [
              {
                'station': 'station-a',
                'overlays': [
                  {
                    'name': 'engineering',
                    'digest': 'sha256:feed',
                    'skills': ['plans'],
                    'has_bin': true,
                    'has_python': false,
                    'at': 1.0,
                  },
                ],
              },
            ],
          }),
          200,
        ),
      ).loadOverlayStores();
      expect(stores.single.overlays.single.hasBin, isTrue);
      expect(stores.single.overlays.single.commit, isNull);
    });

    testWidgets('the rail lists the pages the person may read, and opens one', (
      tester,
    ) async {
      final asked = <http.Request>[];
      final signedIn = board(asked, (request) {
        if (request.url.path == '/v1/user/roster/mcps') {
          return http.Response(
            jsonEncode({
              'kind': 'mcps',
              'revision': '3',
              'writable': true,
              'records': [
                {
                  'key': 'filesystem',
                  'definition': {
                    'command': ['serve-files'],
                  },
                },
              ],
            }),
            200,
          );
        }
        return http.Response('[]', 200);
      });
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(signedIn.dispose);
      await tester.pumpWidget(
        OuterOfficeApp(board: signedIn, desktopWindows: false),
      );
      await tester.pumpAndSettle();
      expect(navLabel('MCP Servers'), findsOneWidget);
      expect(navLabel('Loadouts'), findsNothing, reason: 'not readable');
      await openPage(tester, 'MCP Servers');
      await tester.pumpAndSettle();
      expect(find.text('filesystem'), findsWidgets);
      expect(find.text('List tools'), findsOneWidget);
      expect(find.text('Add MCP server'), findsNothing);
    });
  });
}
