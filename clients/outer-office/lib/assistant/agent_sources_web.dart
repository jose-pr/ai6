import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';

import 'package:web/web.dart' as web;

import 'agent_sources.dart';

/// `document.acp`: the registry every browser provider joins. It is found by the `acp:ready`
/// event, never by the property alone, which page markup can shadow.
BrowserAgents? browserAgents() => _Registry();

String? _text(JSObject object, String key) =>
    (object[key] as JSString?)?.toDart;

class _Registry implements BrowserAgents {
  _Registry() {
    _heard = ((web.Event event) {
      _adopt(((event as web.CustomEvent).detail as JSObject?)?['acp']);
    }).toJS;
    web.window.addEventListener('acp:ready', _heard);
    // The registry is never read from `document.acp`: a page's markup can shadow it. A page that
    // listens late asks every registry there is to announce itself again.
    web.window.dispatchEvent(web.CustomEvent('acp:request'));
  }

  late final JSFunction _heard;
  final _changes = StreamController<void>.broadcast();
  JSObject? _registry;
  final _raw = <String, JSObject>{};

  void _adopt(JSAny? held) {
    if (held == null || !held.isA<JSObject>()) return;
    final registry = held as JSObject;
    if (_registry != registry) {
      _registry = registry;
      registry.callMethod<JSAny?>(
        'addEventListener'.toJS,
        'agentschange'.toJS,
        ((web.Event _) => _changes.add(null)).toJS,
      );
    }
    _changes.add(null);
  }

  @override
  bool get present => _registry != null;

  @override
  List<ProviderInfo> get providers {
    final listed = _registry?['providers'];
    if (listed == null || !listed.isA<JSArray>()) return const [];
    return [
      for (final info in (listed as JSArray<JSObject>).toDart)
        ProviderInfo(
          uuid: _text(info, 'uuid') ?? '',
          name: _text(info, 'name') ?? '',
        ),
    ];
  }

  @override
  bool get webMcp {
    final document = web.document as JSObject;
    final navigator = web.window.navigator as JSObject;
    return document.has('modelContext') || navigator.has('modelContext');
  }

  @override
  Stream<void> get changes => _changes.stream;

  List<SourceAgent> _read(JSArray<JSObject> listed) {
    final agents = <SourceAgent>[];
    _raw.clear();
    for (final raw in listed.toDart) {
      final identity = raw['identity'] as JSObject?;
      final offers = raw['offers'] as JSObject?;
      final transports = offers?['transports'];
      final id = _text(raw, 'id');
      if (id == null) continue;
      _raw[id] = raw;
      agents.add(
        SourceAgent(
          id: id,
          label: _text(raw, 'label') ?? id,
          provider: _text(raw, 'provider') ?? '',
          source: _text(raw, 'source') ?? '',
          peer: identity == null ? null : _text(identity, 'peer'),
          verified: (identity?['verified'] as JSBoolean?)?.toDart ?? false,
          method: identity == null ? null : _text(identity, 'method'),
          transports: transports != null && transports.isA<JSArray>()
              ? [
                  for (final one in (transports as JSArray<JSString>).toDart)
                    one.toDart,
                ]
              : const [],
          status: _text(raw, 'status') ?? 'unknown',
        ),
      );
    }
    return agents;
  }

  @override
  Future<List<SourceAgent>> agents() async {
    final registry = _registry;
    if (registry == null) return const [];
    return _read(
      await registry
          .callMethod<JSPromise<JSArray<JSObject>>>('agents'.toJS)
          .toDart,
    );
  }

  @override
  Future<List<SourceAgent>> request({
    required String purpose,
    List<String> mcpOrigins = const [],
    List<String> peers = const [],
  }) async {
    final registry = _registry;
    if (registry == null) return const [];
    final options = acpRequestOptions(
      purpose: purpose,
      mcpOrigins: mcpOrigins,
      peers: peers,
    ).jsify();
    return _read(
      await registry
          .callMethod<JSPromise<JSArray<JSObject>>>('request'.toJS, options)
          .toDart,
    );
  }

  @override
  Future<AgentConnection> connect(SourceAgent agent) async {
    final registry = _registry;
    final raw = _raw[agent.id];
    if (registry == null || raw == null) {
      throw StateError('The provider no longer offers this agent.');
    }
    final connection = await registry
        .callMethod<JSPromise<JSObject>>('connect'.toJS, raw)
        .toDart;
    return _Connection(connection);
  }

  @override
  void dispose() {
    web.window.removeEventListener('acp:ready', _heard);
    unawaited(_changes.close());
  }
}

class _Connection implements AgentConnection {
  _Connection(this._connection) {
    final reader = (_connection['readable'] as JSObject).callMethod<JSObject>(
      'getReader'.toJS,
    );
    _writer = (_connection['writable'] as JSObject).callMethod<JSObject>(
      'getWriter'.toJS,
    );
    unawaited(_pump(reader));
  }

  final JSObject _connection;
  late final JSObject _writer;
  final _messages = StreamController<String>();

  Future<void> _pump(JSObject reader) async {
    try {
      while (true) {
        final read = await reader
            .callMethod<JSPromise<JSObject>>('read'.toJS)
            .toDart;
        if ((read['done'] as JSBoolean).toDart) break;
        _messages.add((read['value'] as JSString).toDart);
      }
    } on Object {
      // The connection ended; `closed` says how.
    }
    await _messages.close();
  }

  @override
  Stream<String> get messages => _messages.stream;

  @override
  Future<void> send(String message) async {
    await _writer
        .callMethod<JSPromise<JSAny?>>('write'.toJS, message.toJS)
        .toDart;
  }

  @override
  Future<void> close() async {
    _connection.callMethod<JSAny?>('close'.toJS);
  }

  @override
  Future<String> get closed async {
    final ended = await (_connection['closed'] as JSPromise<JSObject>).toDart;
    return _text(ended, 'reason') ?? 'failed';
  }
}
