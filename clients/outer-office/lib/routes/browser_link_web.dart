import 'dart:async';
import 'dart:convert';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:cabuya/cabuya.dart';
import 'package:coqui_transport_web/coqui_transport_web.dart';
import 'package:http/http.dart' as http;

import 'browser_link.dart';
import 'socket_uri.dart';

@JS('ooLoadBrowserNoise')
external JSPromise<_NoiseModule> _loadNoise();

@JS()
extension type _NoiseModule(JSObject _) implements JSObject {
  external JSPromise<JSBoolean> supported();
  external JSPromise<_Identity> generateIdentity();
  external JSPromise<_Identity> loadOrCreateIdentity(JSString name);
  external JSPromise<_Proof> createInitiator(_Identity identity, JSString peer);
}

@JS()
extension type _Identity(JSObject _) implements JSObject {
  external JSString get peerId;
}

@JS()
extension type _Proof(JSObject _) implements JSObject {
  external JSPromise<JSUint8Array> hello();
  external JSPromise<_Answer> answer(JSUint8Array received);
}

@JS()
extension type _Answer(JSObject _) implements JSObject {
  external JSUint8Array get reply;
  external _Sealed get session;
}

@JS()
extension type _Sealed(JSObject _) implements JSObject {
  external JSPromise<JSUint8Array> seal(JSUint8Array message);
  external JSPromise<JSUint8Array?> open(JSUint8Array record);
  external void destroy();
}

Future<_Identity>? _identity;

Future<_Identity> _loadIdentity(_NoiseModule noise) async {
  try {
    return await noise.loadOrCreateIdentity('ai6-browser-link'.toJS).toDart;
  } on Object {
    return noise.generateIdentity().toDart;
  }
}

Future<BrowserLink?> dial(
  Uri origin,
  http.Client client,
  String? token,
  Duration timeout,
) async {
  if (!const bool.fromEnvironment('OO_BROWSER_NOISE', defaultValue: true) ||
      origin.origin != Uri.base.origin ||
      !globalContext.has('ooLoadBrowserNoise')) {
    return null;
  }
  if (token == null) throw StateError('Sign in before opening a live view.');
  final noise = await _loadNoise().toDart;
  if (!(await noise.supported().toDart).toDart) return null;
  final identity = await (_identity ??= _loadIdentity(noise));
  final paired = await client
      .post(
        origin.resolve('/v1/auth/link-keys'),
        headers: {
          'authorization': 'Bearer $token',
          'content-type': 'application/json',
        },
        body: jsonEncode({'peer': identity.peerId.toDart}),
      )
      .timeout(timeout);
  if (paired.statusCode == 404 || paired.statusCode == 503) return null;
  // Any other answer (a full key list's 429, a 401 for a cookie sign-in, a 5xx) throws, and
  // BrowserLinks turns every failure of the link into the plain route.
  if (paired.statusCode != 200) {
    throw StateError('The gateway refused to pair the browser link.');
  }
  final body = jsonDecode(paired.body) as Map<String, Object?>;
  const path = '/v1/socket/browser/link';
  final carrier = await connectWebChannel(
    WebEndpoints(
      webSocket: socketUri(origin, path),
      webTransport: body['webtransport'] == true ? origin.resolve(path) : null,
      impliedPort: true,
    ),
    timeout: timeout,
  ) as ByteWebChannel;
  final inbox = StreamIterator(carrier.bytes);
  _Sealed? sealed;
  try {
    final proof = await noise
        .createInitiator(identity, (body['peer'] as String).toJS)
        .toDart;
    await carrier.sendBytes((await proof.hello().toDart).toDart);
    final answer = await proof
        .answer((await _take(inbox).timeout(timeout)).toJS)
        .toDart;
    sealed = answer.session;
    await carrier.sendBytes(answer.reply.toDart);
    final selector = Uint8List.fromList(utf8.encode(body['sign_in'] as String));
    await carrier.sendBytes((await sealed.seal(selector.toJS).toDart).toDart);
    final ready = await sealed
        .open((await _take(inbox).timeout(timeout)).toJS)
        .toDart;
    if (ready == null || utf8.decode(ready.toDart) != 'ok') {
      throw StateError('The gateway refused the proven browser key.');
    }
    return _Connection(carrier, inbox, sealed, body['max_message'] as int);
  } on Object {
    sealed?.destroy();
    await inbox.cancel();
    await carrier.close();
    rethrow;
  }
}

Future<Uint8List> _take(StreamIterator<Uint8List> inbox) async {
  if (!await inbox.moveNext()) {
    throw StateError('The gateway closed the browser link during proof.');
  }
  return inbox.current;
}

class _Connection implements BrowserLink {
  _Connection(this._carrier, this._inbox, this._sealed, int maxMessage) {
    _mux = Mux(
      incoming: _read(),
      send: _send,
      side: Side.dialed,
      limits: MuxLimits(maxMessage: maxMessage),
    );
    unawaited(_rejectIncoming());
  }

  final ByteWebChannel _carrier;
  final StreamIterator<Uint8List> _inbox;
  final _Sealed _sealed;
  late final Mux _mux;
  Future<void> _sending = Future.value();
  bool _closed = false;

  @override
  bool get connected => !_closed && _mux.ended == null;

  Stream<Uint8List> _read() async* {
    while (await _inbox.moveNext()) {
      final message = await _sealed.open(_inbox.current.toJS).toDart;
      if (message == null) break;
      yield message.toDart;
    }
  }

  /// Noise nonces and records share one send order even when several streams are active.
  Future<void> _send(Uint8List frame) {
    final turn = _sending.then((_) async {
      await _carrier.sendBytes((await _sealed.seal(frame.toJS).toDart).toDart);
    });
    _sending = turn.catchError((Object _) {
      unawaited(close());
    });
    return turn;
  }

  Future<void> _rejectIncoming() async {
    while (true) {
      final stream = await _mux.accept();
      if (stream == null) break;
      stream.close(CloseReason.refused);
    }
    await close();
  }

  @override
  Future<BrowserStream> open(String protocol, Uint8List metadata) async =>
      _Stream(await _mux.open(protocol, metadata));

  @override
  Future<void> close() async {
    if (_closed) return;
    _closed = true;
    try {
      await _inbox.cancel();
      await _mux.close();
      await _carrier.close();
    } finally {
      await _sending;
      _sealed.destroy();
    }
  }
}

class _Stream implements BrowserStream {
  _Stream(this._stream);
  final MuxStream _stream;
  Future<void> _sending = Future.value();

  @override
  Stream<Uint8List> get incoming async* {
    while (true) {
      final message = await _stream.receive();
      if (message == null) break;
      yield message;
    }
  }

  @override
  void send(Uint8List bytes) {
    _sending = _sending.then((_) => _stream.send(bytes)).catchError((Object _) {
      _stream.close(CloseReason.broken);
    });
  }

  @override
  Future<void> close() async => _stream.close();
}
