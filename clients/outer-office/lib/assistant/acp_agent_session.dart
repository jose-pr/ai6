import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';

import 'agent_sources.dart';

/// An agent said no to a request, or the connection ended before it answered.
class AcpFailure implements Exception {
  const AcpFailure(this.message, {this.code});

  final String message;
  final int? code;

  @override
  String toString() => message;
}

/// What an agent's `initialize` answer says it accepts.
@immutable
class AgentInit {
  const AgentInit({
    this.mcpHttp = false,
    this.embeddedContext = false,
    this.loadSession = false,
    this.resumeSession = false,
    this.name,
  });

  /// `agentCapabilities.mcpCapabilities.http`: it accepts an `http` MCP server in `session/new`.
  final bool mcpHttp;

  /// `agentCapabilities.promptCapabilities.embeddedContext`.
  final bool embeddedContext;

  /// `agentCapabilities.loadSession`.
  final bool loadSession;

  /// `agentCapabilities.sessionCapabilities.resume`.
  final bool resumeSession;

  /// `agentInfo.name`, when it says.
  final String? name;

  factory AgentInit.fromResult(Map<String, Object?> result) {
    Map<String, Object?> table(Object? value) =>
        value is Map ? value.cast<String, Object?>() : const {};
    final capabilities = table(result['agentCapabilities']);
    return AgentInit(
      mcpHttp: table(capabilities['mcpCapabilities'])['http'] == true,
      embeddedContext:
          table(capabilities['promptCapabilities'])['embeddedContext'] == true,
      loadSession: capabilities['loadSession'] == true,
      resumeSession:
          table(capabilities['sessionCapabilities'])['resume'] != null,
      name: table(result['agentInfo'])['name'] as String?,
    );
  }
}

/// A choice an agent offers in `session/new`: a model, a thought level or another option.
@immutable
class ConfigOption {
  const ConfigOption({
    required this.id,
    required this.name,
    required this.category,
    required this.current,
    required this.values,
  });

  final String id;
  final String name;

  /// `model`, `thought_level` or another category; null when the agent names none.
  final String? category;
  final String? current;

  /// The values the agent accepts, by id.
  final List<String> values;
}

/// What `session/new` (or `session/resume`) gave back.
@immutable
class OpenedSession {
  const OpenedSession({
    required this.sessionId,
    this.options = const [],
    this.models = const [],
    this.currentModel,
    this.modeIds = const [],
    this.currentMode,
  });

  final String sessionId;

  /// The options the agent describes (`configOptions`).
  final List<ConfigOption> options;

  /// Model ids of an agent that offers them as `models.availableModels`.
  final List<String> models;
  final String? currentModel;

  /// The ids of the modes the agent offers (`modes.availableModes`).
  final List<String> modeIds;

  /// The mode the agent says it is in (`modes.currentModeId`).
  final String? currentMode;
}

/// One notification of the agent about a session.
@immutable
class SessionNotice {
  const SessionNotice(this.sessionId, this.update);

  final String sessionId;

  /// The `update` object as the agent sent it.
  final Map<String, Object?> update;
}

/// One choice an agent offers for a tool request: `allow_once`, `allow_always`, `reject_once` or
/// `reject_always`.
@immutable
class PermissionChoice {
  const PermissionChoice({
    required this.id,
    required this.name,
    required this.kind,
  });

  final String id;
  final String name;
  final String kind;

  bool get allows => kind.startsWith('allow');
}

/// A tool request of the agent that waits for the person, from `session/request_permission`.
@immutable
class PermissionAsk {
  const PermissionAsk({
    required this.sessionId,
    required this.callId,
    required this.title,
    required this.kind,
    required this.input,
    required this.choices,
  });

  final String sessionId;
  final String callId;
  final String title;

  /// The tool's kind (`read`, `edit`, `delete`, `move`, `search`, `execute`, `think`, `fetch`,
  /// `other`), when the agent says.
  final String? kind;

  /// The tool's input as text, when the agent sends it.
  final String input;
  final List<PermissionChoice> choices;

  /// The choice that lets this one request through: the agent's "allow once", and only when it
  /// offers none, its "allow always". Null when it offers neither.
  PermissionChoice? get allowing =>
      _pick('allow_once') ?? _pick('allow_always');

  /// Whether the only way through is the agent's "allow always", which the agent remembers.
  bool get permanent => _pick('allow_once') == null && allowing != null;

  /// The choice that refuses this request, once or always; null when the agent offers none.
  PermissionChoice? get refusing =>
      _pick('reject_once') ?? _pick('reject_always');

  PermissionChoice? _pick(String kind) {
    for (final choice in choices) {
      if (choice.kind == kind) return choice;
    }
    return null;
  }
}

/// Answers a [PermissionAsk]: the id of the choice taken, or null to cancel it.
typedef PermissionHandler = Future<String?> Function(PermissionAsk ask);

