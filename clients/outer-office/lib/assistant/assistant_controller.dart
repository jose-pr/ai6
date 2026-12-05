import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

import '../routes/browser_link.dart';
import '../routes/oo_route.dart';
import '../routes/socket_uri.dart';
import '../settings/oo_config.dart' show ChatSettings;
import '../shell/oo_freshness.dart' show ooClock;
import 'acp_agent_session.dart';
import 'agent_connector.dart' show McpWithheld, ProviderSession;
import 'assistant_view.dart' show ViewLimits;
import 'images.dart' show OutgoingImage;
import 'provider_chat.dart';

/// A text channel to Universal Exports' Moneypenny socket; tests give a fake one.
typedef AssistantChannel = LiveTextChannel;

class _SocketChannel implements AssistantChannel {
  _SocketChannel(this._socket) {
    // A failed connection also fails `ready`; [incoming] reports it, and left alone this
    // future would be an uncaught error.
    unawaited(_socket.ready.catchError((Object _) {}));
  }

  final WebSocketChannel _socket;

  @override
  Stream<String> get incoming =>
      _socket.stream.where((frame) => frame is String).cast();

  @override
  void send(String frame) => _socket.sink.add(frame);

  @override
  Future<void> close() async {
    try {
      await _socket.sink.close();
    } on Object {
      // Closing a socket that never opened has nothing to report.
    }
  }
}

/// `/v1/user/moneypenny` on the gateway's origin, as a WebSocket URL.
Uri assistantSocketUri(Uri apiOrigin) =>
    socketUri(apiOrigin, '/v1/user/moneypenny');

/// Opens the real socket.
AssistantChannel connectAssistant(Uri apiOrigin, {BrowserLinks? links}) {
  AssistantChannel plain() =>
      _SocketChannel(WebSocketChannel.connect(assistantSocketUri(apiOrigin)));
  return links == null
      ? plain()
      : openLiveText(links, moneypennyProtocol, '', plain);
}

/// One item of the conversation, as Universal Exports sent it.
@immutable
class AssistantEntry {
  const AssistantEntry({
    required this.role,
    required this.text,
    required this.at,
    this.data,
  });

  /// `person`, `moneypenny`, `tools`, `error`, `proposal`, `permission`, `view`, `navigation`
  /// or `notice`.
  final String role;
  final String text;
  final double at;
  final Map<String, Object?>? data;

  factory AssistantEntry.fromJson(Map<String, Object?> json) => AssistantEntry(
    role: json['role'] as String? ?? 'error',
    text: json['text'] as String? ?? '',
    at: (json['at'] as num?)?.toDouble() ?? 0,
    data: (json['data'] as Map?)?.cast<String, Object?>(),
  );

  AssistantEntry withText(String text) =>
      AssistantEntry(role: role, text: text, at: at, data: data);

  AssistantEntry withData(Map<String, Object?> data) =>
      AssistantEntry(role: role, text: text, at: at, data: data);

  /// The proposal, permission, view or navigation ID this entry carries.
  String? get id => data?['id'] as String?;
}

/// Where a Moneypenny conversation runs: the Station pool, a linked own agent, or an agent a
/// provider offers or the person added by hand, which the page speaks to itself.
@immutable
class AssistantRunner {
  const AssistantRunner.pool() : kind = 'pool', linkId = null, agentId = null;
  const AssistantRunner.ownAgent(this.linkId)
    : kind = 'own_agent',
      agentId = null;
  const AssistantRunner.provider(this.agentId)
    : kind = 'provider',
      linkId = null;

  final String kind;
  final String? linkId;

  /// The provider's or the hand-added agent's id, on a [AssistantRunner.provider].
  final String? agentId;

  /// Whether the conversation runs on an agent of the person's own, a relay or a provider's.
  bool get isOwnAgent => kind != 'pool';

  /// Whether the page itself speaks ACP to the agent.
  bool get isProvider => kind == 'provider';

  /// What the gateway is told: it knows relays and Pool. A conversation on a provider's agent is
  /// one of Pool's to it, which the page never sends a message on.
  Map<String, Object?> toJson() => isProvider
      ? const AssistantRunner.pool().toJson()
      : {'kind': kind, if (linkId != null) 'link_id': linkId};

  factory AssistantRunner.fromJson(Object? raw) {
    if (raw is Map && raw['kind'] == 'own_agent') {
      return AssistantRunner.ownAgent(raw['link_id'] as String?);
    }
    return const AssistantRunner.pool();
  }
}

/// Whether an own agent can be reached, as the gateway says it.
enum LinkStatus {
  connected('connected'),
  lost('lost');

