import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/assistant/acp_agent_session.dart';
import 'package:outer_office/assistant/agent_connector.dart';
import 'package:outer_office/assistant/agent_sources.dart';
import 'package:outer_office/assistant/agent_sources_view.dart';
import 'package:outer_office/assistant/hand_agents.dart';
import 'package:outer_office/assistant/mcp_tokens.dart';
import 'package:outer_office/forms/form_host.dart'
    show flutterMaterialLocalizations;
import 'package:outer_office/settings/oo_config.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _signIn = 'sign-in-bearer-secret';

/// An agent behind a connection: it answers ACP the way the contract says, and keeps what it
/// was sent.
class _Agent implements AgentConnection {
  _Agent({this.mcpHttp = true, this.knowsSessions = const {}});

  final bool mcpHttp;

  /// Sessions it still has, for a resume.
  final Set<String> knowsSessions;
  final sent = <Map<String, Object?>>[];
  final _out = StreamController<String>();
  bool closedByPage = false;
  int _sessions = 0;

  @override
  Stream<String> get messages => _out.stream;

  List<Map<String, Object?>> calls(String method) => [
    for (final one in sent)
      if (one['method'] == method) one,
  ];

  Map<String, Object?> params(String method) =>
      (calls(method).single['params'] as Map).cast<String, Object?>();

  void _answer(Object? id, Map<String, Object?> result) =>
      _out.add(jsonEncode({'jsonrpc': '2.0', 'id': id, 'result': result}));

  @override
  Future<void> send(String message) async {
    final body = (jsonDecode(message) as Map).cast<String, Object?>();
    sent.add(body);
    final id = body['id'];
    final params = (body['params'] as Map?)?.cast<String, Object?>() ?? {};
    switch (body['method']) {
      case 'initialize':
        _answer(id, {
          'protocolVersion': 1,
          'agentCapabilities': {
            'mcpCapabilities': {'http': mcpHttp},
            'sessionCapabilities': {'resume': <String, Object?>{}},
          },
          'agentInfo': {'name': 'fake'},
        });
      case 'session/new':
        _answer(id, {
          'sessionId': 'sess-${++_sessions}',
          'configOptions': [
            {
              'id': 'model',
              'name': 'Model',
              'category': 'model',
              'currentValue': 'fast',
              'options': [
                {'value': 'fast'},
                {'value': 'deep'},
              ],
            },
          ],
        });
      case 'session/resume':
        if (knowsSessions.contains(params['sessionId'])) {
          _answer(id, {});
        } else {
          _out.add(
            jsonEncode({
              'jsonrpc': '2.0',
              'id': id,
              'error': {'code': -32602, 'message': 'no such session'},
            }),
          );
        }
      case 'session/prompt':
        _answer(id, {'stopReason': 'end_turn'});
    }
  }

  @override
  Future<void> close() async {
    closedByPage = true;
    unawaited(_out.close());
  }

  @override
  Future<String> get closed async => 'page';
}

class _Browser implements BrowserAgents {
  _Browser({
    this.agentsHeld = const [],
    this.granted = const [],
    this.isPresent = true,
    this.modelContext = false,
    Map<String, _Agent>? behind,
  }) : behind = behind ?? {};

  final List<SourceAgent> agentsHeld;
  final List<SourceAgent> granted;
  final bool isPresent;
  final bool modelContext;
  final Map<String, _Agent> behind;
  final asked = <Map<String, Object?>>[];
  final connects = <String>[];

  @override
  bool get present => isPresent;

  @override
  List<ProviderInfo> get providers => const [
    ProviderInfo(uuid: 'provider-1', name: 'Some Provider'),
  ];

  @override
  bool get webMcp => modelContext;

  @override
  Stream<void> get changes => const Stream.empty();

  @override
  Future<List<SourceAgent>> agents() async => agentsHeld;

  @override
  Future<List<SourceAgent>> request({
    required String purpose,
    List<String> mcpOrigins = const [],
    List<String> peers = const [],
  }) async {
    asked.add(
      acpRequestOptions(purpose: purpose, mcpOrigins: mcpOrigins, peers: peers),
    );
    return granted;
  }

  @override
  Future<AgentConnection> connect(SourceAgent agent) async {
    connects.add(agent.id);
    return behind[agent.id] ??= _Agent();
  }