/// The page's end of ACP over one [AgentConnection]. The page declares no client capability: an
/// agent that asks it to read a file or run a terminal is refused, as a provider would refuse it.
class AcpAgentSession {
  AcpAgentSession(this._connection, {this.onPermission}) {
    _listening = _connection.messages.listen(
      _received,
      onDone: () => _ended('The connection to the agent ended.'),
    );
  }

  final AgentConnection _connection;

  /// Answers the agent's tool requests; without it every request of the agent is refused as an
  /// unknown method, as a page that declares no client capability does.
  PermissionHandler? onPermission;
  late final StreamSubscription<String> _listening;
  final _pending = <int, Completer<Map<String, Object?>>>{};
  final _notices = StreamController<SessionNotice>.broadcast();
  int _next = 1;
  bool _over = false;
  final _contextSent = <String>{};

  /// What the agent says about its sessions.
  Stream<SessionNotice> get notices => _notices.stream;

  final _endedBy = Completer<String>();

  /// Completes, with why, when the connection ends: by the agent, the provider or the page.
  Future<String> get ended => _endedBy.future;

  void _ended(String why) {
    _over = true;
    if (!_endedBy.isCompleted) _endedBy.complete(why);
    for (final waiting in _pending.values) {
      if (!waiting.isCompleted) waiting.completeError(AcpFailure(why));
    }
    _pending.clear();
    unawaited(_notices.close());
  }

  Future<void> _askPermission(Object id, Object? params) async {
    final ask = _parseAsk(params);
    String? chosen;
    if (ask != null) {
      try {
        chosen = await onPermission!(ask);
      } on Object {
        chosen = null;
      }
    }
    await _write({
      'jsonrpc': '2.0',
      'id': id,
      'result': {
        'outcome': chosen == null
            ? {'outcome': 'cancelled'}
            : {'outcome': 'selected', 'optionId': chosen},
      },
    });
  }

  static PermissionAsk? _parseAsk(Object? params) {
    if (params is! Map) return null;
    final call = params['toolCall'];
    final tool = call is Map ? call.cast<String, Object?>() : const {};
    final raw = tool['rawInput'];
    return PermissionAsk(
      sessionId: params['sessionId'] as String? ?? '',
      callId: tool['toolCallId'] as String? ?? '',
      title: tool['title'] as String? ?? 'A tool request',
      kind: tool['kind'] as String?,
      input: raw == null ? '' : (raw is String ? raw : jsonEncode(raw)),
      choices: [
        for (final option in (params['options'] as List?) ?? const [])
          if (option is Map && option['optionId'] is String)
            PermissionChoice(
              id: option['optionId'] as String,
              name: option['name'] as String? ?? '',
              kind: option['kind'] as String? ?? '',
            ),
      ],
    );
  }

  void _received(String text) {
    final Object? message;
    try {
      message = jsonDecode(text);
    } on FormatException {
      return;
    }
    if (message is! Map) return;
    final body = message.cast<String, Object?>();
    final method = body['method'];
    final id = body['id'];
    if (method is String) {
      if (id != null) {
        if (method == 'session/request_permission' && onPermission != null) {
          unawaited(_askPermission(id, body['params']));
          return;
        }
        // A request of the agent: the page has nothing to give it.
        unawaited(
          _write({
            'jsonrpc': '2.0',
            'id': id,
            'error': {'code': -32601, 'message': 'Method not found'},
          }),
        );
        return;
      }
      if (method == 'session/update') {
        final params = body['params'];
        if (params is Map && params['update'] is Map) {
          _notices.add(
            SessionNotice(
              params['sessionId'] as String? ?? '',
              (params['update'] as Map).cast<String, Object?>(),
            ),
          );
        }
      }
      return;
    }
    if (id is int) {
      final waiting = _pending.remove(id);
      if (waiting == null) return;
      final error = body['error'];
      if (error is Map) {
        waiting.completeError(
          AcpFailure(
            error['message'] as String? ?? 'The agent refused the request.',
            code: error['code'] as int?,
          ),
        );
      } else {
        waiting.complete(
          (body['result'] as Map?)?.cast<String, Object?>() ?? const {},
        );
      }
    }
  }

  Future<void> _write(Map<String, Object?> message) =>
      _connection.send(jsonEncode(message));

  Future<Map<String, Object?>> _call(
    String method,
    Map<String, Object?> params,
  ) {
    if (_over) {
      return Future.error(const AcpFailure('The connection has ended.'));
    }
    final id = _next++;
    final waiting = Completer<Map<String, Object?>>();
    _pending[id] = waiting;
    unawaited(
      _write({'jsonrpc': '2.0', 'id': id, 'method': method, 'params': params})
          .catchError((Object error) {
            _pending.remove(id);
            if (!waiting.isCompleted) {
              waiting.completeError(AcpFailure('$error'));
            }
          }),
    );
    return waiting.future;
  }