  const LinkStatus(this.wire);
  final String wire;

  /// The status the gateway named, or null when it named none (a Pool conversation).
  static LinkStatus? fromWire(Object? raw) {
    for (final status in values) {
      if (status.wire == raw) return status;
    }
    return null;
  }
}

/// How an own-agent tool permission request is answered.
enum PermissionMode {
  manual('manual'),
  plan('plan'),
  auto('auto'),
  fullAccess('full_access');

  const PermissionMode(this.wire);
  final String wire;

  static PermissionMode fromWire(Object? raw) => values.firstWhere(
    (mode) => mode.wire == raw,
    orElse: () => PermissionMode.manual,
  );
}

@immutable
class AgentOptionChoice {
  const AgentOptionChoice({
    required this.value,
    required this.name,
    this.description,
  });

  final String value;
  final String name;
  final String? description;

  factory AgentOptionChoice.fromJson(Map<String, Object?> json) =>
      AgentOptionChoice(
        value: json['value'] as String? ?? '',
        name: json['name'] as String? ?? (json['value'] as String? ?? ''),
        description: json['description'] as String?,
      );
}

@immutable
class AgentConfigOption {
  const AgentConfigOption({
    required this.id,
    required this.name,
    required this.currentValue,
    required this.options,
    this.category,
  });

  final String id;
  final String name;
  final String? category;
  final String currentValue;
  final List<AgentOptionChoice> options;

  factory AgentConfigOption.fromJson(Map<String, Object?> json) =>
      AgentConfigOption(
        id: json['id'] as String? ?? '',
        name: json['name'] as String? ?? '',
        category: json['category'] as String?,
        currentValue: json['currentValue'] as String? ?? '',
        options: [
          for (final choice in json['options'] as List? ?? const [])
            if (choice is Map)
              AgentOptionChoice.fromJson(choice.cast<String, Object?>()),
        ],
      );
}

@immutable
class AgentOptions {
  const AgentOptions({
    this.model,
    this.effort,
    this.configOptions = const [],
    this.modeIds = const [],
    this.currentMode,
  });

  final String? model;
  final String? effort;
  final List<AgentConfigOption> configOptions;
  final List<String> modeIds;

  /// The mode the agent says it is in; a stricter choice of the person's is carried
  /// by the most restrictive mode it offers when it has none of that name.
  final String? currentMode;

  factory AgentOptions.fromJson(Object? raw) {
    if (raw is! Map) return const AgentOptions();
    final json = raw.cast<String, Object?>();
    return AgentOptions(
      model: json['model'] as String?,
      effort: json['effort'] as String?,
      configOptions: [
        for (final opt in json['config_options'] as List? ?? const [])
          if (opt is Map)
            AgentConfigOption.fromJson(opt.cast<String, Object?>()),
      ],
      modeIds: [
        for (final id in json['mode_ids'] as List? ?? const [])
          if (id is String) id,
      ],
      currentMode: json['current_mode'] as String?,
    );
  }
}

/// A conversation with Moneypenny: what was said, whether she is answering, and the
/// person's messages, confirmations and form submissions on their way.
class AssistantController extends ChangeNotifier {
  AssistantController({
    required this.token,
    required AssistantChannel Function() connect,
    this.connectTimeout = ChatSettings.defaultConnectTimeout,
    this.retryDelay = ChatSettings.defaultRetryDelay,
    this.retryMaxDelay = ChatSettings.defaultRetryMaxDelay,
    this._lastConversation,
    this.onConversation,
    this.initialRunner,
    this.initialFrom,
    this.providers,
  }) : _openChannel = connect;

  /// Connects the agents a provider offers and the ones added by hand; without it every
  /// conversation is Pool's or a relay's.
  final ProviderChats? providers;

  /// The person's access token, sent in the socket's first frame only.
  final String token;
  final AssistantChannel Function() _openChannel;

  /// How long the socket may take to say it is ready before the attempt counts as failed.
  final Duration connectTimeout;
  Timer? _connecting;

  /// The wait before the first reconnect after a socket fails; each next one doubles, up to
  /// [retryMaxDelay].
  final Duration retryDelay;

  /// The longest wait between reconnects.
  final Duration retryMaxDelay;
  Timer? _retry;
  late Duration _nextRetry = retryDelay;

  /// Universal Exports said this sign-in is no good, which trying again would not change.
  bool _refused = false;

  /// The conversation a new sign-in goes back to, until the first hello has asked for it.
  /// Universal Exports checks it is the person's, and opens a new one when it is not or is gone.
  Future<String?>? _lastConversation;

