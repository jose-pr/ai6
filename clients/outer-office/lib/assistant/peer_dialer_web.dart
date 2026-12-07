import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:coqui_transport_web/coqui_transport_web.dart';
import 'package:web/web.dart' as web;

import '../peer/noise_module_web.dart';
import 'agent_connector.dart' show AgentRefused;
import 'hand_agents.dart';
import 'peer_link.dart';

/// The dialer of the web page: the Noise proof runs in the page, in the `@boriken/coqui-peer-noise`
/// module the build ships beside it, and ACP travels over the proven link (`peer_link.dart`).
///
/// The key is one per signed-in [person], kept non-extractable in this browser's IndexedDB; the
/// demo, which has no person, proves a key that lasts until the page is closed. There is never a
/// fallback to a key in memory when the store fails, and never another proof method.
class WebPeerDialer implements PeerDialer, BrowserKey {
  WebPeerDialer({
    this.person,
    this.connectTimeout = const Duration(seconds: 30),
    this.pairTimeout = const Duration(minutes: 2),
  });

  /// The signed-in person's ID, or null in the demo.
  final String? person;

  /// How long the link has to open and prove the key.
  final Duration connectTimeout;

  /// How long pairing may take.
  final Duration pairTimeout;

  Future<NoiseModule>? _module;
  Future<NoiseIdentity>? _identity;

  /// The name of the IndexedDB database that holds [person]'s key.
  static String databaseOf(String person) => 'oo-agent-link.$person';

  Future<NoiseModule> _noise() async {
    try {
      return await (_module ??= _load());
    } on Object {
      _module = null;
      rethrow;
    }
  }

  Future<NoiseModule> _load() async {
    if (!globalContext.has('ooLoadBrowserNoise')) {
      throw const AgentRefused(
        'This page was built without the module that proves its key to an '
        'agent. Use an agent your browser provides, or the desktop app.',
      );
    }
    final NoiseModule noise;
    try {
      noise = await loadNoiseModule().toDart;
    } on Object {
      throw const AgentRefused(
        'The module that proves this page\'s key to an agent did not load.',
      );
    }
    if (!(await noise.supported().toDart).toDart) {
      throw const AgentRefused(
        'This browser cannot prove a key to an agent (it needs X25519 in a '
        'secure page). Use an agent your browser provides, or the desktop app.',
      );
    }
    return noise;
  }

  Future<NoiseIdentity> _key(NoiseModule noise) => _identity ??= _make(noise);

  Future<NoiseIdentity> _make(NoiseModule noise) async {
    try {
      final name = person;
      return await (name == null
              ? noise.generateIdentity()
              : noise.loadOrCreateIdentity(databaseOf(name).toJS))
          .toDart;
    } on Object {
      _identity = null;
      throw const AgentRefused(
        'This browser would not keep or open this page\'s key for agents '
        '(its storage is blocked or full), so no agent was dialed.',
      );
    }
  }

  @override
  Future<String> peerId() async => (await _key(await _noise())).peerId.toDart;

  @override
  Future<void> forget() async {
    final name = person;
    _identity = null;
    if (name == null) return;
    final done = Completer<void>();
    final request = web.window.indexedDB.deleteDatabase(databaseOf(name));
    request.onsuccess = ((web.Event _) {
      if (!done.isCompleted) done.complete();
    }).toJS;
    request.onerror = ((web.Event _) {
      if (!done.isCompleted) {
        done.completeError(
          const AgentRefused('This browser would not delete the key.'),
        );
      }
    }).toJS;
    await done.future.timeout(
      const Duration(seconds: 10),
      onTimeout: () => throw const AgentRefused(
        'The key is held open by another tab of this page. Close it, then try again.',
      ),
    );
  }