  /// `initialize`: agrees ACP version 1 and learns what the agent accepts.
  Future<AgentInit> initialize() async => AgentInit.fromResult(
    await _call('initialize', {
      'protocolVersion': 1,
      'clientCapabilities': <String, Object?>{},
      'clientInfo': {'name': 'outer-office', 'version': '1'},
    }),
  );

  OpenedSession _opened(String sessionId, Map<String, Object?> result) {
    final options = <ConfigOption>[];
    for (final raw in (result['configOptions'] as List?) ?? const []) {
      if (raw is! Map) continue;
      final option = raw.cast<String, Object?>();
      final values = <String>[];
      for (final entry in (option['options'] as List?) ?? const []) {
        if (entry is Map && entry['value'] is String) {
          values.add(entry['value'] as String);
        }
      }
      options.add(
        ConfigOption(
          id: option['id'] as String? ?? '',
          name: option['name'] as String? ?? '',
          category: option['category'] as String?,
          current: option['currentValue'] as String?,
          values: values,
        ),
      );
    }
    final models = result['models'];
    final modes = result['modes'];
    return OpenedSession(
      modeIds: modes is Map
          ? [
              for (final mode in (modes['availableModes'] as List?) ?? [])
                if (mode is Map && mode['id'] is String) mode['id'] as String,
            ]
          : const [],
      currentMode: modes is Map ? modes['currentModeId'] as String? : null,
      sessionId: sessionId,
      options: options,
      models: models is Map
          ? [
              for (final model in (models['availableModels'] as List?) ?? [])
                if (model is Map && model['modelId'] is String)
                  model['modelId'] as String,
            ]
          : const [],
      currentModel: models is Map ? models['currentModelId'] as String? : null,
    );
  }

  /// `session/new` with [mcpServers] as the entries the agent is to use. The working folder is the
  /// provider's to give; the page sends a placeholder it ignores.
  Future<OpenedSession> newSession({
    List<Map<String, Object?>> mcpServers = const [],
  }) async {
    final result = await _call('session/new', {
      'cwd': '/',
      'mcpServers': mcpServers,
    });
    final id = result['sessionId'];
    if (id is! String) throw const AcpFailure('The agent gave no session.');
    return _opened(id, result);
  }

  /// `session/resume` of a session the page opened earlier, or `session/load` when the agent has
  /// no resume. Throws [AcpFailure] when the agent no longer has it.
  Future<OpenedSession> resume(
    String sessionId,
    AgentInit init, {
    List<Map<String, Object?>> mcpServers = const [],
  }) async {
    final method = init.resumeSession ? 'session/resume' : 'session/load';
    if (!init.resumeSession && !init.loadSession) {
      throw const AcpFailure('The agent cannot resume a session.');
    }
    final result = await _call(method, {
      'sessionId': sessionId,
      'cwd': '/',
      'mcpServers': mcpServers,
    });
    return _opened(sessionId, result);
  }

  /// `session/set_model`.
  Future<void> setModel(String sessionId, String modelId) async {
    await _call('session/set_model', {
      'sessionId': sessionId,
      'modelId': modelId,
    });
  }

  /// `session/set_mode`.
  Future<void> setMode(String sessionId, String modeId) async {
    await _call('session/set_mode', {'sessionId': sessionId, 'modeId': modeId});
  }

  /// `session/set_config_option` of a model or thought-level option.
  Future<void> setConfigOption(
    String sessionId,
    String optionId,
    String value,
  ) async {
    await _call('session/set_config_option', {
      'sessionId': sessionId,
      'configId': optionId,
      'value': value,
    });
  }

  /// `session/prompt`. The first prompt of a session carries [context] (her context and the
  /// page's scope) as text blocks ahead of [text]: ACP gives a page no system prompt. Returns the
  /// agent's stop reason.
  Future<String> prompt(
    String sessionId,
    String text, {
    List<String> context = const [],
  }) async {
    final first = _contextSent.add(sessionId);
    final result = await _call('session/prompt', {
      'sessionId': sessionId,
      'prompt': [
        if (first)
          for (final block in context) {'type': 'text', 'text': block},
        {'type': 'text', 'text': text},
      ],
    });
    return result['stopReason'] as String? ?? 'end_turn';
  }

  /// `session/cancel`: a notification, so there is no answer.
  Future<void> cancel(String sessionId) => _write({
    'jsonrpc': '2.0',
    'method': 'session/cancel',
    'params': {'sessionId': sessionId},
  });

  /// Ends the connection.
  Future<void> close() async {
    await _connection.close();
    await _listening.cancel();
    _ended('The connection was closed.');
  }
}