  /// Told the ID of each conversation Universal Exports opens here.
  final void Function(String id)? onConversation;

  AssistantChannel? _channel;
  StreamSubscription<String>? _subscription;
  String? conversationId;
  List<AssistantEntry> entries = const [];

  /// How many older entries Universal Exports kept but did not send.
  int earlier = 0;

  /// The bounds Universal Exports holds her views to, as it sent them.
  ViewLimits viewLimits = const ViewLimits();
  bool busy = false;

  /// What the conversation has used so far, in millionths of a dollar, retries included.
  int costMicroUsd = 0;

  /// The cost as dollars and cents, empty before anything was used.
  String get costLabel => costMicroUsd <= 0
      ? ''
      : 'Used \$${(costMicroUsd / 1000000).toStringAsFixed(2)} in this conversation';

  /// A password Universal Exports made for an account the person confirmed resetting, until the
  /// panel has shown it: it is never an entry of the conversation and never reaches Moneypenny.
  String? _reveal;

  /// Takes the waiting password, once.
  String? takeReveal() {
    final secret = _reveal;
    _reveal = null;
    return secret;
  }

  bool get hasReveal => _reveal != null;

  /// The person asked to stop the answer, and it has not stopped yet.
  bool stopping = false;
  bool connected = false;
  String? problem;

  /// Where this conversation runs, and own-agent settings/options when on a linked agent.
  AssistantRunner runner = const AssistantRunner.pool();

  /// What the gateway last said of the own agent's link; null on Pool, which has none.
  LinkStatus? link;

  /// The conversation runs on an own agent that the gateway says it cannot reach.
  bool get linkLost => runner.isOwnAgent && link == LinkStatus.lost;

  PermissionMode permissionMode = PermissionMode.manual;
  AgentOptions agentOptions = const AgentOptions();
  final AssistantRunner? initialRunner;
  final String? initialFrom;

  /// A socket is open or opening and has not said it is ready: neither connected nor failed.
  bool get connecting => _channel != null && !connected;

  /// The socket failed and it will be tried again, by itself, until it answers or the person says
  /// to stop.
  bool reconnecting = false;

  final _arrivals = StreamController<AssistantEntry>.broadcast(sync: true);

  /// Each entry as it arrives while the conversation is open; not those a reconnect sends
  /// again.
  Stream<AssistantEntry> get arrivals => _arrivals.stream;

  /// A message asked before the conversation was ready, sent when it is.
  ({String text, OoRoute? route})? _pending;

  /// The last message sent while connected, kept until the conversation shows it: a socket that
  /// dies before the log has it would lose it, so a `ready` whose entries lack it sends it once more.
  Map<String, Object?>? _unanswered;
  int _saidBefore = 0;

  int _said(Object? text) => entries
      .where((entry) => entry.role == 'person' && entry.text == text)
      .length;

  /// Opens the socket and says hello, resuming the last conversation when there is one.
  void open() {
    if (_channel != null) return;
    problem = null;
    _attempt();
  }

  void _attempt() {
    _retry?.cancel();
    _retry = null;
    final AssistantChannel channel;
    try {
      channel = _openChannel();
    } on Object {
      problem = 'The connection to Moneypenny failed.';
      _retryLater();
      return;
    }
    _channel = channel;
    _subscription = channel.incoming.listen(
      _receive,
      onError: (Object _) => _closed('The connection to Moneypenny failed.'),
      onDone: () => _closed(null),
    );
    _connecting = Timer(connectTimeout, () {
      unawaited(channel.close());
      _closed('Moneypenny did not answer.');
    });
    final last = _lastConversation;
    if (last == null) {
      _hello(channel);
      return;
    }
    _lastConversation = null;
    unawaited(
      last
          .then<void>((stored) => conversationId ??= stored)
          .catchError((Object _) {})
          .whenComplete(() {
            if (identical(_channel, channel)) _hello(channel);
          }),
    );
  }

  void _hello(AssistantChannel channel) {
    channel.send(
      jsonEncode({
        'type': 'hello',
        'token': token,
        'conversation': ?conversationId,
        'runner': ?initialRunner?.toJson(),
        'from': ?initialFrom,
      }),
    );
  }

  /// Tries the socket again now, whatever stopped it; a message asked meanwhile is still sent.
  void retry() {
    _refused = false;
    _nextRetry = retryDelay;
    open();
    notifyListeners();
  }

  /// Stops trying the socket again, until the person asks.
  void stopRetrying() {
    _retry?.cancel();
    _retry = null;
    reconnecting = false;
    final channel = _channel;
    if (channel != null && !connected) {
      _connecting?.cancel();
      _connecting = null;
      _subscription?.cancel();
      _subscription = null;
      _channel = null;
      unawaited(channel.close());
      problem ??= 'Not connected to Moneypenny.';
    }
    notifyListeners();
  }