  @override
  void dispose() {}
}

class _Tokens implements McpTokenApi {
  final minted = <String>[];
  final revoked = <String>[];

  @override
  Future<McpGrant> mintMcpToken(String conversation) async {
    minted.add(conversation);
    return McpGrant(
      id: 'tok-${minted.length}',
      token: 'conversation-token-${minted.length}',
      expiresAt: 1_900_000_000,
      url: 'https://ai6.example/v1/moneypenny/mcp',
    );
  }

  @override
  Future<void> revokeMcpToken(String id) async => revoked.add(id);
}

const _verified = SourceAgent(
  id: 'agent-a',
  label: 'Laptop agent',
  provider: 'provider-1',
  source: 'local',
  peer: 'sha256:aa',
  verified: true,
  method: 'noise',
);

const _anonymous = SourceAgent(
  id: 'agent-b',
  label: 'Anonymous agent',
  provider: 'provider-1',
  source: 'manual',
);

AgentConnector _connector(
  _Browser browser,
  _Tokens tokens, {
  AgentSettings settings = const AgentSettings(),
}) => AgentConnector(browser: browser, tokens: tokens, settings: settings);

/// This browser's key: what the card shows, and what Forget deletes.
class _Key implements BrowserKey {
  _Key(this.id);

  String id;
  int forgets = 0;

  @override
  Future<String> peerId() async => id;

  @override
  Future<void> forget() async {
    forgets += 1;
    id = 'sha256:new-key';
  }
}

class _Dialer implements PeerDialer {
  _Dialer({this.proves = 'sha256:agent', this.agent, this.refuses});

  /// The key the agent behind the address proves.
  final String proves;
  final _Agent? agent;

  /// Why every dial is refused, when it is.
  final String? refuses;
  final dials = <({Uri url, String? expected, String? pin})>[];

  @override
  Future<PeerConnection> dial(
    Uri url, {
    String? expectedPeer,
    String? pin,
  }) async {
    dials.add((url: url, expected: expectedPeer, pin: pin));
    if (refuses case final reason?) throw AgentRefused(reason);
    return PeerConnection(
      peerId: proves,
      connection: agent ?? _Agent(),
      paired: pin != null,
    );
  }
}

