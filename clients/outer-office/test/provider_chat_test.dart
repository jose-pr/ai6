import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/assistant/agent_connector.dart';
import 'package:outer_office/assistant/agent_sources.dart';
import 'package:outer_office/assistant/assistant_controller.dart';
import 'package:outer_office/assistant/chat_layout.dart';
import 'package:outer_office/assistant/chat_region.dart';
import 'package:outer_office/assistant/hand_agents.dart';
import 'package:outer_office/assistant/mcp_tokens.dart';
import 'package:outer_office/assistant/own_agent_chat.dart';
import 'package:outer_office/assistant/own_agent_page.dart';
import 'package:outer_office/assistant/provider_chat.dart';
import 'package:outer_office/forms/form_host.dart'
    show flutterMaterialLocalizations;
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/settings/oo_config.dart';
import 'package:outer_office/shell/oo_shell.dart' show OoPage;

const _signIn = 'sign-in-bearer-secret';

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

class _NoRelays implements OwnAgentApi {
  @override
  Uri get apiOrigin => Uri.parse('https://oo.example');

  @override
  bool get canOwnAgent => true;

  @override
  bool get visible => true;

  @override
  Future<List<AgentLink>> loadAgentLinks() async => const [];

  @override
  Future<AgentLinkCode> createAgentLinkCode() => throw UnimplementedError();

  @override
  Future<AgentLink> confirmAgentLink(String linkId) =>
      throw UnimplementedError();

  @override
  Future<void> revokeAgentLink(String linkId) => throw UnimplementedError();
}

/// An agent behind a connection that answers ACP the way the contract says.
class _Agent implements AgentConnection {
  _Agent({
    this.mcpHttp = true,
    this.holdPrompts = false,
    this.modes = const [],
  });

  final bool mcpHttp;

  /// Whether a prompt stays in flight until [finishPrompt], so a tool request has a turn to
  /// belong to.
  final bool holdPrompts;

  /// The mode ids it offers in `session/new`.
  final List<String> modes;
  Object? _held;
  final sent = <Map<String, Object?>>[];
  final _out = StreamController<String>();
  final _closed = Completer<String>();
  bool closedByPage = false;

  /// The text the agent answers every prompt with.
  String reply = 'The agent\'s answer.';

  @override
  Stream<String> get messages => _out.stream;

  List<Map<String, Object?>> calls(String method) => [
    for (final one in sent)
      if (one['method'] == method) one,
  ];

  void _say(Map<String, Object?> body) =>
      _out.add(jsonEncode({'jsonrpc': '2.0', ...body}));

  /// A tool request of the agent, waiting for the person.
  void ask({
    required String kind,
    String id = 'perm-1',
    String session = 'sess-1',
    List<Map<String, Object?>>? options,
  }) => _say({
    'id': id,
    'method': 'session/request_permission',
    'params': {
      'sessionId': session,
      'toolCall': {
        'toolCallId': 'tool-1',
        'title': 'Run the tests',
        'kind': kind,
        'rawInput': {'command': 'cargo test'},
      },
      'options':
          options ??
          [
            {'optionId': 'allow', 'name': 'Allow once', 'kind': 'allow_once'},
            {'optionId': 'deny', 'name': 'Reject', 'kind': 'reject_once'},
          ],
    },
  });

  /// Ends the prompt a held turn is waiting on.
  void finishPrompt() {
    _say({
      'id': _held,
      'result': {'stopReason': 'end_turn'},
    });
    _held = null;
  }

  /// What the page answered to the agent's request [id], or null.
  Map<String, Object?>? answerTo(String id) {
    for (final one in sent) {
      if (one['id'] == id && one['method'] == null) return one;
    }
    return null;
  }

  /// The agent goes away on its own.
  void vanish() {
    unawaited(_out.close());
    if (!_closed.isCompleted) _closed.complete('agent');
  }