  /// Waits, then tries again, unless the person or the sign-in said not to.
  void _retryLater() {
    reconnecting = !_refused;
    if (_refused) return;
    final wait = _nextRetry > retryMaxDelay ? retryMaxDelay : _nextRetry;
    _nextRetry = wait * 2;
    _retry = Timer(wait, () {
      _attempt();
      notifyListeners();
    });
  }

  void _closed(String? why) {
    _connecting?.cancel();
    _connecting = null;
    _subscription?.cancel();
    _subscription = null;
    _channel = null;
    connected = false;
    busy = false;
    final stopped = stopping;
    stopping = false;
    problem = why ?? problem ?? 'The connection to Moneypenny closed.';
    if (stopped) {
      reconnecting = false;
    } else {
      _retryLater();
    }
    notifyListeners();
  }

  void _receive(String frame) {
    final Map<String, Object?> message;
    try {
      message = (jsonDecode(frame) as Map).cast<String, Object?>();
    } on Object {
      return;
    }
    switch (message['type']) {
      case 'ready':
        _connecting?.cancel();
        _connecting = null;
        connected = true;
        problem = null;
        reconnecting = false;
        _nextRetry = retryDelay;
        conversationId = message['conversation'] as String?;
        if (conversationId case final id?) onConversation?.call(id);
        busy = message['busy'] == true;
        runner = AssistantRunner.fromJson(message['runner']);
        link = LinkStatus.fromWire(message['link']);
        permissionMode = PermissionMode.fromWire(message['permission_mode']);
        agentOptions = AgentOptions.fromJson(message['agent_options']);
        costMicroUsd =
            ((message['usage'] as Map?)?['cost_micro_usd'] as num?)?.toInt() ??
            0;
        stopping = false;
        earlier = (message['earlier'] as num?)?.toInt() ?? 0;
        viewLimits = ViewLimits.fromJson(message['view_limits']);
        entries = [
          for (final entry in message['entries'] as List? ?? const [])
            AssistantEntry.fromJson((entry as Map).cast<String, Object?>()),
        ];
        _adoptProvider();
        _resendUnanswered();
        if (_pending case final pending?) {
          _pending = null;
          _channel?.send(
            jsonEncode({
              'type': 'message',
              'text': pending.text,
              if (pending.route case final route?) 'route': route.toJson(),
            }),
          );
        }
      case 'entry':
        final entry = AssistantEntry.fromJson(
          (message['entry'] as Map).cast<String, Object?>(),
        );
        entries = [...entries, entry];
        if (entry.role == 'person' && entry.text == _unanswered?['text']) {
          _unanswered = null;
        }
        if (entry.role == 'person' && _noticeAfterEcho != null) {
          entries = [
            ...entries,
            AssistantEntry(
              role: 'notice',
              text: _noticeAfterEcho!,
              at: entry.at,
            ),
          ];
          _noticeAfterEcho = null;
        }
        notifyListeners();
        _arrivals.add(entry);
        return;
      case 'proposal':
        final proposal = (message['proposal'] as Map).cast<String, Object?>();
        entries = [
          for (final entry in entries)
            entry.role == 'proposal' && entry.id == proposal['id']
                ? entry.withData(proposal)
                : entry,
        ];
      case 'permission':
        final permission = (message['permission'] as Map)
            .cast<String, Object?>();
        entries = [
          for (final entry in entries)
            entry.role == 'permission' && entry.id == permission['id']
                ? entry.withData(permission)
                : entry,
        ];
      case 'append':
        final more = message['text'] as String? ?? '';
        if (more.isNotEmpty &&
            entries.isNotEmpty &&
            entries.last.role == 'moneypenny' &&
            entries.last.data == null) {
          entries = [
            ...entries.sublist(0, entries.length - 1),
            entries.last.withText('${entries.last.text}$more'),
          ];
        }
      case 'link':
        link = LinkStatus.fromWire(message['link']);
      case 'permission_mode':
        permissionMode = PermissionMode.fromWire(message['permission_mode']);
      case 'agent_options':
        agentOptions = AgentOptions.fromJson(message['agent_options']);
      case 'reveal':
        _reveal = message['secret'] as String?;
      case 'busy':
        busy = message['busy'] == true;
        if (!busy) stopping = false;
      case 'interrupt':
        // `stopping: false` means nothing was being answered any more.
        stopping = busy && message['stopping'] == true;
      case 'error':
        problem = message['message'] as String? ?? 'Moneypenny refused that.';
        _refused = _refused || message['code'] == 'unauthorized';
      default:
        return;
    }
    notifyListeners();
  }

