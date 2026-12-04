import 'dart:async';
import 'dart:convert';

import 'package:coqui_acp_chat_ui/coqui_acp_chat_ui.dart' show Composer;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/assistant/assistant_controller.dart';
import 'package:outer_office/assistant/chat_layout.dart';
import 'package:outer_office/assistant/chat_region.dart';
import 'package:outer_office/assistant/demo_conversation.dart';
import 'package:outer_office/assistant/own_agent_chat.dart';
import 'package:outer_office/assistant/own_agent_page.dart';
import 'package:outer_office/forms/form_host.dart'
    show flutterMaterialLocalizations;
import 'package:outer_office/main.dart';
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/settings/oo_config.dart';
import 'package:outer_office/shell/oo_freshness.dart';
import 'package:outer_office/shell/oo_shell.dart';
import 'package:outer_office/theme/oo_tokens.dart';
import 'package:shared_preferences/shared_preferences.dart';

class _SilentChannel implements AssistantChannel {
  final _incoming = StreamController<String>();

  @override
  Stream<String> get incoming => _incoming.stream;

  @override
  void send(String frame) {}

  @override
  Future<void> close() => _incoming.close();
}

Map<String, Object?> _linkJson({
  required String id,
  required String label,
  required String peerId,
  required bool pending,
  required bool connected,
  bool tools = false,
  double createdAt = 1_800_000_000,
  double? confirmedAt,
  double? lastSeen,
  double? revokedAt,
}) => {
  'tools': tools,
  'link_id': id,
  'person_id': 'operator-007',
  'label': label,
  'peer_id': peerId,
  'created_at': createdAt,
  'pending': pending,
  'confirmed_at': confirmedAt,
  'last_seen': lastSeen,
  'revoked_at': revokedAt,
  'connected': connected,
};

class _FakeGateway {
  _FakeGateway({
    this.globalActions = const ['assistant.own_agent'],
    this.listStatus = 200,
    this.createStatus = 200,
    this.createError,
    List<Map<String, Object?>>? initialLinks,
  }) : links = List<Map<String, Object?>>.from(initialLinks ?? const []);

  final List<String> globalActions;
  int listStatus;
  int createStatus;
  String? createError;
  final List<Map<String, Object?>> links;
  final List<(String method, String path)> calls = [];
  int listCalls = 0;

  MockClient client() => MockClient((request) async {
    final path = request.url.path;
    calls.add((request.method, path));
    if (path == '/v1/auth/login') {
      return http.Response(jsonEncode({'token': 'user-token'}), 201);
    }
    if (path == '/v1/user/profile') {
      return http.Response(
        jsonEncode({
          'person_id': 'operator-007',
          'name': 'operator',
          'display_name': 'Operator 007',
          'groups': <String>[],
          'expires_at': 1_900_000_000,
          'operations': const [
            {
              'operation_id': 'G',
              'actions': ['mission.read'],
            },
          ],
          'stations': const <Object>[],
          'roster': const <String>[],
          'config': const <String, Object>{},
          'reports': const <String>[],
          'global_actions': globalActions,
          'moneypenny': true,
        }),
        200,
      );
    }
    if (path == '/v1/user/assistant/agent-links' && request.method == 'GET') {
      listCalls++;
      if (listStatus != 200) {
        return http.Response('refused', listStatus);
      }
      return http.Response(jsonEncode({'links': links}), 200);
    }
    if (path == '/v1/user/assistant/agent-links' && request.method == 'POST') {
      if (createStatus != 200) {
        return http.Response(createError ?? 'refused', createStatus);
      }
      final now = ooClock().millisecondsSinceEpoch / 1000;
      return http.Response(
        jsonEncode({
          'code': 'secret-one-time-code-xyz',
          'expires_at': now + 300,
          'gateway_peer_id': 'sha256:gw11223344',
        }),
        200,
      );
    }
    if (path.startsWith('/v1/user/assistant/agent-links/') &&
        path.endsWith('/confirm') &&
        request.method == 'POST') {
      final segments = request.url.pathSegments;
      final id = segments[segments.length - 2];
      final index = links.indexWhere((link) => link['link_id'] == id);
      if (index < 0) return http.Response('not found', 404);
      final updated = Map<String, Object?>.of(links[index])
        ..['pending'] = false
        ..['confirmed_at'] = ooClock().millisecondsSinceEpoch / 1000;
      links[index] = updated;
      return http.Response(jsonEncode(updated), 200);
    }
    if (path.startsWith('/v1/user/assistant/agent-links/') &&
        request.method == 'DELETE') {
      final id = request.url.pathSegments.last;
      final index = links.indexWhere((link) => link['link_id'] == id);
      if (index < 0) return http.Response('not found', 404);
      links[index] = Map<String, Object?>.of(links[index])
        ..['revoked_at'] = ooClock().millisecondsSinceEpoch / 1000
        ..['connected'] = false
        ..['tools'] = false;
      return http.Response(
        jsonEncode({
          'revoked': true,
          'link_id': id,
          'tokens_withdrawn': 0,
          'audited': true,
        }),
        200,
      );
    }
    return http.Response(switch (path) {
      '/v1/board' || '/v1/missions' || '/v1/user/audit' => '[]',
      '/v1/stations' => jsonEncode({
        'headquarters_station': null,
        'stations': const <Object>[],
      }),
      '/v1/user/attention' => jsonEncode({
        'checked_at': 1_800_000_000,
        'items': const <Object>[],
        'sources': const <Object>[],
      }),
      _ => '[]',
    }, 200);
  });
}

