import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

import '../routes/browser_link.dart';
import '../routes/oo_route.dart';
import '../routes/socket_uri.dart';
import '../settings/oo_config.dart' show ChatSettings;
import 'assistant_view.dart' show ViewLimits;
import 'images.dart' show OutgoingImage;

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

/// Where a Moneypenny conversation runs: the Station pool or a linked own agent.
@immutable
class AssistantRunner {
  const AssistantRunner.pool() : kind = 'pool', linkId = null;
  const AssistantRunner.ownAgent(this.linkId) : kind = 'own_agent';

  final String kind;
  final String? linkId;

  bool get isOwnAgent => kind == 'own_agent';

  Map<String, Object?> toJson() => {
    'kind': kind,
    if (linkId != null) 'link_id': linkId,
  };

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
  }) : _openChannel = connect;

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

  void answerPermission(String requestId, {required bool allow}) =>
      _send({'type': 'permission', 'request': requestId, 'allow': allow});

  void setPermissionMode(PermissionMode mode) =>
      _send({'type': 'set_mode', 'mode': mode.wire});

  void setConfigOption(String configId, String value) => _send({
    'type': 'set_config_option',
    'config_id': configId,
    'value': value,
  });

  void submit(String viewId, Map<String, Object?> values) =>
      _send({'type': 'submit', 'view': viewId, 'values': values});

  /// Stops the answer Moneypenny is giving; the conversation shows when it has stopped.
  void interrupt() {
    if (!busy || stopping) return;
    stopping = _channel != null;
    _send({'type': 'interrupt'});
  }

  /// Starts a new conversation, optionally targeting a specific runner or continuing from another.
  void startOver({AssistantRunner? runner, String? from}) =>
      _send({'type': 'new', 'runner': ?runner?.toJson(), 'from': ?from});

  @override
  void dispose() {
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