  void _send(Map<String, Object?> frame) {
    final channel = _channel;
    if (channel == null) {
      problem = 'Not connected to Moneypenny.';
      notifyListeners();
      return;
    }
    problem = null;
    channel.send(jsonEncode(frame));
    notifyListeners();
  }

  /// Sends a message, with the [route] of the page the person is on and the [images] they
  /// added to it.
  ///
  /// [notice] is shown right after the message, once it is in the conversation; it is not
  /// kept by Universal Exports, so a reconnect drops it.
  void say(
    String text, {
    OoRoute? route,
    List<OutgoingImage> images = const [],
    String? notice,
  }) {
    if (text.trim().isEmpty) return;
    if (runner.isProvider) {
      _sayToProvider(text, route);
      return;
    }
    _noticeAfterEcho = notice;
    final frame = <String, Object?>{
      'type': 'message',
      'text': text,
      if (route != null) 'route': route.toJson(),
      if (images.isNotEmpty)
        'images': [for (final image in images) image.toJson()],
    };
    if (connected) {
      _unanswered = frame;
      _saidBefore = _said(text);
    }
    _send(frame);
  }

  /// Sends the last message again, once, when the conversation `ready` just read does not end
  /// with it: the socket died before it was logged.
  void _resendUnanswered() {
    final frame = _unanswered;
    if (frame == null) return;
    _unanswered = null;
    // The same words said before are not this message: it is logged when there are more of them.
    if (_said(frame['text']) > _saidBefore) return;
    _channel?.send(jsonEncode(frame));
  }

  String? _noticeAfterEcho;

  /// Sends a message now when the conversation is ready, else opens it and sends the
  /// message once Universal Exports says it is ready.
  void ask(String text, {OoRoute? route}) {
    if (text.trim().isEmpty) return;
    if (connected) {
      say(text, route: route);
      return;
    }
    _pending = (text: text, route: route);
    open();
  }

  void confirm(String proposalId) =>
      _send({'type': 'confirm', 'proposal': proposalId});

  void cancel(String proposalId) =>
      _send({'type': 'cancel', 'proposal': proposalId});

  void answerPermission(String requestId, {required bool allow}) {
    if (_asks.containsKey(requestId)) {
      _answerAsk(requestId, allow: allow);
      return;
    }
    _send({'type': 'permission', 'request': requestId, 'allow': allow});
  }

  void setPermissionMode(PermissionMode mode) {
    if (runner.isProvider) {
      permissionMode = mode;
      _run?.mode = mode;
      unawaited(_sendProviderMode(_run, mode));
      notifyListeners();
      return;
    }
    _send({'type': 'set_mode', 'mode': mode.wire});
  }

  /// Tells the agent of a provider conversation the mode the person chose, through
  /// `session/set_mode`, as the gateway does for a relay: the agent's own id for it, else the
  /// strictest of the modes it offers that is at least as strict, and nothing when none is. The
  /// page keeps answering its requests by [mode] either way.
  Future<void> _sendProviderMode(_ProviderRun? run, PermissionMode mode) async {
    if (run == null || run.lost) return;
    final id = agentModeFor(mode, run.session.session.modeIds);
    if (id == null) return;
    try {
      await run.session.acp.setMode(run.sessionId, id);
    } on Object {
      // The agent keeps its own mode; the page still decides what it lets through.
    }
  }

  void setConfigOption(String configId, String value) {
    if (runner.isProvider) {
      unawaited(_setProviderOption(configId, value));
      return;
    }
    _send({'type': 'set_config_option', 'config_id': configId, 'value': value});
  }

  void submit(String viewId, Map<String, Object?> values) =>
      _send({'type': 'submit', 'view': viewId, 'values': values});

  /// Stops the answer Moneypenny is giving; the conversation shows when it has stopped.
  void interrupt() {
    if (!busy || stopping) return;
    if (runner.isProvider) {
      final run = _run;
      if (run == null) return;
      stopping = true;
      unawaited(
        run.session.acp.cancel(run.sessionId).catchError((Object _) {}),
      );
      notifyListeners();
      return;
    }
    stopping = _channel != null;
    _send({'type': 'interrupt'});
  }

  /// Starts a new conversation, optionally targeting a specific runner or continuing from another.
  void startOver({AssistantRunner? runner, String? from}) {
    // The conversation on a provider's agent ends with this one: its token is withdrawn.
    _endProvider();
    _wantedProvider = runner != null && runner.isProvider ? runner : null;
    _send({'type': 'new', 'runner': ?runner?.toJson(), 'from': ?from});
  }