  @override
  Future<PeerConnection> dial(
    Uri url, {
    String? expectedPeer,
    String? pin,
  }) async {
    if (pin == null && expectedPeer == null) {
      throw const AgentRefused(
        'This agent\'s key is not pinned yet. Pair it with its PIN, or give '
        'its peer ID, before connecting.',
      );
    }
    final noise = await _noise();
    final identity = await _key(noise);
    final Carrier carrier;
    try {
      carrier = _WebCarrier(
        await connectWebChannel(
          WebEndpoints(webSocket: url, allowPlainWebSocket: url.scheme == 'ws'),
          timeout: connectTimeout,
        ) as ByteWebChannel,
      );
    } on Object {
      throw const AgentRefused(
        'The agent was not reached at that address. Its address may be wrong, '
        'its certificate may not be one this browser accepts, or the page\'s '
        'content security policy may not list it.',
      );
    }
    try {
      if (pin != null) {
        final proof = await noise.createPairingInitiator(identity).toDart;
        return await pairLink(
          carrier,
          _PairingProof(proof),
          pin,
          timeout: pairTimeout,
        );
      }
      final proof = await noise
          .createInitiator(identity, expectedPeer!.toJS)
          .toDart;
      return await connectLink(carrier, _Proof(proof), timeout: connectTimeout);
    } on AgentRefused {
      await carrier.close();
      rethrow;
    } on Object {
      await carrier.close();
      throw const AgentRefused(
        'The agent link could not be set up. Is the pinned peer ID well formed?',
      );
    }
  }
}

/// The dialer of this page: [WebPeerDialer] for [person].
PeerDialer peerDialer({bool ai6ctlFromPath = false, String? person}) =>
    WebPeerDialer(person: person);

class _WebCarrier implements Carrier {
  _WebCarrier(this._channel);

  final ByteWebChannel _channel;

  @override
  Stream<Uint8List> get bytes => _channel.bytes;

  @override
  Future<void> send(Uint8List bytes) => _channel.sendBytes(bytes);

  @override
  Future<void> close() => _channel.close();
}

class _Session implements SealedSession {
  _Session(this._session);

  final NoiseSession _session;

  @override
  Future<Uint8List> seal(Uint8List message) async =>
      (await _session.seal(message.toJS).toDart).toDart;

  @override
  Future<Uint8List?> open(Uint8List record) async =>
      (await _session.open(record.toJS).toDart)?.toDart;

  @override
  void destroy() => _session.destroy();
}

class _Proof implements NoiseProof {
  _Proof(this._proof);

  final NoiseInitiator _proof;

  @override
  Future<Uint8List> hello() async => (await _proof.hello().toDart).toDart;

  @override
  Future<NoiseAnswer> answer(Uint8List raw) async {
    final answered = await _proof.answer(raw.toJS).toDart;
    return NoiseAnswer(
      reply: answered.reply.toDart,
      peerId: answered.peerId.toDart,
      session: _Session(answered.session),
    );
  }
}

class _PairingProof implements NoisePairingProof {
  _PairingProof(this._proof);

  final NoisePairingInitiator _proof;

  @override
  Future<Uint8List> hello() async => (await _proof.hello().toDart).toDart;

  @override
  Future<NoisePairingAnswer> answer(Uint8List raw) async {
    final answered = await _proof.answer(raw.toJS).toDart;
    return NoisePairingAnswer(
      reply: answered.reply.toDart,
      peerId: answered.peerId.toDart,
      join: _Join(answered.pairing),
    );
  }
}

class _Join implements PairingJoin {
  _Join(this._pairing);

  final NoisePairing _pairing;

  @override
  Future<String> join(String pin, PairingTransport transport) async {
    final js = JSObject()
      ..setProperty(
        'send'.toJS,
        ((
          JSUint8Array bytes,
        ) => transport.send(bytes.toDart).then<JSAny?>((_) => null).toJS).toJS,
      )
      ..setProperty(
        'recv'.toJS,
        (() => transport.recv().then<JSAny?>((bytes) => bytes?.toJS).toJS).toJS,
      );
    try {
      return (await _pairing.join(pin.toJS, js).toDart).peerId.toDart;
    } on Object catch (error) {
      throw _refusalOf(error) ?? error;
    }
  }
}

/// The protocol's own refusal in a rejected promise's error, when it carries one.
PairingRefused? _refusalOf(Object error) {
  final thrown = error.jsify();
  if (!thrown.isA<JSObject>()) return null;
  final refusal = (thrown as JSObject).getProperty<JSAny?>('refusal'.toJS);
  return refusal.isA<JSString>()
      ? PairingRefused((refusal as JSString).toDart)
      : null;
}