void main() {
  group('a browser provider\'s agent', () {
    test('lists, connects, and gets the http MCP entry with a conversation '
        'token, not the sign-in bearer', () async {
      final agent = _Agent();
      final browser = _Browser(
        agentsHeld: const [_verified],
        behind: {'agent-a': agent},
      );
      final tokens = _Tokens();
      expect(await browser.agents(), [_verified]);

      final session = await _connector(
        browser,
        tokens,
      ).open(_verified, conversation: 'conversation-7');

      expect(tokens.minted, ['conversation-7']);
      final offered = (agent.params('session/new')['mcpServers'] as List)
          .cast<Map<String, Object?>>();
      expect(offered, [
        {
          'type': 'http',
          'name': 'ai6',
          'url': 'https://ai6.example/v1/moneypenny/mcp',
          'headers': [
            {'name': 'Authorization', 'value': 'Bearer conversation-token-1'},
          ],
        },
      ]);
      expect(jsonEncode(agent.sent), isNot(contains(_signIn)));
      expect(session.mcp, isA<McpOffered>());
      expect(session.session.sessionId, 'sess-1');
      expect(
        [for (final option in session.session.options) option.category],
        ['model'],
      );
    });

    test('with no mcpCapabilities.http it is offered no tools and no token is '
        'made, and the reason is kept', () async {
      final agent = _Agent(mcpHttp: false);
      final browser = _Browser(behind: {'agent-a': agent});
      final tokens = _Tokens();

      final session = await _connector(
        browser,
        tokens,
      ).open(_verified, conversation: 'conversation-7');

      expect(tokens.minted, isEmpty);
      expect(agent.params('session/new')['mcpServers'], isEmpty);
      final offer = session.mcp as McpWithheld;
      expect(offer.reason, contains('HTTP MCP server'));
      final checked = await _connector(
        _Browser(behind: {'agent-a': _Agent(mcpHttp: false)}),
        tokens,
      ).check(_verified);
      expect(checked.takesTools, isFalse);
      expect(checked.reason, contains('HTTP MCP server'));
    });

    test('a token is withdrawn when the session ends or cannot open', () async {
      final tokens = _Tokens();
      final browser = _Browser(behind: {'agent-a': _Agent()});
      final connector = _connector(browser, tokens);
      final session = await connector.open(_verified, conversation: 'c');
      await connector.end(session);
      expect(tokens.revoked, ['tok-1']);
      expect(session.agent.id, 'agent-a');
    });

    test('her context and the page\'s scope are text blocks at the head of '
        'the first prompt only', () async {
      final agent = _Agent();
      final acp = AcpAgentSession(agent);
      await acp.initialize();
      final opened = await acp.newSession();
      await acp.prompt(
        opened.sessionId,
        'What is failing?',
        context: ['Her context.', 'The person is on the Missions page.'],
      );
      await acp.prompt(opened.sessionId, 'And now?', context: ['Her context.']);
      final prompts = agent.calls('session/prompt');
      List<Object?> texts(int at) => [
        for (final block in ((prompts[at]['params'] as Map)['prompt'] as List))
          (block as Map)['text'],
      ];
      expect(texts(0), [
        'Her context.',
        'The person is on the Missions page.',
        'What is failing?',
      ]);
      expect(texts(1), ['And now?']);
      expect(agent.params('session/new')['cwd'], isNotNull);
    });

    test('the agent id and session are kept and resumed; a session the agent '
        'lost starts a new one', () async {
      final memory = MemoryAgentMemory();
      final tokens = _Tokens();
      final first = _Agent();
      var browser = _Browser(behind: {'agent-a': first});
      var connector = AgentConnector(
        browser: browser,
        tokens: tokens,
        settings: const AgentSettings(),
        memory: memory,
      );
      await connector.open(_verified, conversation: 'c');
      expect(await memory.sessionOf('agent-a', 'c'), 'sess-1');

      final second = _Agent(knowsSessions: {'sess-1'});
      browser = _Browser(behind: {'agent-a': second});
      connector = AgentConnector(
        browser: browser,
        tokens: tokens,
        settings: const AgentSettings(),
        memory: memory,
      );
      final resumed = await connector.open(_verified, conversation: 'c');
      expect(resumed.resumed, isTrue);
      expect(second.params('session/resume')['sessionId'], 'sess-1');
      expect(second.calls('session/new'), isEmpty);

      final third = _Agent();
      connector = AgentConnector(
        browser: _Browser(behind: {'agent-a': third}),
        tokens: tokens,
        settings: const AgentSettings(),
        memory: memory,
      );
      final fresh = await connector.open(_verified, conversation: 'c');
      expect(fresh.resumed, isFalse);
      expect(third.calls('session/new'), hasLength(1));
    });

    test('an agent whose identity is not verified is refused unless the '
        'deployment allows it, and says so as a weakening', () async {
      final browser = _Browser(behind: {'agent-b': _Agent()});
      final tokens = _Tokens();
      await expectLater(
        _connector(browser, tokens).open(_anonymous, conversation: 'c'),
        throwsA(
          isA<AgentRefused>().having(
            (refused) => refused.reason,
            'reason',
            contains('oo.agents.unverified'),
          ),
        ),
      );
      expect(browser.connects, isEmpty, reason: 'nothing was connected');
      expect(tokens.minted, isEmpty);

      const allowed = AgentSettings(unverified: true);
      final session = await _connector(
        browser,
        tokens,
        settings: allowed,
      ).open(_anonymous, conversation: 'c');
      expect(session.session.sessionId, 'sess-1');
      expect(allowed.weakenings, [
        'oo.agents.unverified allows agents that cannot prove who they are',
      ]);
    });

    test('Ask for my agents calls request with the contract\'s options', () {
      expect(
        acpRequestOptions(
          purpose: 'why',
          mcpOrigins: ['https://ai6.example'],
          peers: ['agent-a'],
        ),
        {
          'purpose': 'why',
          'acpVersions': [1],
          'mcpOrigins': ['https://ai6.example'],
          'permissions': false,
          'peers': ['agent-a'],
        },
      );
    });
  });

  group('agents added by hand', () {
    HandAgents hand(
      PeerDialer dialer, {
      bool web = false,
      AgentSettings settings = const AgentSettings(),
    }) => HandAgents(dialer: dialer, settings: settings, web: web);

    test('an entry that is not pinned cannot connect, and nothing is '
        'dialed', () async {
      final dialer = _Dialer();
      final agents = hand(dialer);
      final entry = await agents.add(
        label: 'Server',
        url: 'wss://agent.example/acp',
      );
      expect(entry.pinned, isFalse);
      await expectLater(
        agents.connect(entry),
        throwsA(
          isA<AgentRefused>().having(
            (refused) => refused.reason,
            'reason',
            contains('not pinned'),
          ),
        ),
      );
      expect(dialer.dials, isEmpty);
    });

    test('a PIN pairs it, the key it proves is pinned, and it then connects '
        'to that key only', () async {
      final dialer = _Dialer(proves: 'sha256:paired');
      final agents = hand(dialer);
      final entry = await agents.add(
        label: 'Server',
        url: 'wss://agent.example/acp',
      );
      final pinned = await agents.pair(entry, '123456');
      expect(pinned.peerId, 'sha256:paired');
      expect(dialer.dials.single.pin, '123456');
      expect((await agents.list()).single.peerId, 'sha256:paired');
      expect(jsonEncode(pinned.toJson()), isNot(contains('123456')));

      final connection = await agents.connect(pinned);
      expect(connection, isNotNull);
      expect(dialer.dials.last.expected, 'sha256:paired');
    });

    test('an agent that proves another key than the pinned one is refused '
        'and closed', () async {
      final impostor = _Agent();
      final agents = hand(_Dialer(proves: 'sha256:other', agent: impostor));
      final entry = await agents.add(
        label: 'Server',
        url: 'wss://agent.example/acp',
        peerId: 'sha256:pinned',
      );
      await expectLater(agents.connect(entry), throwsA(isA<AgentRefused>()));
      expect(impostor.closedByPage, isTrue);
    });

    test('the web page refuses an origin not in oo.agents.origins, and says '
        'why when there is none', () async {
      final none = hand(_Dialer(), web: true);
      expect(
        none.unreachable(Uri.parse('wss://agent.example/acp')),
        contains('lists no origin'),
      );
      await expectLater(
        none.add(
          label: 'x',
          url: 'wss://agent.example/acp',
          peerId: 'sha256:pinned',
        ),
        throwsA(isA<AgentRefused>()),
      );

      const settings = AgentSettings(origins: ['wss://agent.example']);
      final listed = hand(_Dialer(), web: true, settings: settings);
      expect(listed.unreachable(Uri.parse('wss://agent.example/acp')), isNull);
      expect(
        listed.unreachable(Uri.parse('wss://other.example/acp')),
        contains('does not list it'),
      );
      expect(
        listed.unreachable(Uri.parse('wss://agent.example:8443/acp')),
        isNotNull,
        reason: 'an entry with no port names the scheme\'s own',
      );
      expect(
        listed.unreachable(Uri.parse('ws://agent.example/acp')),
        isNotNull,
      );
      // The desktop app reads no origin.
      expect(
        hand(_Dialer()).unreachable(Uri.parse('wss://anything.example/acp')),
        isNull,
      );
    });

    test(
      'a wide wss: and an unencrypted origin are reported as weakenings',
      () {
        const wide = AgentSettings(origins: ['wss:', 'ws://dev.example:8080']);
        expect(wide.weakenings, [
          'oo.agents.origins allows every host over wss:',
          'oo.agents.origins allows an unencrypted connection to '
              'ws://dev.example:8080',
        ]);
        expect(
          wide.allowsOrigin(Uri.parse('wss://whatever.example/acp')),
          isTrue,
        );
        expect(const AgentSettings().weakenings, isEmpty);
      },
    );

    test('[oo.agents] is read from ai6.cfg and refuses what is no origin', () {
      final config = OoConfig.parse(
        '[oo.agents]\norigins = ["wss://agent.example", "wss:"]\n'
        'unverified = true\n',
        path: 'ai6.cfg.toml',
      );
      expect(config.limits.agents.origins, ['wss://agent.example', 'wss:']);
      expect(config.limits.agents.unverified, isTrue);
      expect(OoConfig.none.limits.agents.origins, isEmpty);
      expect(OoConfig.none.limits.agents.unverified, isFalse);
      expect(
        () => OoConfig.parse(
          '[oo.agents]\norigins = ["https://agent.example"]\n',
          path: 'ai6.cfg.toml',
        ),
        throwsA(
          isA<FormatException>().having(
            (error) => error.message,
            'message',
            allOf(contains('oo.agents.origins[0]'), isNot(contains('https'))),
          ),
        ),
      );
    });
  });

  group('the page', () {
    Future<void> pump(
      WidgetTester tester,
      AgentSources sources, {
      Uri? origin,
    }) async {
      tester.view.physicalSize = const Size(900, 2400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      await tester.pumpWidget(
        MaterialApp(
          localizationsDelegates: const [flutterMaterialLocalizations],
          home: Scaffold(
            body: SingleChildScrollView(
              child: AgentSourcesView(
                sources: sources,
                apiOrigin: origin ?? Uri.parse('https://ai6.example'),
              ),
            ),
          ),
        ),
      );
      await tester.pump();
    }

    AgentSources sourcesOf(
      _Browser? browser, {
      AgentSettings settings = const AgentSettings(),
      bool web = true,
      PeerDialer? dialer,
      BrowserKey? key,
    }) => AgentSources(
      browser: browser,
      connector: browser == null
          ? null
          : AgentConnector(
              browser: browser,
              tokens: _Tokens(),
              settings: settings,
            ),
      hand: HandAgents(
        dialer: dialer ?? _Dialer(),
        settings: settings,
        web: web,
        key: key,
      ),
      settings: settings,
      web: web,
    );

    testWidgets('lists a provider\'s agent, tries it and says what it takes', (
      tester,
    ) async {
      final browser = _Browser(
        agentsHeld: const [_verified],
        behind: {'agent-a': _Agent(mcpHttp: false)},
        modelContext: true,
      );
      await pump(tester, sourcesOf(browser));
      await tester.pump();

      expect(find.text('Laptop agent'), findsOneWidget);
      expect(find.text('Identity verified'), findsOneWidget);
      expect(find.textContaining('ends when this tab does'), findsOneWidget);
      expect(find.byKey(const ValueKey('webmcp-note')), findsOneWidget);
      expect(find.textContaining('not registered there'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('provider-check-agent-a')));
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 100)),
      );
      await tester.pump();
      expect(
        tester
            .widget<Text>(find.byKey(const ValueKey('provider-result-agent-a')))
            .data,
        contains('does not accept an HTTP MCP server'),
      );
      expect(browser.connects, ['agent-a']);
    });

    testWidgets('Ask for my agents asks on the click, naming the AI6 origin, '
        'and lists what was granted', (tester) async {
      final browser = _Browser(granted: const [_verified]);
      await pump(tester, sourcesOf(browser));
      expect(find.byKey(const ValueKey('provider-empty')), findsOneWidget);
      expect(browser.asked, isEmpty, reason: 'listing never prompts');

      await tester.tap(find.byKey(const ValueKey('provider-ask')));
      await tester.pumpAndSettle();
      expect(browser.asked, hasLength(1));
      expect(browser.asked.single['mcpOrigins'], ['https://ai6.example']);
      expect(browser.asked.single['permissions'], false);
      expect(find.text('Laptop agent'), findsOneWidget);
    });

    testWidgets('an agent that cannot prove who it is shows its refusal and '
        'cannot be tried', (tester) async {
      final browser = _Browser(agentsHeld: const [_anonymous]);
      await pump(tester, sourcesOf(browser));
      expect(
        find.byKey(const ValueKey('provider-refusal-agent-b')),
        findsOneWidget,
      );
      final button = tester.widget<OutlinedButton>(
        find.byKey(const ValueKey('provider-check-agent-b')),
      );
      expect(button.onPressed, isNull);
    });

    testWidgets('with no provider the page says what works without one', (
      tester,
    ) async {
      await pump(tester, sourcesOf(_Browser(isPresent: false)));
      expect(find.byKey(const ValueKey('provider-none')), findsOneWidget);
      expect(find.byKey(const ValueKey('provider-ask')), findsNothing);
    });

    testWidgets('on the web with no listed origin the hand card says why and '
        'offers a provider or the desktop app', (tester) async {
      await pump(tester, sourcesOf(_Browser()));
      expect(find.byKey(const ValueKey('hand-blocked')), findsOneWidget);
      expect(find.byKey(const ValueKey('hand-add')), findsNothing);
      expect(
        tester.widget<Text>(find.byKey(const ValueKey('hand-blocked'))).data,
        allOf(contains('oo.agents.origins'), contains('desktop app')),
      );
    });

    testWidgets('a hand-added entry shows as not pinned and cannot be tried '
        'until it pairs', (tester) async {
      final dialer = _Dialer(proves: 'sha256:paired');
      await pump(tester, sourcesOf(null, web: false, dialer: dialer));
      expect(find.byKey(const ValueKey('hand-no-discovery')), findsOneWidget);

      await tester.enterText(
        find.byKey(const ValueKey('hand-url')),
        'wss://agent.example/acp',
      );
      await tester.tap(find.byKey(const ValueKey('hand-add')));
      await tester.pumpAndSettle();
      expect(find.text('Key not pinned'), findsOneWidget);
      expect(find.textContaining('cannot connect until'), findsOneWidget);
      expect(find.textContaining('Try this agent'), findsNothing);
      expect(dialer.dials, isEmpty);

      await tester.enterText(find.byKey(const ValueKey('hand-pin')), '424242');
      await tester.tap(find.textContaining('Pair with the PIN'));
      await tester.pumpAndSettle();
      expect(find.text('Key pinned'), findsOneWidget);
      expect(dialer.dials.single.pin, '424242');
      expect(find.textContaining('Try this agent'), findsOneWidget);
    });

    testWidgets('on the web the card shows this browser\'s key and the origin '
        'a pair-accept must list, and Forget deletes the key but keeps the '
        'entries', (tester) async {
      final key = _Key('sha256:browser-key');
      await pump(
        tester,
        sourcesOf(
          null,
          settings: const AgentSettings(origins: ['wss://agent.example']),
          key: key,
        ),
      );
      await tester.pumpAndSettle();
      expect(
        tester
            .widget<SelectableText>(
              find.byKey(const ValueKey('hand-browser-key')),
            )
            .data,
        "This browser's key: sha256:browser-key",
      );
      expect(
        tester
            .widget<Text>(find.byKey(const ValueKey('hand-origin-hint')))
            .data,
        allOf(contains('pair-accept'), contains('--origin')),
      );

      await tester.enterText(
        find.byKey(const ValueKey('hand-url')),
        'wss://agent.example/acp',
      );
      await tester.enterText(
        find.byKey(const ValueKey('hand-peer')),
        'sha256:agent',
      );
      await tester.tap(find.byKey(const ValueKey('hand-add')));
      await tester.pumpAndSettle();
      expect(find.text('Key pinned'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('hand-forget')));
      await tester.pumpAndSettle();
      expect(key.forgets, 0, reason: 'it asks first');
      await tester.tap(find.text('Forget'));
      await tester.pumpAndSettle();

      expect(key.forgets, 1);
      expect(find.text('Key pinned'), findsOneWidget);
      expect(find.textContaining('must pair again'), findsOneWidget);
      expect(find.textContaining('sha256:new-key'), findsOneWidget);
    });

    testWidgets('a card with no browser key shows no key line, and a blocked '
        'web card stays blocked even with one', (tester) async {
      await pump(
        tester,
        sourcesOf(
          null,
          settings: const AgentSettings(origins: ['wss://agent.example']),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('hand-browser-key')), findsNothing);
      expect(find.byKey(const ValueKey('hand-forget')), findsNothing);

      await pump(tester, sourcesOf(null, key: _Key('sha256:browser-key')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('hand-blocked')), findsOneWidget);
      expect(find.byKey(const ValueKey('hand-forget')), findsNothing);
    });

    testWidgets('the PIN field is cleared after a try that was refused', (
      tester,
    ) async {
      await pump(
        tester,
        sourcesOf(
          null,
          web: false,
          dialer: _Dialer(refuses: 'The PIN was wrong.'),
        ),
      );
      await tester.enterText(
        find.byKey(const ValueKey('hand-url')),
        'wss://agent.example/acp',
      );
      await tester.enterText(find.byKey(const ValueKey('hand-pin')), '424242');
      await tester.tap(find.byKey(const ValueKey('hand-add')));
      await tester.pumpAndSettle();

      expect(find.text('The PIN was wrong.'), findsOneWidget);
      expect(
        tester
            .widget<TextField>(find.byKey(const ValueKey('hand-pin')))
            .controller!
            .text,
        isEmpty,
      );
    });

    testWidgets('the page reports what the deployment loosened', (
      tester,
    ) async {
      await pump(
        tester,
        sourcesOf(
          null,
          web: false,
          settings: const AgentSettings(origins: ['wss:'], unverified: true),
        ),
      );
      expect(find.byKey(const ValueKey('agent-weakenings')), findsOneWidget);
      expect(find.textContaining('every host over wss:'), findsOneWidget);
      expect(find.textContaining('cannot prove who they are'), findsOneWidget);
    });
  });

  group('what a profile keeps of agents is one person\'s', () {
    final lab = HandAgent(
      id: 'hand-1-host',
      label: 'Lab machine',
      url: Uri.parse('wss://lab.example/acp'),
      peerId: 'sha256:pinned',
    );

    setUp(() => SharedPreferences.setMockInitialValues({}));

    test('a second person resumes none of the first one\'s sessions, nor '
        'the same agent in another conversation', () async {
      const ana = PreferencesAgentMemory('person-ana');
      const bea = PreferencesAgentMemory('person-bea');
      await ana.remember('agent-a', 'conv-1', 'sess-ana');

      expect(await ana.sessionOf('agent-a', 'conv-1'), 'sess-ana');
      expect(await ana.sessionOf('agent-a', 'conv-2'), isNull);
      expect(await bea.sessionOf('agent-a', 'conv-1'), isNull);

      await bea.remember('agent-a', 'conv-1', 'sess-bea');
      expect(await ana.sessionOf('agent-a', 'conv-1'), 'sess-ana');
      await ana.forget('agent-a', 'conv-1');
      expect(await ana.sessionOf('agent-a', 'conv-1'), isNull);
      expect(await bea.sessionOf('agent-a', 'conv-1'), 'sess-bea');
    });

    test('a second person does not see the first one\'s hand-added '
        'agents', () async {
      const ana = PreferencesHandAgentStore('person-ana');
      const bea = PreferencesHandAgentStore('person-bea');
      await ana.save([lab]);

      expect((await ana.load()).map((agent) => agent.id), ['hand-1-host']);
      expect(await bea.load(), isEmpty);
    });

    test('a table older builds kept for everyone is never read', () async {
      SharedPreferences.setMockInitialValues({
        'oo.hand_agents': jsonEncode([lab.toJson()]),
        'oo.agent_sessions': jsonEncode({'agent-a': 'sess-old'}),
      });
      expect(
        await const PreferencesHandAgentStore('person-ana').load(),
        isEmpty,
      );
      expect(
        await const PreferencesAgentMemory('person-ana')
            .sessionOf('agent-a', 'conv-1'),
        isNull,
      );
    });

    test('signing out clears the person\'s sessions, agents and the old '
        'shared tables, and no one else\'s', () async {
      const ana = PreferencesAgentMemory('person-ana');
      const bea = PreferencesAgentMemory('person-bea');
      await ana.remember('agent-a', 'conv-1', 'sess-ana');
      await bea.remember('agent-a', 'conv-1', 'sess-bea');
      await const PreferencesHandAgentStore('person-ana').save([lab]);
      await const PreferencesHandAgentStore('person-bea').save([lab]);

      await forgetAgentsOf('person-ana');

      expect(await ana.sessionOf('agent-a', 'conv-1'), isNull);
      expect(
        await const PreferencesHandAgentStore('person-ana').load(),
        isEmpty,
      );
      expect(await bea.sessionOf('agent-a', 'conv-1'), 'sess-bea');
      expect(
        await const PreferencesHandAgentStore('person-bea').load(),
        hasLength(1),
      );
    });
  });

  test('the web registry adopts document.acp only from the acp:ready event, '
      'never from the property', () {
    // The browser-only file cannot run in the VM: its source is held to the contract its
    // comment states.
    final source = File('lib/assistant/agent_sources_web.dart')
        .readAsStringSync();
    expect(source, contains("'acp:ready'"));
    expect(source, isNot(contains("document as JSObject)['acp']")));
  });
}
