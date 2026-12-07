import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:cabuya/cabuya.dart';

import 'agent_connector.dart' show AgentRefused;
import 'agent_sources.dart';
import 'hand_agents.dart' show PeerConnection;

// The peer link of a page that holds a sealed Noise session: the steps that need no browser.
// Nothing here imports `dart:js_interop`; the binding to the module is `peer_dialer_web.dart`.

/// The stream protocol that carries ACP messages unchanged.
const peerLinkProtocol = 'acp/1';

/// A keyed session: every record is sealed and opened in the order of the calls.
abstract interface class SealedSession {
  Future<Uint8List> seal(Uint8List message);

  /// The message in [record], or null for the peer's close.
  Future<Uint8List?> open(Uint8List record);

  /// Drops the session's keys; every later call fails.
  void destroy();
}

/// What a proven link hands over: the record to send, the key the agent proved, the session.
class NoiseAnswer {
  const NoiseAnswer({
    required this.reply,
    required this.peerId,
    required this.session,
  });

  final Uint8List reply;
  final String peerId;
  final SealedSession session;
}

/// The initiator's side of the proof. [hello] first, then [answer] to the one frame that comes back.
abstract interface class NoiseProof {
  Future<Uint8List> hello();
  Future<NoiseAnswer> answer(Uint8List raw);
}

/// Bytes both ways of a link that is not yet a session, and null from [recv] when it ended.
abstract interface class PairingTransport {
  Future<void> send(Uint8List bytes);
  Future<Uint8List?> recv();
}

/// A pairing that has proved the agent's key and waits for the PIN.
abstract interface class PairingJoin {
  /// Joins with [pin] and returns the key the agent proved. A refusal throws [PairingRefused].
  Future<String> join(String pin, PairingTransport transport);
}

class NoisePairingAnswer {
  const NoisePairingAnswer({
    required this.reply,
    required this.peerId,
    required this.join,
  });

  final Uint8List reply;
  final String peerId;
  final PairingJoin join;
}

/// The initiator's side of a proof that only pairs.
abstract interface class NoisePairingProof {
  Future<Uint8List> hello();
  Future<NoisePairingAnswer> answer(Uint8List raw);
}

/// The binary frames of one link: one message each way per frame.
abstract interface class Carrier {
  /// The frames that arrive; ends when the link ends. Listened to once.
  Stream<Uint8List> get bytes;
  Future<void> send(Uint8List bytes);
  Future<void> close();
}

/// The protocol's own "no" while pairing: `wrong-code`, `expired`, `exhausted`, `throttled`,
/// `denied` or `disabled`.
class PairingRefused implements Exception {
  const PairingRefused(this.refusal);

  final String refusal;

  @override
  String toString() => 'PairingRefused($refusal)';
}

/// The sentence for a pairing refusal. It names none of what the person typed, and shows the
/// agent's word only when this page knows it.
String pairingRefusalWords(String refusal) => switch (refusal) {
  'wrong-code' => 'The PIN was wrong, and a wrong PIN is used up. Ask the agent for a new one.',
  'expired' => 'The PIN expired. Ask the agent for a new one.',
  'exhausted' => 'The PIN is used up. Ask the agent for a new one.',
  'throttled' =>
    'The agent is refusing pairing attempts for now. Wait a little, then try '
        'again with a new PIN.',
  'denied' => 'The agent did not accept this browser\'s key.',
  'disabled' => 'The agent does not offer pairing with a PIN.',
  _ => 'The agent refused the pairing.',
};

const _timedOutWords =
    'The agent did not answer in time, so the link was closed.';

/// Opens the link over [carrier]: proves the key with [proof], then opens one `acp/1` stream.
/// The link is as long as the returned connection; [timeout] bounds the proof.
Future<PeerConnection> connectLink(
  Carrier carrier,
  NoiseProof proof, {
  required Duration timeout,
}) async {
  var abandoned = false;
  Future<PeerConnection> run() async {
    final inbox = StreamIterator(carrier.bytes);
    SealedSession? session;
    try {
      await carrier.send(await proof.hello());
      final answer = await proof.answer(await _take(inbox));
      session = answer.session;
      await carrier.send(answer.reply);
      final link = _Link(carrier, inbox, session);
      final stream = await link.open();
      final connection = _AcpConnection(link, stream);
      if (abandoned) {
        await connection.close();
        throw const AgentRefused(_timedOutWords);
      }
      return PeerConnection(peerId: answer.peerId, connection: connection);
    } on Object {
      session?.destroy();
      await inbox.cancel();
      await carrier.close();
      rethrow;
    }
  }

  try {
    return await run().timeout(
      timeout,
      onTimeout: () {
        abandoned = true;
        unawaited(carrier.close());
        throw const AgentRefused(_timedOutWords);
      },
    );
  } on AgentRefused {
    rethrow;
  } on Object catch (error) {
    throw AgentRefused('The agent link did not open: ${_what(error)}.');
  }
}