Future<MissionBoard> _signedInBoard(
  _FakeGateway gateway, {
  OoLimits limits = const OoLimits(),
}) async {
  SharedPreferences.setMockInitialValues({});
  final board = MissionBoard(
    apiOrigin: Uri.parse('https://oo.example'),
    pollInterval: null,
    limits: limits,
    assistantChannel: _SilentChannel.new,
    client: gateway.client(),
  );
  await board.login('operator', 'secret');
  return board;
}

Future<void> _pumpApp(
  WidgetTester tester,
  MissionBoard board, {
  Size size = const Size(1400, 900),
  String location = '/',
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  tester.binding.platformDispatcher.defaultRouteNameTestValue = location;
  addTearDown(tester.binding.platformDispatcher.clearDefaultRouteNameTestValue);
  await tester.pumpWidget(OuterOfficeApp(board: board, desktopWindows: false));
  await tester.pumpAndSettle();
}

List<String> _captureClipboard(WidgetTester tester) {
  final copied = <String>[];
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
    SystemChannels.platform,
    (call) async {
      if (call.method == 'Clipboard.setData') {
        copied.add((call.arguments as Map)['text'] as String);
      }
      return null;
    },
  );
  addTearDown(
    () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      null,
    ),
  );
  return copied;
}

void main() {
  ownAgentChatTests();

  testWidgets('without assistant.own_agent there is no menu entry', (
    tester,
  ) async {
    final gateway = _FakeGateway(globalActions: const []);
    final board = await _signedInBoard(gateway);
    addTearDown(board.dispose);
    await _pumpApp(tester, board);

    await tester.tap(find.byTooltip('Ask Moneypenny (Ctrl+Alt+I)'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Moneypenny menu'));
    await tester.pumpAndSettle();

    expect(find.text('Her memory of you'), findsOneWidget);
    expect(find.text('Your agents'), findsNothing);
  });

  testWidgets('with access, Moneypenny menu opens /own-agent and not in rail', (
    tester,
  ) async {
    final gateway = _FakeGateway();
    final board = await _signedInBoard(gateway);
    addTearDown(board.dispose);
    await _pumpApp(tester, board);

    expect(
      find.descendant(
        of: find.byType(OoRail),
        matching: find.text('Your agents'),
      ),
      findsNothing,
    );

    await tester.tap(find.byTooltip('Ask Moneypenny (Ctrl+Alt+I)'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Moneypenny menu'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Your agents'));
    await tester.pumpAndSettle();

    expect(find.byType(OwnAgentPage), findsOneWidget);
    expect(find.text('What AI6 enforces on your own agent'), findsOneWidget);
    // Connect an agent holds no field for a key, a URL or a password; the agents added by hand
    // have their own card.
    final connect = find.ancestor(
      of: find.byKey(const ValueKey('own-agent-connect')),
      matching: find.byType(Card),
    );
    expect(
      find.descendant(of: connect, matching: find.byType(TextField)),
      findsNothing,
    );
    expect(
      find.descendant(of: connect, matching: find.byType(TextFormField)),
      findsNothing,
    );
  });

  testWidgets(
    'Connect creates a code, shows expiry counting down and piped copy command without putting code on CLI',
    (tester) async {
      var now = DateTime.utc(2026, 12, 2, 12, 0, 0);
      final savedClock = ooClock;
      ooClock = () => now;
      addTearDown(() => ooClock = savedClock);

      final copied = _captureClipboard(tester);
      final gateway = _FakeGateway();
      final board = await _signedInBoard(gateway);
      addTearDown(board.dispose);
      await _pumpApp(tester, board, location: '/own-agent');

      // Plain-words explanation comes first, before Connect an agent and Your agents.
      final explainTop = tester
          .getTopLeft(find.text('What AI6 enforces on your own agent'))
          .dy;
      final connectTop = tester
          .getTopLeft(find.byKey(const ValueKey('own-agent-connect')))
          .dy;
      final listTop = tester.getTopLeft(find.text('Your agents').last).dy;
      expect(explainTop, lessThan(connectTop));
      expect(connectTop, lessThan(listTop));
      expect(find.textContaining('one-time secret'), findsOneWidget);
      expect(find.textContaining('claude-agent-acp'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('own-agent-connect')));
      await tester.pumpAndSettle();

      expect(find.text('secret-one-time-code-xyz'), findsOneWidget);
      expect(find.text('Expires in 5 min 0 s'), findsOneWidget);
      final displayedCommand =
          'ai6 theater dial --url wss://oo.example/v1/assistant/agent-link '
          '--peer sha256:gw11223344 --code - -- COMMAND';
      expect(find.text(displayedCommand), findsOneWidget);
      expect(
        find.text(
          'ai6 theater dial --url wss://oo.example/v1/assistant/agent-link '
          '--peer sha256:gw11223344 --code-file code.txt -- COMMAND',
        ),
        findsOneWidget,
      );

      // Expiry ticks down every second.
      now = now.add(const Duration(seconds: 7));
      await tester.pump(const Duration(seconds: 1));
      expect(find.text('Expires in 4 min 53 s'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('own-agent-copy-command')));
      await tester.pumpAndSettle();
      expect(copied, hasLength(1));
      expect(
        copied.single,
        contains("printf '%s' 'secret-one-time-code-xyz' | "),
      );
      expect(copied.single, contains('--code -'));
      expect(copied.single, isNot(contains('--code secret-one-time-code-xyz')));
    },
  );

  testWidgets(
    'lists two links with states, confirms pending link showing peer id, and disconnects behind confirmation',
    (tester) async {
      final now = DateTime.utc(2026, 12, 2, 12, 0, 0);
      final savedClock = ooClock;
      ooClock = () => now;
      addTearDown(() => ooClock = savedClock);
      final unixNow = now.millisecondsSinceEpoch / 1000;

      final gateway = _FakeGateway(
        initialLinks: [
          _linkJson(
            id: 'link-1',
            label: 'work-laptop',
            peerId: 'sha256:1111aaaa',
            pending: false,
            connected: true,
            tools: true,
            createdAt: unixNow - 600,
            confirmedAt: unixNow - 500,
            lastSeen: unixNow - 120,
          ),
          _linkJson(
            id: 'link-2',
            label: 'home-desktop',
            peerId: 'sha256:2222bbbb',
            pending: true,
            connected: false,
            tools: false,
            createdAt: unixNow - 180,
            lastSeen: unixNow - 60,
          ),
        ],
      );
      final board = await _signedInBoard(gateway);
      addTearDown(board.dispose);
      await _pumpApp(tester, board, location: '/own-agent');

      expect(find.text('work-laptop'), findsOneWidget);
      expect(find.text('sha256:1111aaaa'), findsOneWidget);
      expect(find.text('Connected'), findsOneWidget);
      expect(find.textContaining('Connected since'), findsOneWidget);

      expect(find.text('home-desktop'), findsOneWidget);
      expect(find.text('sha256:2222bbbb'), findsOneWidget);
      expect(find.text('Pending'), findsOneWidget);
      expect(find.text('Waiting'), findsOneWidget);
      expect(find.textContaining('Last seen'), findsOneWidget);

      // Only the pending link offers Confirm.
      expect(find.byKey(const ValueKey('confirm-link-link-1')), findsNothing);
      expect(find.byKey(const ValueKey('confirm-link-link-2')), findsOneWidget);

      // Cancel Confirm sends nothing.
      final confirmButton = find.byKey(const ValueKey('confirm-link-link-2'));
      await tester.ensureVisible(confirmButton);
      await tester.pumpAndSettle();
      await tester.tap(confirmButton);
      await tester.pumpAndSettle();
      expect(find.textContaining('Compare this peer ID'), findsOneWidget);
      expect(find.text('sha256:2222bbbb'), findsNWidgets(2));
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(gateway.calls.where((c) => c.$2.endsWith('/confirm')), isEmpty);

      // Confirm sends POST .../confirm and refreshes.
      await tester.ensureVisible(confirmButton);
      await tester.pumpAndSettle();
      await tester.tap(confirmButton);
      await tester.pumpAndSettle();
      await tester.tap(
        find.descendant(
          of: find.byType(AlertDialog),
          matching: find.text('Confirm'),
        ),
      );
      await tester.pumpAndSettle();
      expect(
        gateway.calls,
        contains(('POST', '/v1/user/assistant/agent-links/link-2/confirm')),
      );
      expect(find.byKey(const ValueKey('confirm-link-link-2')), findsNothing);

      // Cancel Disconnect sends nothing.
      final disconnectButton = find.byKey(
        const ValueKey('disconnect-link-link-1'),
      );
      await tester.ensureVisible(disconnectButton);
      await tester.pumpAndSettle();
      await tester.tap(disconnectButton);
      await tester.pumpAndSettle();
      expect(find.text('Disconnect work-laptop?'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(gateway.calls.where((c) => c.$1 == 'DELETE'), isEmpty);

      // Confirm Disconnect sends DELETE and shows Revoked.
      await tester.ensureVisible(disconnectButton);
      await tester.pumpAndSettle();
      await tester.tap(disconnectButton);
      await tester.pumpAndSettle();
      await tester.tap(
        find.descendant(
          of: find.byType(AlertDialog),
          matching: find.text('Disconnect'),
        ),
      );
      await tester.pumpAndSettle();
      expect(
        gateway.calls,
        contains(('DELETE', '/v1/user/assistant/agent-links/link-1')),
      );
      expect(find.text('Revoked'), findsOneWidget);
    },
  );

  testWidgets(
    'without assistant.own_agent, list and Disconnect still work while Connect and Confirm are hidden',
    (tester) async {
      final gateway = _FakeGateway(
        globalActions: const [],
        initialLinks: [
          _linkJson(
            id: 'link-p',
            label: 'pending-relay',
            peerId: 'sha256:9999',
            pending: true,
            connected: true,
          ),
        ],
      );
      final board = await _signedInBoard(gateway);
      addTearDown(board.dispose);
      await _pumpApp(tester, board, location: '/own-agent');

      expect(find.byType(OwnAgentPage), findsOneWidget);
      expect(find.text('pending-relay'), findsOneWidget);
      expect(find.byKey(const ValueKey('own-agent-connect')), findsNothing);
      expect(find.byKey(const ValueKey('confirm-link-link-p')), findsNothing);
      expect(
        find.byKey(const ValueKey('disconnect-link-link-p')),
        findsOneWidget,
      );

      await tester.tap(find.byKey(const ValueKey('disconnect-link-link-p')));
      await tester.pumpAndSettle();
      await tester.tap(
        find.descendant(
          of: find.byType(AlertDialog),
          matching: find.text('Disconnect'),
        ),
      );
      await tester.pumpAndSettle();
      expect(
        gateway.calls,
        contains(('DELETE', '/v1/user/assistant/agent-links/link-p')),
      );
    },
  );

  testWidgets('a 403 on the list hides the page', (tester) async {
    final gateway = _FakeGateway(listStatus: 403);
    final board = await _signedInBoard(gateway);
    addTearDown(board.dispose);
    await _pumpApp(tester, board, location: '/own-agent');

    expect(find.byType(OwnAgentPage), findsNothing);
    expect(find.text('Command overview'), findsOneWidget);
  });

  testWidgets('polls the links list at [refresh] slow', (tester) async {
    final gateway = _FakeGateway();
    final board = await _signedInBoard(
      gateway,
      limits: const OoLimits(
        refresh: RefreshSettings(slow: Duration(seconds: 15)),
      ),
    );
    addTearDown(board.dispose);
    await _pumpApp(tester, board, location: '/own-agent');

    expect(gateway.listCalls, 1);
    await tester.pump(const Duration(seconds: 15));
    await tester.pumpAndSettle();
    expect(gateway.listCalls, greaterThanOrEqualTo(2));
  });

  testWidgets('at 390 px the command wraps and copies cleanly', (tester) async {
    final copied = _captureClipboard(tester);
    final gateway = _FakeGateway(
      initialLinks: [
        _linkJson(
          id: 'link-1',
          label: 'phone-test',
          peerId: 'sha256:0123456789abcdef0123456789abcdef',
          pending: true,
          connected: false,
        ),
      ],
    );
    final board = await _signedInBoard(gateway);
    addTearDown(board.dispose);
    await _pumpApp(tester, board, size: const Size(390, 844));

    await tester.tap(find.byTooltip('Ask Moneypenny (Ctrl+Alt+I)'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Moneypenny menu'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Your agents'));
    await tester.pumpAndSettle();

    expect(find.byType(OwnAgentPage), findsOneWidget);
    final connect = find.byKey(const ValueKey('own-agent-connect'));
    await tester.ensureVisible(connect);
    await tester.pumpAndSettle();
    await tester.tap(connect);
    await tester.pumpAndSettle();

    final commandFinder = find.byKey(const ValueKey('own-agent-command'));
    expect(commandFinder, findsOneWidget);
    expect(tester.getSize(commandFinder).width, lessThanOrEqualTo(390));
    expect(tester.getSize(commandFinder).height, greaterThan(24));

    await tester.ensureVisible(
      find.byKey(const ValueKey('own-agent-copy-command')),
    );
    await tester.tap(find.byKey(const ValueKey('own-agent-copy-command')));
    await tester.pumpAndSettle();
    expect(
      copied.single,
      contains("printf '%s' 'secret-one-time-code-xyz' | "),
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets('semantics labels are present on controls and links', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    final gateway = _FakeGateway(
      initialLinks: [
        _linkJson(
          id: 'link-1',
          label: 'work-laptop',
          peerId: 'sha256:abcd',
          pending: true,
          connected: true,
        ),
      ],
    );
    final board = await _signedInBoard(gateway);
    addTearDown(board.dispose);
    await _pumpApp(tester, board, location: '/own-agent');

    expect(
      tester
          .getSemantics(find.byKey(const ValueKey('own-agent-connect')))
          .label,
      'Connect an agent',
    );
    await tester.tap(find.byKey(const ValueKey('own-agent-connect')));
    await tester.pumpAndSettle();

    expect(
      tester
          .getSemantics(find.byKey(const ValueKey('own-agent-connect')))
          .label,
      'Generate new code',
    );
    expect(find.bySemanticsLabel('Copy one-time code'), findsWidgets);
    expect(find.bySemanticsLabel('Copy relay command'), findsWidgets);
    expect(find.bySemanticsLabel('Copy code-file command'), findsWidgets);
    await tester.ensureVisible(find.byTooltip('Refresh links'));
    await tester.pumpAndSettle();
    expect(find.bySemanticsLabel('Refresh links'), findsWidgets);
    await tester.ensureVisible(
      find.byKey(const ValueKey('disconnect-link-link-1')),
    );
    await tester.pumpAndSettle();
    expect(find.bySemanticsLabel('Confirm work-laptop'), findsOneWidget);
    expect(find.bySemanticsLabel('Disconnect work-laptop'), findsOneWidget);
    expect(
      find.bySemanticsLabel(RegExp(r'Agent link work-laptop, Pending')),
      findsOneWidget,
    );
    semantics.dispose();
  });

  test('own-agent route parses and formats', () {
    final route = OoRoute.fromLocation(Uri.parse('/own-agent'));
    expect(route.page, OoPage.ownAgent);
    expect(route.toUri(), 'app:/own-agent');
  });

  testWidgets('a 409 refusal on create shows the gateway reason', (
    tester,
  ) async {
    final gateway = _FakeGateway(
      createStatus: 409,
      createError:
          'you hold 4 links to your own agents, and [assistant.own_agent] '
          'links_per_person allows 4; revoke one first',
    );
    final board = await _signedInBoard(gateway);
    addTearDown(board.dispose);
    await _pumpApp(tester, board, location: '/own-agent');

    await tester.tap(find.byKey(const ValueKey('own-agent-connect')));
    await tester.pumpAndSettle();

    expect(find.textContaining('links_per_person allows 4'), findsOneWidget);
  });
}

// Where she runs: the choice, the strip, the modes, a lost link and the permission card.

class _Chan implements AssistantChannel {
  final sent = <Map<String, Object?>>[];
  final _incoming = StreamController<String>();

  void answer(Map<String, Object?> frame) => _incoming.add(jsonEncode(frame));

  @override
  Stream<String> get incoming => _incoming.stream;

  @override
  void send(String frame) =>
      sent.add((jsonDecode(frame) as Map).cast<String, Object?>());

  @override
  Future<void> close() => _incoming.close();
}

class _Links implements OwnAgentApi {
  _Links(this.links);

  List<AgentLink> links;
  bool allowed = true;

  @override
  Uri get apiOrigin => Uri.parse('https://oo.example');

  @override
  bool get canOwnAgent => allowed;

  @override
  bool get visible => true;

  @override
  Future<List<AgentLink>> loadAgentLinks() async => links;

  @override
  Future<AgentLinkCode> createAgentLinkCode() => throw UnimplementedError();

  @override
  Future<AgentLink> confirmAgentLink(String linkId) =>
      throw UnimplementedError();

  @override
  Future<void> revokeAgentLink(String linkId) => throw UnimplementedError();
}

AgentLink _link(String id, String label, {bool connected = true}) => AgentLink(
  linkId: id,
  personId: 'operator-007',
  label: label,
  peerId: 'sha256:$id',
  createdAt: 1_800_000_000,
  pending: false,
  confirmedAt: 1_800_000_001,
  connected: connected,
  tools: connected,
);

const _modelOption = {
  'id': 'model',
  'name': 'Model',
  'category': 'model',
  'currentValue': 'fast',
  'options': [
    {'value': 'fast', 'name': 'Fast'},
    {'value': 'deep', 'name': 'Deep'},
  ],
};

const _effortOption = {
  'id': 'effort',
  'name': 'Effort',
  'category': 'thought_level',
  'currentValue': 'low',
  'options': [
    {'value': 'low', 'name': 'Low'},
    {'value': 'high', 'name': 'High'},
  ],
};

Map<String, Object?> _ready({
  bool ownAgent = true,
  String link = 'link-1',
  String? mode,
  String? linkStatus,
  List<Object> options = const [],
  List<Map<String, Object?>> entries = const [],
}) => {
  'type': 'ready',
  'conversation': 'conv-1',
  'busy': false,
  'entries': entries,
  if (ownAgent) ...{
    'runner': {'kind': 'own_agent', 'link_id': link},
    'link': ?linkStatus,
    'permission_mode': ?mode,
    'agent_options': {'config_options': options},
  },
};

const _stripLabel = 'work-laptop';

Future<({_Chan channel, MoneypennyChat chat, _Links api})> _pumpChat(
  WidgetTester tester, {
  ChatPlacement placement = ChatPlacement.side,
  List<AgentLink>? links,
  Size size = const Size(900, 1100),
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  final channel = _Chan();
  final api = _Links(links ?? [_link('link-1', _stripLabel)]);
  final chat = MoneypennyChat(
    controller: AssistantController(token: 't', connect: () => channel),
    ownAgents: OwnAgentLinks(api),
  );
  addTearDown(chat.dispose);
  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: const [flutterMaterialLocalizations],
      home: Scaffold(
        body: ChatPanel(
          chat: chat,
          placement: placement,
          inWindow: placement == ChatPlacement.away,
        ),
      ),
    ),
  );
  await tester.pump();
  return (channel: channel, chat: chat, api: api);
}

void ownAgentChatTests() {
  final stripText = ownAgentStripText(_stripLabel);

  group('where she runs', () {
    final restore = ooClock;
    tearDown(() => ooClock = restore);

    for (final placement in [
      ChatPlacement.side,
      ChatPlacement.sheet,
      ChatPlacement.fullScreen,
      ChatPlacement.centre,
      ChatPlacement.away,
    ]) {
      testWidgets('the strip shows in the ${placement.name} layout, with its '
          'words and label, and cannot be closed', (tester) async {
        final semantics = tester.ensureSemantics();
        final run = await _pumpChat(tester, placement: placement);
        run.channel.answer(_ready());
        await tester.pumpAndSettle();

        expect(find.text(stripText), findsOneWidget);
        expect(find.bySemanticsLabel('Warning: $stripText'), findsOneWidget);
        final strip = find.byKey(const ValueKey('own-agent-strip'));
        expect(
          find.descendant(of: strip, matching: find.byType(IconButton)),
          findsNothing,
        );
        expect(
          find.descendant(of: strip, matching: find.byType(TextButton)),
          findsNothing,
        );
        expect(
          find.descendant(
            of: strip,
            matching: find.byIcon(Icons.warning_amber_rounded),
          ),
          findsOneWidget,
        );
        // Neither Escape nor a tap on it takes it away.
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.tap(strip, warnIfMissed: false);
        await tester.pumpAndSettle();
        expect(find.text(stripText), findsOneWidget);
        semantics.dispose();
      });
    }

    testWidgets('the strip is in the warning tokens', (tester) async {
      final run = await _pumpChat(tester);
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      final tokens = OoTokens.of(tester.element(find.byType(ChatPanel)));
      final box = tester.widget<Container>(
        find.byKey(const ValueKey('own-agent-strip')),
      );
      final decoration = box.decoration! as BoxDecoration;
      expect((decoration.border! as Border).top.color, tokens.warning);
      final icon = tester.widget<Icon>(
        find.descendant(
          of: find.byKey(const ValueKey('own-agent-strip')),
          matching: find.byIcon(Icons.warning_amber_rounded),
        ),
      );
      expect(icon.color, tokens.warning);
    });

    testWidgets('a pool conversation shows none of it', (tester) async {
      final run = await _pumpChat(tester);
      run.channel.answer(_ready(ownAgent: false));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('own-agent-strip')), findsNothing);
      expect(find.byKey(const ValueKey('permission-modes')), findsNothing);
      expect(find.byKey(const ValueKey('lost-link')), findsNothing);
    });

    testWidgets('the strip fits a 390 px window', (tester) async {
      final run = await _pumpChat(tester, size: const Size(390, 844));
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      expect(find.text(stripText), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('the mode chooser defaults to Manual and sends the mode', (
      tester,
    ) async {
      final run = await _pumpChat(tester);
      run.channel.answer(_ready());
      await tester.pumpAndSettle();

      ChoiceChip chip(String mode) =>
          tester.widget<ChoiceChip>(find.byKey(ValueKey('mode-$mode')));
      expect(chip('manual').selected, isTrue);
      expect(chip('plan').selected, isFalse);
      expect(find.text('Manual'), findsOneWidget);
      expect(find.text('Plan'), findsOneWidget);
      expect(find.text('Auto'), findsOneWidget);
      expect(find.text('Full access'), findsOneWidget);
      expect(
        find.text(permissionModeMeaning(PermissionMode.manual)),
        findsOneWidget,
      );

      await tester.tap(find.byKey(const ValueKey('mode-plan')));
      await tester.pump();
      expect(run.channel.sent.last, {'type': 'set_mode', 'mode': 'plan'});
      run.channel.answer({
        'type': 'permission_mode',
        'permission_mode': 'plan',
      });
      await tester.pumpAndSettle();
      expect(chip('plan').selected, isTrue);
      expect(chip('manual').selected, isFalse);
    });

    testWidgets('Full access shows in warning tokens, with its meaning', (
      tester,
    ) async {
      final run = await _pumpChat(tester);
      run.channel.answer(_ready(mode: 'full_access'));
      await tester.pumpAndSettle();
      final tokens = OoTokens.of(tester.element(find.byType(ChatPanel)));
      final label = tester.widget<Text>(find.text('Full access'));
      expect(label.style?.color, tokens.warning);
      final meaning = tester.widget<Text>(
        find.byKey(const ValueKey('permission-mode-meaning')),
      );
      expect(meaning.data, permissionModeMeaning(PermissionMode.fullAccess));
      expect(meaning.style?.color, tokens.warning);
      final plan = tester.widget<Text>(find.text('Plan'));
      expect(plan.style?.color, isNot(tokens.warning));
    });

    testWidgets('model and effort pickers come from the agent and send the '
        'choice', (tester) async {
      final run = await _pumpChat(tester);
      run.channel.answer(_ready(options: [_modelOption, _effortOption]));
      await tester.pumpAndSettle();
      expect(find.text('Model:'), findsOneWidget);
      expect(find.text('Effort:'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('option-model')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Deep').last);
      await tester.pumpAndSettle();
      expect(run.channel.sent.last, {
        'type': 'set_config_option',
        'config_id': 'model',
        'value': 'deep',
      });

      await tester.tap(find.byKey(const ValueKey('option-effort')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('High').last);
      await tester.pumpAndSettle();
      expect(run.channel.sent.last, {
        'type': 'set_config_option',
        'config_id': 'effort',
        'value': 'high',
      });
    });

    testWidgets('a new conversation offers Pool and each connected agent, '
        'Pool by default, and sends runner', (tester) async {
      final run = await _pumpChat(
        tester,
        links: [
          _link('link-1', 'work-laptop'),
          _link('link-2', 'home-desktop'),
          _link('link-3', 'ci-box', connected: false),
        ],
      );
      run.channel.answer(_ready(ownAgent: false));
      await tester.pumpAndSettle();

      expect(
        tester
            .widget<ChoiceChip>(find.byKey(const ValueKey('runner-pool')))
            .selected,
        isTrue,
      );
      expect(find.byKey(const ValueKey('runner-link-1')), findsOneWidget);
      expect(find.byKey(const ValueKey('runner-link-2')), findsOneWidget);
      expect(find.byKey(const ValueKey('runner-link-3')), findsNothing);

      await tester.tap(find.byKey(const ValueKey('runner-link-2')));
      await tester.pump();
      expect(run.channel.sent.last, {
        'type': 'new',
        'runner': {'kind': 'own_agent', 'link_id': 'link-2'},
      });
    });

    testWidgets('the choice is not offered once the conversation has begun', (
      tester,
    ) async {
      final run = await _pumpChat(tester);
      run.channel.answer(
        _ready(
          ownAgent: false,
          entries: [
            {'role': 'person', 'text': 'hello', 'at': 1.0},
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('runner-choice')), findsNothing);
    });

    test('runner is sent in hello', () {
      final channel = _Chan();
      final controller = AssistantController(
        token: 't',
        connect: () => channel,
        initialRunner: const AssistantRunner.ownAgent('link-9'),
      )..open();
      expect(channel.sent.single['runner'], {
        'kind': 'own_agent',
        'link_id': 'link-9',
      });
      controller.dispose();
    });

    testWidgets('a lost link disables the composer and offers both buttons, '
        'and no way on Pool', (tester) async {
      final run = await _pumpChat(
        tester,
        links: [
          _link('link-1', 'work-laptop', connected: false),
          _link('link-2', 'home-desktop'),
        ],
      );
      run.channel.answer(
        _ready(
          entries: [
            {'role': 'person', 'text': 'hello', 'at': 1.0},
            {
              'role': 'error',
              'text': 'Your agent is not connected.',
              'at': 2.0,
            },
          ],
          linkStatus: 'lost',
        ),
      );
      await tester.pumpAndSettle();

      expect(tester.widget<Composer>(find.byType(Composer)).enabled, isFalse);
      expect(find.byKey(const ValueKey('lost-link')), findsOneWidget);
      expect(find.text('Reconnect instructions'), findsOneWidget);
      expect(find.text('Download'), findsOneWidget);
      expect(find.text('New conversation from this one'), findsOneWidget);
      expect(find.textContaining('continue'), findsNothing);
      expect(find.byKey(const ValueKey('runner-choice')), findsNothing);

      await tester.tap(find.text('Reconnect instructions'));
      await tester.pumpAndSettle();
      expect(find.text('Reconnect your agent'), findsOneWidget);
      await tester.tap(find.text('Done'));
      await tester.pumpAndSettle();

      await tester.tap(
        find.text('New conversation from this one'),
        warnIfMissed: false,
      );
      await tester.pumpAndSettle();
      expect(find.text('On Pool'), findsOneWidget);
      expect(find.text('On home-desktop'), findsOneWidget);
      await tester.tap(find.text('On home-desktop'));
      await tester.pumpAndSettle();
      expect(run.channel.sent.last, {
        'type': 'new',
        'runner': {'kind': 'own_agent', 'link_id': 'link-2'},
        'from': 'conv-1',
      });
    });

    testWidgets('the composer follows the gateway\'s link flag, not the '
        'notice, and comes back when it says connected', (tester) async {
      final run = await _pumpChat(
        tester,
        links: [_link('link-1', 'work-laptop', connected: false)],
      );
      run.channel.answer(_ready(linkStatus: 'lost'));
      await tester.pumpAndSettle();
      // Nothing in the transcript says so: the flag alone disables it.
      expect(tester.widget<Composer>(find.byType(Composer)).enabled, isFalse);
      expect(find.byKey(const ValueKey('lost-link')), findsOneWidget);

      run.channel.answer({'type': 'link', 'link': 'connected'});
      await tester.pumpAndSettle();
      expect(tester.widget<Composer>(find.byType(Composer)).enabled, isTrue);
      expect(find.byKey(const ValueKey('lost-link')), findsNothing);

      run.channel.answer({'type': 'link', 'link': 'lost'});
      await tester.pumpAndSettle();
      expect(tester.widget<Composer>(find.byType(Composer)).enabled, isFalse);
    });

    testWidgets('a connected flag keeps the composer on though the notice '
        'is the last entry', (tester) async {
      final run = await _pumpChat(
        tester,
        links: [_link('link-1', 'work-laptop', connected: false)],
      );
      run.channel.answer(
        _ready(
          entries: [
            {
              'role': 'error',
              'text': 'Your agent is not connected.',
              'at': 2.0,
            },
          ],
          linkStatus: 'connected',
        ),
      );
      await tester.pumpAndSettle();
      expect(tester.widget<Composer>(find.byType(Composer)).enabled, isTrue);
      expect(find.byKey(const ValueKey('lost-link')), findsNothing);
    });

    testWidgets('a pool conversation with the same notice is not a lost link', (
      tester,
    ) async {
      final run = await _pumpChat(tester);
      run.channel.answer(
        _ready(
          ownAgent: false,
          entries: [
            {
              'role': 'error',
              'text': 'Your agent is not connected.',
              'at': 2.0,
            },
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(tester.widget<Composer>(find.byType(Composer)).enabled, isTrue);
    });

    testWidgets('a Manual request shows its tool, the time left, and Allow '
        'once sends one answer', (tester) async {
      final now = DateTime.fromMillisecondsSinceEpoch(1_800_000_000 * 1000);
      ooClock = () => now;
      final run = await _pumpChat(tester);
      run.channel.answer(
        _ready(
          entries: [
            {
              'role': 'permission',
              'text': 'Run the tests',
              'at': 1_800_000_000.0 - 10,
              'data': {
                'id': 'p1',
                'title': 'Run the tests',
                'kind': 'execute',
                'input': 'cargo test',
                'status': 'pending',
                'allow_label': 'Allow once',
                'refuse_label': 'Refuse',
                'expires_at': 1_800_000_000.0 + 90,
              },
            },
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Run the tests'), findsOneWidget);
      expect(find.text('execute'), findsOneWidget);
      expect(find.text('cargo test'), findsOneWidget);
      expect(find.textContaining('Time left: 1:30'), findsOneWidget);

      await tester.tap(find.text('Allow once'));
      await tester.pump();
      expect(run.channel.sent.where((f) => f['type'] == 'permission'), [
        {'type': 'permission', 'request': 'p1', 'allow': true},
      ]);
      // A second press finds the buttons spent.
      await tester.tap(find.text('Allow once'), warnIfMissed: false);
      await tester.pump();
      expect(
        run.channel.sent.where((f) => f['type'] == 'permission').length,
        1,
      );

      run.channel.answer({
        'type': 'permission',
        'permission': {'id': 'p1', 'status': 'allowed'},
      });
      await tester.pumpAndSettle();
      expect(find.text('Allow once'), findsNothing);
      expect(find.text('Allowed'), findsOneWidget);
    });

    testWidgets('a request with no deadline from the gateway shows no time '
        'left of its own', (tester) async {
      ooClock = () => DateTime.fromMillisecondsSinceEpoch(1_800_000_000 * 1000);
      final run = await _pumpChat(tester);
      run.channel.answer(
        _ready(
          entries: [
            {
              'role': 'permission',
              'text': 'Run the tests',
              'at': 1_800_000_000.0 - 10,
              'data': {
                'id': 'p3',
                'title': 'Run the tests',
                'status': 'pending',
              },
            },
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Run the tests'), findsOneWidget);
      expect(find.byKey(const ValueKey('permission-time-left')), findsNothing);
      expect(find.text('Allow once'), findsOneWidget);
    });

    testWidgets('Refuse sends the refusal', (tester) async {
      ooClock = () => DateTime.fromMillisecondsSinceEpoch(1_800_000_000 * 1000);
      final run = await _pumpChat(tester);
      run.channel.answer(
        _ready(
          entries: [
            {
              'role': 'permission',
              'text': 'Delete a file',
              'at': 1_800_000_000.0,
              'data': {
                'id': 'p2',
                'title': 'Delete a file',
                'status': 'pending',
                'expires_at': 1_800_000_000.0 + 45,
              },
            },
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('Time left: 0:45'), findsOneWidget);
      await tester.tap(find.text('Refuse'));
      await tester.pump();
      expect(run.channel.sent.last, {
        'type': 'permission',
        'request': 'p2',
        'allow': false,
      });
    });

    testWidgets('a proposal from an agent says it came from outside AI6', (
      tester,
    ) async {
      final entry = {
        'role': 'proposal',
        'text': '',
        'at': 3.0,
        'data': {
          'id': 'prop-1',
          'status': 'pending',
          'summary': 'Raise capacity',
          'request': {'method': 'PUT', 'path': '/v1/x'},
          'needs': {'action': 'station.configure', 'on': 's1'},
        },
      };
      final run = await _pumpChat(tester);
      run.channel.answer(_ready(entries: [entry]));
      await tester.pumpAndSettle();
      expect(find.text('Proposed by your agent, outside AI6'), findsOneWidget);
      expect(find.text('Confirm'), findsOneWidget);
    });

    testWidgets('a pool proposal does not say it', (tester) async {
      final run = await _pumpChat(tester);
      run.channel.answer(
        _ready(
          ownAgent: false,
          entries: [
            {
              'role': 'proposal',
              'text': '',
              'at': 3.0,
              'data': {
                'id': 'prop-1',
                'status': 'pending',
                'summary': 'Raise capacity',
                'request': {'method': 'PUT', 'path': '/v1/x'},
                'needs': {'action': 'station.configure', 'on': 's1'},
              },
            },
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Proposed by your agent, outside AI6'), findsNothing);
    });

    testWidgets('the demo agent shows a sample proposal and request, '
        'labelled as samples', (tester) async {
      tester.view.physicalSize = const Size(900, 1400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final chat = MoneypennyChat(
        controller: AssistantController(
          token: 'demo',
          connect: DemoAssistantChannel.new,
          initialRunner: const AssistantRunner.ownAgent('demo-link-1'),
        ),
        ownAgents: OwnAgentLinks(_Links([_link('demo-link-1', 'work-laptop')])),
        label: demoConversationLabel,
      );
      addTearDown(chat.dispose);
      await tester.pumpWidget(
        MaterialApp(
          localizationsDelegates: const [flutterMaterialLocalizations],
          home: Scaffold(
            body: ChatPanel(chat: chat, placement: ChatPlacement.side),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text(demoConversationLabel), findsOneWidget);
      expect(
        find.textContaining('Sample: this agent is a stand-in'),
        findsOneWidget,
      );
      expect(
        find.textContaining('Sample: raise station-control-01'),
        findsOneWidget,
      );
      expect(find.text('Proposed by your agent, outside AI6'), findsOneWidget);
      expect(find.text(stripText), findsOneWidget);
      expect(find.text('Run the project tests'), findsOneWidget);
      expect(find.text('Allow once'), findsOneWidget);
    });
  });
}