  // ---- A conversation on an agent the page speaks ACP to ----

  bool _disposed = false;
  AssistantRunner? _wantedProvider;
  AssistantRunner? _opening;
  _ProviderRun? _run;
  final _local = <AssistantEntry>[];
  final _asks =
      <String, ({Completer<String?> done, PermissionAsk ask, Timer timer})>{};
  int _askCount = 0;
  bool _streaming = false;

  double _now() => ooClock().millisecondsSinceEpoch / 1000;

  /// After a `ready`: starts the provider conversation the person asked for, or puts back the
  /// one that is running (a reconnect of the socket does not end it).
  void _adoptProvider() {
    final wanted = _wantedProvider;
    if (wanted != null) {
      _wantedProvider = null;
      runner = wanted;
      link = null;
      permissionMode = PermissionMode.manual;
      agentOptions = const AgentOptions();
      _local.clear();
      unawaited(_openProvider(wanted));
      return;
    }
    final run = _run;
    if (run != null) {
      runner = run.runner;
      link = run.lost ? LinkStatus.lost : LinkStatus.connected;
      permissionMode = run.mode;
      agentOptions = run.options;
      busy = run.busy;
      entries = _merged(entries, _local);
    } else if (_opening != null) {
      runner = _opening!;
      link = null;
    }
  }

  List<AssistantEntry> _merged(
    List<AssistantEntry> theirs,
    List<AssistantEntry> mine,
  ) {
    final all = [...theirs, ...mine];
    final order = {for (final (i, e) in all.indexed) e: i};
    all.sort((a, b) {
      final byTime = a.at.compareTo(b.at);
      return byTime != 0 ? byTime : order[a]!.compareTo(order[b]!);
    });
    return all;
  }

  Future<void> _openProvider(AssistantRunner wanted) async {
    final chats = providers;
    final conversation = conversationId;
    final id = wanted.agentId;
    if (chats == null || conversation == null || id == null) return;
    _opening = wanted;
    problem = null;
    notifyListeners();
    try {
      final session = await chats.open(id, conversation: conversation);
      if (_disposed || !identical(_opening, wanted)) {
        await chats.end(session);
        return;
      }
      final run = _ProviderRun(session, wanted)
        ..mode = PermissionMode.manual
        ..options = _optionsOf(session.session);
      session.acp.onPermission = _askPermission;
      run.notices = session.acp.notices.listen(_noticed);
      unawaited(session.acp.ended.then((_) => _providerEnded(run)));
      _run = run;
      _opening = null;
      permissionMode = PermissionMode.manual;
      agentOptions = run.options;
      link = LinkStatus.connected;
      unawaited(_sendProviderMode(run, run.mode));
      if (session.mcp case McpWithheld(:final reason)) {
        _putLocal(AssistantEntry(role: 'notice', text: reason, at: _now()));
      }
    } on Object catch (error) {
      if (!identical(_opening, wanted) || _disposed) return;
      _opening = null;
      problem = '$error';
      link = LinkStatus.lost;
    }
    notifyListeners();
  }

  /// Ends the conversation on a provider's agent: withdraws its token and closes the connection.
  void _endProvider() {
    final run = _run;
    _run = null;
    _opening = null;
    run?.notices?.cancel();
    if (run != null) {
      unawaited(
        (providers?.end(run.session) ?? Future<void>.value()).catchError(
          (Object _) {},
        ),
      );
    }
    for (final pending in _asks.values) {
      pending.timer.cancel();
      if (!pending.done.isCompleted) pending.done.complete(null);
    }
    _asks.clear();
    _local.clear();
    _streaming = false;
  }

  void _providerEnded(_ProviderRun run) {
    if (!identical(_run, run) || _disposed) return;
    run
      ..lost = true
      ..busy = false;
    busy = false;
    stopping = false;
    link = LinkStatus.lost;
    for (final pending in _asks.values) {
      pending.timer.cancel();
      if (!pending.done.isCompleted) pending.done.complete(null);
    }
    _asks.clear();
    notifyListeners();
  }

  AgentOptions _optionsOf(OpenedSession opened) {
    final options = [
      for (final option in opened.options)
        AgentConfigOption(
          id: option.id,
          name: option.name,
          category: option.category,
          currentValue: option.current ?? '',
          options: [
            for (final value in option.values)
              AgentOptionChoice(value: value, name: value),
          ],
        ),
    ];
    if (opened.models.isNotEmpty &&
        !options.any((option) => option.category == 'model')) {
      options.add(
        AgentConfigOption(
          id: _modelOption,
          name: 'Model',
          category: 'model',
          currentValue: opened.currentModel ?? '',
          options: [
            for (final model in opened.models)
              AgentOptionChoice(value: model, name: model),
          ],
        ),
      );
    }
    return AgentOptions(configOptions: options);
  }