  @override
  Future<void> send(String message) async {
    final body = (jsonDecode(message) as Map).cast<String, Object?>();
    sent.add(body);
    final id = body['id'];
    switch (body['method']) {
      case 'initialize':
        _say({
          'id': id,
          'result': {
            'protocolVersion': 1,
            'agentCapabilities': {
              'mcpCapabilities': {'http': mcpHttp},
            },
          },
        });
      case 'session/new':
        _say({
          'id': id,
          'result': {
            'sessionId': 'sess-1',
            if (modes.isNotEmpty)
              'modes': {
                'currentModeId': modes.first,
                'availableModes': [
                  for (final mode in modes) {'id': mode, 'name': mode},
                ],
              },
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
          },
        });
      case 'session/prompt':
        _say({
          'method': 'session/update',
          'params': {
            'sessionId': 'sess-1',
            'update': {
              'sessionUpdate': 'agent_message_chunk',
              'content': {'type': 'text', 'text': reply},
            },
          },
        });
        if (holdPrompts) {
          _held = id;
        } else {
          _say({
            'id': id,
            'result': {'stopReason': 'end_turn'},
          });
        }
      case 'session/set_config_option' || 'session/set_mode':
        _say({'id': id, 'result': <String, Object?>{}});
    }
  }

  @override
  Future<void> close() async {
    closedByPage = true;
    if (!_out.isClosed) unawaited(_out.close());
    if (!_closed.isCompleted) _closed.complete('page');
  }

  @override
  Future<String> get closed => _closed.future;
}

class _Browser implements BrowserAgents {
  _Browser(this.held, this.behind);

  final List<SourceAgent> held;
  final Map<String, _Agent> behind;

  @override
  bool get present => true;

  @override
  List<ProviderInfo> get providers => const [
    ProviderInfo(uuid: 'provider-1', name: 'Some Provider'),
  ];

  @override
  bool get webMcp => false;

  @override
  Stream<void> get changes => const Stream.empty();

  @override
  Future<List<SourceAgent>> agents() async => held;

  @override
  Future<List<SourceAgent>> request({
    required String purpose,
    List<String> mcpOrigins = const [],
    List<String> peers = const [],
  }) async => held;

  @override
  Future<AgentConnection> connect(SourceAgent agent) async => behind[agent.id]!;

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

class _Dialer implements PeerDialer {
  _Dialer(this.agent);

  final _Agent agent;
  final dials = <({Uri url, String? expected})>[];

  @override
  Future<PeerConnection> dial(
    Uri url, {
    String? expectedPeer,
    String? pin,
  }) async {
    dials.add((url: url, expected: expectedPeer));
    return PeerConnection(
      peerId: expectedPeer ?? 'sha256:new',
      connection: agent,
    );
  }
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

Map<String, Object?> _ready([String conversation = 'conv-1']) => {
  'type': 'ready',
  'conversation': conversation,
  'busy': false,
  'entries': <Object>[],
};

class _Run {
  _Run({
    required this.channel,
    required this.chat,
    required this.tokens,
    required this.chats,
  });