/// Pairs over [carrier]: the proof, then [pin] to the agent. The PIN goes to [PairingJoin] only,
/// and is in no error text. The result holds the key the agent proved and an ended connection:
/// a pairing link serves no agent, so the caller dials again with the key pinned.
Future<PeerConnection> pairLink(
  Carrier carrier,
  NoisePairingProof proof,
  String pin, {
  required Duration timeout,
}) async {
  Future<String> run() async {
    final inbox = StreamIterator(carrier.bytes);
    try {
      await carrier.send(await proof.hello());
      final answer = await proof.answer(await _take(inbox));
      await carrier.send(answer.reply);
      return await answer.join.join(pin, _CarrierTransport(carrier, inbox));
    } finally {
      await inbox.cancel();
    }
  }

  try {
    final joined = await run().timeout(
      timeout,
      onTimeout: () => throw const AgentRefused(_timedOutWords),
    );
    return PeerConnection(
      peerId: joined,
      connection: const _EndedConnection(),
      paired: true,
    );
  } on AgentRefused {
    rethrow;
  } on PairingRefused catch (refused) {
    throw AgentRefused(pairingRefusalWords(refused.refusal));
  } on Object {
    // No error text: it could hold what was typed.
    throw const AgentRefused('Pairing did not finish.');
  } finally {
    await carrier.close();
  }
}

String _what(Object error) => error is StateError
    ? error.message
    : error is AgentRefused
    ? error.reason
    : error.runtimeType.toString();

Future<Uint8List> _take(StreamIterator<Uint8List> inbox) async {
  if (!await inbox.moveNext()) {
    throw const AgentRefused(
      'The agent ended the link while proving its key. It may not know this '
      'browser\'s key, or it is not the agent that was pinned.',
    );
  }
  return inbox.current;
}

class _CarrierTransport implements PairingTransport {
  _CarrierTransport(this._carrier, this._inbox);

  final Carrier _carrier;
  final StreamIterator<Uint8List> _inbox;

  @override
  Future<void> send(Uint8List bytes) => _carrier.send(bytes);

  @override
  Future<Uint8List?> recv() async =>
      await _inbox.moveNext() ? _inbox.current : null;
}

/// A [Mux] over a sealed session on a carrier.
class _Link {
  _Link(this._carrier, this._inbox, this._session) {
    _mux = Mux(incoming: _read(), send: _send, side: Side.dialed);
    unawaited(_refuseIncoming());
  }

  final Carrier _carrier;
  final StreamIterator<Uint8List> _inbox;
  final SealedSession _session;
  late final Mux _mux;
  Future<void> _sending = Future.value();
  bool _closed = false;

  /// Called when sending fails, so the connection ends as `failed`.
  void Function()? onSendFailed;

  Stream<Uint8List> _read() async* {
    while (await _inbox.moveNext()) {
      final message = await _session.open(_inbox.current);
      if (message == null) break;
      yield message;
    }
  }

  /// Noise nonces and records share one send order, whatever streams and credit frames are active.
  Future<void> _send(Uint8List frame) {
    final turn = _sending.then((_) async {
      await _carrier.send(await _session.seal(frame));
    });
    _sending = turn.catchError((Object _) {
      onSendFailed?.call();
    });
    return turn;
  }

  /// A proof admits a peer to the link and grants it no stream.
  Future<void> _refuseIncoming() async {
    while (true) {
      final stream = await _mux.accept();
      if (stream == null) break;
      stream.close(CloseReason.refused);
    }
  }

  Future<MuxStream> open() => _mux.open(peerLinkProtocol, Uint8List(0));

  Future<void> close() async {
    if (_closed) return;
    _closed = true;
    try {
      await _inbox.cancel();
      await _mux.close();
      await _carrier.close();
    } finally {
      await _sending;
      _session.destroy();
    }
  }
}

/// ACP messages over the `acp/1` stream of a link, one UTF-8 message each.
class _AcpConnection implements AgentConnection {
  _AcpConnection(this._link, this._stream) {
    _link.onSendFailed = () => _end('failed');
    unawaited(_pump());
  }

  final _Link _link;
  final MuxStream _stream;
  final _out = StreamController<String>();
  final _closed = Completer<String>();

  Future<void> _pump() async {
    try {
      while (true) {
        final message = await _stream.receive();
        if (message == null) return _end('agent');
        if (_out.isClosed) return;
        _out.add(utf8.decode(message));
      }
    } on Object {
      // An ended stream the far side did not end in order, a record that failed to open, or
      // bytes that are not UTF-8.
      _end('failed');
    }
  }

  void _end(String reason) {
    if (!_closed.isCompleted) _closed.complete(reason);
    unawaited(_teardown());
  }

  Future<void> _teardown() async {
    if (!_out.isClosed) unawaited(_out.close());
    _stream.close();
    await _link.close();
  }

  @override
  Stream<String> get messages => _out.stream;

  @override
  Future<void> send(String message) =>
      _stream.send(Uint8List.fromList(utf8.encode(message)));

  @override
  Future<void> close() async {
    if (!_closed.isCompleted) _closed.complete('page');
    await _teardown();
  }

  @override
  Future<String> get closed => _closed.future;
}

/// The connection a pairing leaves: it has already ended.
class _EndedConnection implements AgentConnection {
  const _EndedConnection();

  @override
  Stream<String> get messages => const Stream.empty();

  @override
  Future<void> send(String message) async {}

  @override
  Future<void> close() async {}

  @override
  Future<String> get closed async => 'page';
}