  static const _modelOption = 'model';

  Future<void> _setProviderOption(String configId, String value) async {
    final run = _run;
    if (run == null || run.lost) return;
    final acp = run.session.acp;
    try {
      final fromConfig = run.session.session.options.any(
        (option) => option.id == configId,
      );
      if (fromConfig) {
        await acp.setConfigOption(run.sessionId, configId, value);
      } else if (configId == _modelOption) {
        await acp.setModel(run.sessionId, value);
      } else {
        return;
      }
      if (!identical(_run, run)) return;
      run.options = AgentOptions(
        configOptions: [
          for (final option in run.options.configOptions)
            option.id == configId
                ? AgentConfigOption(
                    id: option.id,
                    name: option.name,
                    category: option.category,
                    currentValue: value,
                    options: option.options,
                  )
                : option,
        ],
      );
      agentOptions = run.options;
    } on Object catch (error) {
      problem = '$error';
    }
    notifyListeners();
  }

  /// Puts [entry] at the end of the conversation, and keeps it across a reconnect of the socket.
  void _putLocal(AssistantEntry entry) {
    _local.add(entry);
    entries = [...entries, entry];
  }

  void _noticed(SessionNotice notice) {
    final update = notice.update;
    switch (update['sessionUpdate']) {
      case 'agent_message_chunk':
        final content = update['content'];
        final text = content is Map ? content['text'] as String? : null;
        if (text == null || text.isEmpty) return;
        if (_streaming &&
            _local.isNotEmpty &&
            _local.last.role == 'moneypenny') {
          final old = _local.last;
          final grown = old.withText('${old.text}$text');
          _local[_local.length - 1] = grown;
          entries = [
            for (final entry in entries) identical(entry, old) ? grown : entry,
          ];
        } else {
          _putLocal(AssistantEntry(role: 'moneypenny', text: text, at: _now()));
          _streaming = true;
        }
      case 'tool_call':
        final title = update['title'] as String?;
        if (title == null || title.isEmpty) return;
        _streaming = false;
        _putLocal(AssistantEntry(role: 'tools', text: title, at: _now()));
      default:
        return;
    }
    notifyListeners();
  }

  void _sayToProvider(String text, OoRoute? route) {
    final run = _run;
    if (run == null || run.lost || link != LinkStatus.connected) {
      problem = 'Your agent is not connected.';
      notifyListeners();
      return;
    }
    if (busy) return;
    _streaming = false;
    problem = null;
    _putLocal(AssistantEntry(role: 'person', text: text, at: _now()));
    busy = true;
    run.busy = true;
    notifyListeners();
    unawaited(
      run.session.acp
          .prompt(
            run.sessionId,
            text,
            context: providerContext(route?.toJson()),
          )
          .then((stop) {
            if (stop == 'cancelled') {
              _putLocal(
                AssistantEntry(role: 'notice', text: 'Stopped.', at: _now()),
              );
            }
          })
          .catchError((Object error) {
            if (identical(_run, run)) problem = '$error';
          })
          .whenComplete(() {
            run.busy = false;
            if (!identical(_run, run)) return;
            busy = false;
            stopping = false;
            notifyListeners();
          }),
    );
  }