  final _Chan channel;
  final MoneypennyChat chat;
  final _Tokens tokens;
  final ProviderChats chats;
  AssistantController get controller => chat.controller;
}

Future<_Run> _pump(
  WidgetTester tester, {
  bool tearDownChat = true,
  List<SourceAgent> held = const [_verified],
  Map<String, _Agent>? behind,
  List<HandAgent> hand = const [],
  PeerDialer? dialer,
  AgentSettings settings = const AgentSettings(),
  Size size = const Size(900, 1100),
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  final tokens = _Tokens();
  final browser = _Browser(held, behind ?? {'agent-a': _Agent()});
  final store = MemoryHandAgentStore();
  await store.save(hand);
  final sources = AgentSources(
    browser: browser,
    connector: AgentConnector(
      browser: browser,
      tokens: tokens,
      settings: settings,
    ),
    hand: HandAgents(
      dialer: dialer ?? const NoPeerDialer(),
      settings: settings,
      web: false,
      store: store,
    ),
    settings: settings,
    web: false,
  );
  final chats = ProviderChats(sources);
  final channel = _Chan();
  final chat = MoneypennyChat(
    controller: AssistantController(
      token: 't',
      connect: () => channel,
      providers: chats,
    ),
    ownAgents: OwnAgentLinks(_NoRelays(), providers: chats),
  );
  if (tearDownChat) addTearDown(chat.dispose);
  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: const [flutterMaterialLocalizations],
      home: Scaffold(
        body: ChatPanel(chat: chat, placement: ChatPlacement.side),
      ),
    ),
  );
  await tester.pump();
  return _Run(channel: channel, chat: chat, tokens: tokens, chats: chats);
}

/// Starts a conversation on [agentKey]'s chip, then answers the gateway's `ready` for it.
Future<void> _start(WidgetTester tester, _Run run, String chip) async {
  run.channel.answer(_ready());
  await tester.pumpAndSettle();
  await tester.tap(find.byKey(ValueKey('runner-provider-$chip')));
  await tester.pump();
  run.channel.answer(_ready('conv-2'));
  await tester.pumpAndSettle();
}

/// Puts a prompt in flight on the conversation, for an agent that holds its prompts.
Future<void> _turn(WidgetTester tester, _Run run) async {
  run.controller.say('Go on.');
  await _flush(tester);
}

/// Lets the futures of a turn run and the frames after them draw, without waiting for a card's
/// clock to stop: a pending request counts down every second, so it never settles.
Future<void> _flush(WidgetTester tester) async {
  for (var i = 0; i < 4; i++) {
    await tester.pump(const Duration(milliseconds: 20));
  }
}

void main() {
  group('a provider\'s agent in the chat', () {
    testWidgets('is offered beside Pool, opens with the http MCP entry and '
        'a conversation token, and shows the strip', (tester) async {
      final agent = _Agent();
      final run = await _pump(tester, behind: {'agent-a': agent});
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('runner-pool')), findsOneWidget);
      expect(
        find.byKey(const ValueKey('runner-provider-agent-a')),
        findsOneWidget,
      );
      expect(find.text('Laptop agent'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('runner-provider-agent-a')));
      await tester.pump();
      // The gateway knows Pool and relays only: a provider's conversation is one of Pool's.
      expect(run.channel.sent.last, {
        'type': 'new',
        'runner': {'kind': 'pool'},
      });
      run.channel.answer(_ready('conv-2'));
      await tester.pumpAndSettle();

      expect(run.tokens.minted, ['conv-2']);
      final offered =
          ((agent.calls('session/new').single['params'] as Map)['mcpServers']
                  as List)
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
      expect(run.controller.runner.isProvider, isTrue);
      expect(run.controller.link, LinkStatus.connected);
      expect(find.byKey(const ValueKey('own-agent-strip')), findsOneWidget);
      expect(find.text(providerStripText('Laptop agent')), findsOneWidget);
      // Its model comes from the agent's own options, and the mode defaults to Manual.
      expect(find.byKey(const ValueKey('option-model')), findsOneWidget);
      expect(run.controller.permissionMode, PermissionMode.manual);
    });

    testWidgets('an agent without mcpCapabilities.http is offered no tools '
        'and no token is made; the conversation says why', (tester) async {
      final agent = _Agent(mcpHttp: false);
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');

      expect(run.tokens.minted, isEmpty);
      expect(
        (agent.calls('session/new').single['params'] as Map)['mcpServers'],
        isEmpty,
      );
      expect(find.textContaining('HTTP MCP server'), findsOneWidget);
      expect(run.controller.link, LinkStatus.connected);
    });

    testWidgets('her context and the page are at the head of the first '
        'prompt, and the answer is drawn', (tester) async {
      final agent = _Agent()..reply = 'Three missions are running.';
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');

      run.controller.say(
        'What is running?',
        route: const OoRoute(OoPage.missions),
      );
      await tester.pumpAndSettle();
      run.controller.say('And now?');
      await tester.pumpAndSettle();

      List<Object?> texts(int at) => [
        for (final block
            in ((agent.calls('session/prompt')[at]['params'] as Map)['prompt']
                as List))
          (block as Map)['text'],
      ];
      expect(texts(0).length, 3);
      expect(texts(0)[0], contains('Moneypenny'));
      expect(texts(0)[1], contains('missions'));
      expect(texts(0)[2], 'What is running?');
      expect(texts(1), ['And now?']);
      expect(find.text('What is running?'), findsOneWidget);
      expect(find.textContaining('Three missions are running.'), findsWidgets);
      expect(run.controller.busy, isFalse);
      // Nothing of her words went to the gateway: the page speaks to the agent itself.
      expect(
        run.channel.sent.where((frame) => frame['type'] == 'message'),
        isEmpty,
      );
    });

    testWidgets('the token is withdrawn when the conversation ends', (
      tester,
    ) async {
      final agent = _Agent();
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');
      expect(run.tokens.revoked, isEmpty);

      run.controller.startOver(runner: const AssistantRunner.pool());
      await tester.pumpAndSettle();
      expect(run.tokens.revoked, ['tok-1']);
      expect(agent.closedByPage, isTrue);
    });

    testWidgets('the token is withdrawn when the page closes', (tester) async {
      final agent = _Agent();
      final run = await _pump(
        tester,
        behind: {'agent-a': agent},
        tearDownChat: false,
      );
      await _start(tester, run, 'agent-a');

      await tester.pumpWidget(const SizedBox());
      run.chat.dispose();
      await tester.pump();
      expect(run.tokens.revoked, ['tok-1']);
      expect(agent.closedByPage, isTrue);
      // Closing twice, at teardown, withdraws nothing again.
    });

    testWidgets('an agent that cannot prove who it is is not offered unless '
        'the deployment allows it', (tester) async {
      final run = await _pump(
        tester,
        held: const [_verified, _anonymous],
        behind: {'agent-a': _Agent(), 'agent-b': _Agent()},
      );
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('runner-provider-agent-b')),
        findsNothing,
      );
      expect(
        find.byKey(const ValueKey('runner-provider-agent-a')),
        findsOneWidget,
      );
    });

    testWidgets('a lost connection disables the composer, says the tab '
        'ended it and offers the relay, never Pool', (tester) async {
      final agent = _Agent();
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');

      agent.vanish();
      await tester.pumpAndSettle();

      expect(run.controller.linkLost, isTrue);
      expect(find.byKey(const ValueKey('lost-link')), findsOneWidget);
      expect(find.text('Reconnect instructions'), findsOneWidget);
      await tester.tap(find.text('Reconnect instructions'));
      await tester.pumpAndSettle();
      expect(find.textContaining('connect a relay there'), findsOneWidget);
      await tester.tap(find.text('Done'));
      await tester.pumpAndSettle();
      run.controller.say('Anyone there?');
      await tester.pump();
      expect(run.controller.problem, 'Your agent is not connected.');
      expect(agent.calls('session/prompt'), isEmpty);
    });

    testWidgets('a Manual request shows its tool and time left, and Allow '
        'once answers the agent', (tester) async {
      final agent = _Agent(holdPrompts: true);
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');
      await _turn(tester, run);

      agent.ask(kind: 'execute');
      await _flush(tester);
      expect(find.text('Run the tests'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('permission-time-left')),
        findsOneWidget,
      );
      expect(find.textContaining('Time left: '), findsOneWidget);
      await tester.tap(find.text('Allow once'));
      await _flush(tester);

      expect(agent.answerTo('perm-1')!['result'], {
        'outcome': {'outcome': 'selected', 'optionId': 'allow'},
      });
      expect(find.byKey(const ValueKey('permission-status')), findsOneWidget);
    });

    testWidgets('Refuse answers the agent with its refusal', (tester) async {
      final agent = _Agent(holdPrompts: true);
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');
      await _turn(tester, run);

      agent.ask(kind: 'execute');
      await _flush(tester);
      await tester.tap(find.text('Refuse'));
      await _flush(tester);
      expect(agent.answerTo('perm-1')!['result'], {
        'outcome': {'outcome': 'selected', 'optionId': 'deny'},
      });
    });

    testWidgets('the mode decides what is asked: Plan refuses a command and '
        'lets a read through, Full access lets everything through', (
      tester,
    ) async {
      final agent = _Agent(holdPrompts: true);
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');
      await _turn(tester, run);

      await tester.tap(find.byKey(const ValueKey('mode-plan')));
      await _flush(tester);
      agent.ask(kind: 'execute', id: 'p1');
      agent.ask(kind: 'read', id: 'p2');
      agent.ask(kind: 'fetch', id: 'p4');
      await _flush(tester);
      expect((agent.answerTo('p1')!['result'] as Map)['outcome'], {
        'outcome': 'selected',
        'optionId': 'deny',
      });
      expect((agent.answerTo('p2')!['result'] as Map)['outcome'], {
        'outcome': 'selected',
        'optionId': 'allow',
      });
      // A fetch sends the machine's data out, which Plan never lets through.
      expect((agent.answerTo('p4')!['result'] as Map)['outcome'], {
        'outcome': 'selected',
        'optionId': 'deny',
      });
      expect(find.text('Allow once'), findsNothing);

      await tester.tap(find.byKey(const ValueKey('mode-full_access')));
      await _flush(tester);
      agent.ask(kind: 'execute', id: 'p3');
      await _flush(tester);
      expect((agent.answerTo('p3')!['result'] as Map)['outcome'], {
        'outcome': 'selected',
        'optionId': 'allow',
      });
    });

    testWidgets('an agent that offers only a permanent allowance gets a '
        'card that says so, and a mode that takes it says so too', (
      tester,
    ) async {
      final agent = _Agent(holdPrompts: true);
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');
      await _turn(tester, run);
      final onlyAlways = [
        {'optionId': 'always', 'name': 'Always', 'kind': 'allow_always'},
        {'optionId': 'deny', 'name': 'Reject', 'kind': 'reject_once'},
      ];

      agent.ask(kind: 'execute', options: onlyAlways);
      await _flush(tester);
      expect(find.text('Allow once'), findsNothing);
      expect(find.text('Allow permanently'), findsOneWidget);
      expect(find.text(permanentAllowanceNote), findsOneWidget);
      await tester.tap(find.text('Allow permanently'));
      await _flush(tester);
      expect(agent.answerTo('perm-1')!['result'], {
        'outcome': {'outcome': 'selected', 'optionId': 'always'},
      });

      await tester.tap(find.byKey(const ValueKey('mode-full_access')));
      await _flush(tester);
      agent.ask(kind: 'execute', id: 'p2', options: onlyAlways);
      await _flush(tester);
      expect((agent.answerTo('p2')!['result'] as Map)['outcome'], {
        'outcome': 'selected',
        'optionId': 'always',
      });
      expect(
        find.text('Allowed Run the tests. $permanentAllowanceNote'),
        findsOneWidget,
      );
    });

    testWidgets('a request of another session, or with no prompt in flight, '
        'is cancelled and never reaches the person', (tester) async {
      final agent = _Agent(holdPrompts: true);
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');

      agent.ask(kind: 'read', id: 'idle');
      await _flush(tester);
      expect((agent.answerTo('idle')!['result'] as Map)['outcome'], {
        'outcome': 'cancelled',
      });

      await _turn(tester, run);
      await tester.tap(find.byKey(const ValueKey('mode-full_access')));
      await _flush(tester);
      agent.ask(kind: 'execute', id: 'other', session: 'sess-2');
      await _flush(tester);
      expect((agent.answerTo('other')!['result'] as Map)['outcome'], {
        'outcome': 'cancelled',
      });
      agent.ask(kind: 'execute', id: 'mine');
      await _flush(tester);
      expect((agent.answerTo('mine')!['result'] as Map)['outcome'], {
        'outcome': 'selected',
        'optionId': 'allow',
      });
    });

    testWidgets('the mode chosen goes to the agent as session/set_mode, '
        'never as a laxer mode, and nothing is sent when none is strict '
        'enough', (tester) async {
      final agent = _Agent(modes: const ['manual', 'full_access']);
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');
      List<Object?> sentModes() => [
        for (final call in agent.calls('session/set_mode'))
          (call['params'] as Map)['modeId'],
      ];
      // The mode the conversation opens in reaches the agent.
      expect(sentModes(), ['manual']);

      run.controller.setPermissionMode(PermissionMode.fullAccess);
      await _flush(tester);
      run.controller.setPermissionMode(PermissionMode.auto);
      await _flush(tester);
      expect(sentModes(), ['manual', 'full_access', 'manual']);

      // Plan has no stricter mode to ride on: nothing is sent, the page still refuses.
      run.controller.setPermissionMode(PermissionMode.plan);
      await _flush(tester);
      expect(sentModes(), ['manual', 'full_access', 'manual']);
      expect(run.controller.permissionMode, PermissionMode.plan);
    });

    test('agentModeFor rides on the agent\'s own id, else the strictest '
        'stricter mode', () {
      expect(agentModeFor(PermissionMode.auto, ['auto', 'plan']), 'auto');
      expect(agentModeFor(PermissionMode.auto, ['manual', 'plan']), 'plan');
      expect(agentModeFor(PermissionMode.manual, ['auto']), isNull);
      expect(agentModeFor(PermissionMode.plan, ['manual']), isNull);
    });

    testWidgets('the strip says the modes rely on the agent asking', (
      tester,
    ) async {
      final run = await _pump(tester);
      await _start(tester, run, 'agent-a');
      expect(
        find.textContaining('rely on your agent asking before it acts'),
        findsOneWidget,
      );
    });

    testWidgets('a model chosen goes to the agent as a config option', (
      tester,
    ) async {
      final agent = _Agent();
      final run = await _pump(tester, behind: {'agent-a': agent});
      await _start(tester, run, 'agent-a');

      run.controller.setConfigOption('model', 'deep');
      await tester.pumpAndSettle();
      final set =
          agent.calls('session/set_config_option').single['params'] as Map;
      expect(set['configId'], 'model');
      expect(set['value'], 'deep');
      expect(
        run.controller.agentOptions.configOptions.single.currentValue,
        'deep',
      );
    });

    testWidgets('a pool conversation shows none of it', (tester) async {
      final run = await _pump(tester);
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('own-agent-strip')), findsNothing);
      expect(run.tokens.minted, isEmpty);
    });
  });

  group('an agent added by hand in the chat', () {
    final pinned = HandAgent(
      id: 'hand-1-host',
      label: 'Lab machine',
      url: Uri.parse('wss://host.example/agent'),
      peerId: 'sha256:pinned',
    );
    final unpinned = HandAgent(
      id: 'hand-2-host',
      label: 'Unpinned machine',
      url: Uri.parse('wss://other.example/agent'),
    );

    testWidgets('a pinned entry opens through the peer dialer, to its pinned '
        'key, and gets the same tools', (tester) async {
      final agent = _Agent();
      final dialer = _Dialer(agent);
      final run = await _pump(
        tester,
        held: const [],
        hand: [pinned, unpinned],
        dialer: dialer,
      );
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('runner-provider-hand-1-host')),
        findsOneWidget,
      );
      // An address with no pinned key is not a place to run.
      expect(
        find.byKey(const ValueKey('runner-provider-hand-2-host')),
        findsNothing,
      );

      await tester.tap(
        find.byKey(const ValueKey('runner-provider-hand-1-host')),
      );
      await tester.pump();
      run.channel.answer(_ready('conv-2'));
      await tester.pumpAndSettle();

      expect(dialer.dials.single.url, pinned.url);
      expect(dialer.dials.single.expected, 'sha256:pinned');
      expect(run.tokens.minted, ['conv-2']);
      expect(run.controller.link, LinkStatus.connected);
      expect(find.text(providerStripText('Lab machine')), findsOneWidget);
    });

    testWidgets('a key other than the pinned one is refused and nothing is '
        'sent to it', (tester) async {
      final agent = _Agent();
      final run = await _pump(
        tester,
        held: const [],
        hand: [pinned],
        dialer: _ProvingOther(agent),
      );
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      await tester.tap(
        find.byKey(const ValueKey('runner-provider-hand-1-host')),
      );
      await tester.pump();
      run.channel.answer(_ready('conv-2'));
      await tester.pumpAndSettle();

      expect(run.controller.linkLost, isTrue);
      expect(run.controller.problem, contains('different key'));
      expect(agent.sent, isEmpty);
      expect(agent.closedByPage, isTrue);
      expect(run.tokens.minted, isEmpty);
    });

    testWidgets('without a peer dialer (the web) an entry is refused with '
        'its reason', (tester) async {
      final run = await _pump(tester, held: const [], hand: [pinned]);
      run.channel.answer(_ready());
      await tester.pumpAndSettle();
      await tester.tap(
        find.byKey(const ValueKey('runner-provider-hand-1-host')),
      );
      await tester.pump();
      run.channel.answer(_ready('conv-2'));
      await tester.pumpAndSettle();
      expect(run.controller.linkLost, isTrue);
      expect(run.controller.problem, contains('cannot open a peer link'));
    });
  });
}

/// A dialer whose agent proves a key other than the one asked for.
class _ProvingOther implements PeerDialer {
  _ProvingOther(this.agent);

  final _Agent agent;

  @override
  Future<PeerConnection> dial(
    Uri url, {
    String? expectedPeer,
    String? pin,
  }) async => PeerConnection(peerId: 'sha256:someone-else', connection: agent);
}