  /// A tool request of the agent: let through, refused or asked of the person, by the mode.
  Future<String?> _askPermission(PermissionAsk ask) {
    // Only the open session's requests, while its prompt is in flight, are answered: the page is
    // the only thing that enforces the modes, and an agent may not ask about another session or
    // between turns.
    final run = _run;
    if (run == null || !run.busy || ask.sessionId != run.sessionId) {
      return Future.value(null);
    }
    final verdict = permissionVerdict(permissionMode, ask.kind);
    // An agent that offers nothing to allow with is refused, never asked for what it cannot do.
    if (verdict == PermissionVerdict.allow && ask.allowing == null ||
        verdict == PermissionVerdict.refuse) {
      return Future.value(ask.refusing?.id);
    }
    if (verdict == PermissionVerdict.allow) {
      // A permanent allowance given by a mode is said in the conversation.
      if (ask.permanent) {
        _putLocal(
          AssistantEntry(
            role: 'notice',
            text: 'Allowed ${ask.title}. $permanentAllowanceNote',
            at: _now(),
          ),
        );
        notifyListeners();
      }
      return Future.value(ask.allowing?.id);
    }
    final id = 'ask-${++_askCount}';
    final done = Completer<String?>();
    final timer = Timer(providerPermissionTtl, () {
      if (_asks.remove(id) case final pending?) {
        if (!pending.done.isCompleted) {
          pending.done.complete(pending.ask.refusing?.id);
        }
        _setAsk(id, 'expired');
        notifyListeners();
      }
    });
    _asks[id] = (done: done, ask: ask, timer: timer);
    _streaming = false;
    _putLocal(
      AssistantEntry(
        role: 'permission',
        text: ask.title,
        at: _now(),
        data: {
          'id': id,
          'title': ask.title,
          'kind': ?ask.kind,
          'input': ask.input,
          'allow_label': ask.permanent ? 'Allow permanently' : 'Allow once',
          'note': ?(ask.permanent ? permanentAllowanceNote : null),
          'status': 'pending',
          'expires_at': _now() + providerPermissionTtl.inSeconds,
        },
      ),
    );
    notifyListeners();
    return done.future;
  }

  void _answerAsk(String id, {required bool allow}) {
    final pending = _asks.remove(id);
    if (pending == null) return;
    pending.timer.cancel();
    final ask = pending.ask;
    final choice = allow ? ask.allowing : ask.refusing;
    if (!pending.done.isCompleted) pending.done.complete(choice?.id);
    _setAsk(id, allow ? 'allowed' : 'refused');
    notifyListeners();
  }

  /// Sets the status of the local permission card [id].
  void _setAsk(String id, String status) {
    AssistantEntry changed(AssistantEntry entry) =>
        entry.withData({...?entry.data, 'status': status});
    bool mine(AssistantEntry entry) =>
        entry.role == 'permission' && entry.id == id;
    for (var i = 0; i < _local.length; i++) {
      if (mine(_local[i])) _local[i] = changed(_local[i]);
    }
    entries = [
      for (final entry in entries) mine(entry) ? changed(entry) : entry,
    ];
  }

  @override
  void dispose() {
    _disposed = true;
    _endProvider();
    _connecting?.cancel();
    _retry?.cancel();
    _subscription?.cancel();
    unawaited(_arrivals.close());
    final channel = _channel;
    _channel = null;
    unawaited(channel?.close());
    super.dispose();
  }
}

/// A conversation running on a provider's agent: its session and what the person chose for it.
class _ProviderRun {
  _ProviderRun(this.session, this.runner);

  final ProviderSession session;
  final AssistantRunner runner;
  StreamSubscription<SessionNotice>? notices;
  PermissionMode mode = PermissionMode.manual;
  AgentOptions options = const AgentOptions();
  bool lost = false;
  bool busy = false;

  String get sessionId => session.session.sessionId;
}

/// What a permission mode does with a tool request of [kind] from an agent the page speaks to:
/// let it through, refuse it, or ask the person. The modes mean what they mean on a relay.
PermissionVerdict permissionVerdict(PermissionMode mode, String? kind) {
  // A fetch sends the machine's data out, so Plan refuses it; Auto lets it through.
  const looking = {'read', 'search', 'think'};
  return switch (mode) {
    PermissionMode.manual => PermissionVerdict.ask,
    PermissionMode.plan =>
      looking.contains(kind)
          ? PermissionVerdict.allow
          : PermissionVerdict.refuse,
    PermissionMode.auto =>
      looking.contains(kind) || kind == 'fetch' || kind == 'edit'
          ? PermissionVerdict.allow
          : PermissionVerdict.ask,
    PermissionMode.fullAccess => PermissionVerdict.allow,
  };
}

enum PermissionVerdict { allow, refuse, ask }

/// What the card and the conversation say when the only allowance an agent offers is its
/// permanent one; the gateway says the same on a relay.
const permanentAllowanceNote = 'This allows it permanently in your agent.';

/// The agent's mode that carries [mode]: its own id when it offers it, else the strictest of the
/// offered modes that are at least as strict (plan, manual, auto, full access). Never a laxer
/// one; null when none is strict enough, and nothing is then sent.
String? agentModeFor(PermissionMode mode, List<String> offered) {
  if (offered.contains(mode.wire)) return mode.wire;
  const strictestFirst = [
    PermissionMode.plan,
    PermissionMode.manual,
    PermissionMode.auto,
    PermissionMode.fullAccess,
  ];
  final wanted = strictestFirst.indexOf(mode);
  for (final stricter in strictestFirst.take(wanted)) {
    if (offered.contains(stricter.wire)) return stricter.wire;
  }
  return null;
}
