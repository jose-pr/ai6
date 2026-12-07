import 'dart:async';
import 'dart:typed_data';

import 'package:cabuya/cabuya.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/assistant/agent_connector.dart';
import 'package:outer_office/assistant/peer_link.dart';

Uint8List _bytes(List<int> values) => Uint8List.fromList(values);

/// A session that seals nothing: a record is its message. [delay] says how long a seal takes,
/// so a test can make a later record finish sooner than an earlier one.
class _Session implements SealedSession {
  _Session({this.delay});

  final Duration Function(int call)? delay;
  final events = <String>[];
  int _calls = 0;
  bool destroyed = false;

  @override
  Future<Uint8List> seal(Uint8List message) async {
    if (destroyed) throw StateError('sealed after destroy');
    final wait = delay?.call(_calls++);
    if (wait != null) await Future<void>.delayed(wait);
    events.add('sealed');
    return message;
  }

  @override
  Future<Uint8List?> open(Uint8List record) async => record;

  @override
  void destroy() {
    destroyed = true;
    events.add('destroyed');
  }
}

/// The two ends of an in-memory link. The near end is what the code under test gets; the far end
/// is a cabuya [Mux] that stands in for the agent's bridge.
class _Wire {
  _Wire({this.farFrames = 2});

  final toNear = StreamController<Uint8List>();
  final toFar = StreamController<Uint8List>();
  final sentByNear = <Uint8List>[];
  bool nearClosed = false;

  /// What the far end skips before its mux starts: the near end's hello and reply.
  final int farFrames;

  late final near = _NearCarrier(this);

  Mux far() => Mux(
    incoming: toFar.stream.skip(farFrames),
    send: (bytes) async => toNear.add(bytes),
    side: Side.answered,
  );
}

class _NearCarrier implements Carrier {
  _NearCarrier(this._wire);

  final _Wire _wire;

  @override
  Stream<Uint8List> get bytes => _wire.toNear.stream;

  @override
  Future<void> send(Uint8List bytes) async {
    if (_wire.nearClosed) return;
    _wire.sentByNear.add(bytes);
    _wire.toFar.add(bytes);
  }

  @override
  Future<void> close() async {
    if (_wire.nearClosed) return;
    _wire.nearClosed = true;
    unawaited(_wire.toNear.close());
    unawaited(_wire.toFar.close());
  }
}

class _Proof implements NoiseProof {
  _Proof(this.session);

  final SealedSession session;
  final String peerId = 'sha256:agent';
  Uint8List? answered;

  @override
  Future<Uint8List> hello() async => _bytes([1]);

  @override
  Future<NoiseAnswer> answer(Uint8List raw) async {
    answered = raw;
    return NoiseAnswer(reply: _bytes([2]), peerId: peerId, session: session);
  }
}

/// An agent that echoes every message of the first stream it is given.
Future<String> _echo(Mux far) async {
  final stream = (await far.accept())!;
  unawaited(() async {
    for (
      var m = await stream.receive();
      m != null;
      m = await stream.receive()
    ) {
      await stream.send(m);
    }
  }());
  return stream.protocol;
}

Future<void> _handshakeFrame(_Wire wire) async => wire.toNear.add(_bytes([9]));

void main() {
  const timeout = Duration(seconds: 5);

  group('connectLink', () {
    test(
      'carries an ACP line to the agent and the echo back, over acp/1',
      () async {
        final wire = _Wire();
        final session = _Session();
        final proof = _Proof(session);
        await _handshakeFrame(wire);
        final protocol = _echo(wire.far());

        final link = await connectLink(wire.near, proof, timeout: timeout);

        expect(link.peerId, 'sha256:agent');
        expect(link.paired, isFalse);
        expect(proof.answered, [9]);
        expect(wire.sentByNear.take(2), [
          [1],
          [2],
        ]);
        await link.connection.send(
          '{"jsonrpc":"2.0","id":1,"method":"initialize"}',
        );
        expect(
          await link.connection.messages.first,
          '{"jsonrpc":"2.0","id":1,"method":"initialize"}',
        );
        expect(await protocol, 'acp/1');
        await link.connection.close();
      },
    );

    test('refuses a stream the far side opens', () async {
      final wire = _Wire();
      await _handshakeFrame(wire);
      final far = wire.far();
      final link = await connectLink(
        wire.near,
        _Proof(_Session()),
        timeout: timeout,
      );

      final stream = await far.open('acp/1');

      await expectLater(
        stream.receive(),
        throwsA(
          isA<StreamEnded>().having((e) => e.reason, 'reason', 'refused'),
        ),
      );
      await link.connection.close();
    });

    test('keeps several sends in the order they were made', () async {
      final wire = _Wire();
      // The first seal after the stream opens is the slowest: unserialized, the last would be
      // sent first.
      final session = _Session(
        delay: (call) =>
            Duration(milliseconds: call == 0 ? 0 : (4 - call) * 25),
      );
      await _handshakeFrame(wire);
      unawaited(_echo(wire.far()));
      final link = await connectLink(
        wire.near,
        _Proof(session),
        timeout: timeout,
      );
      final echoed = <String>[];
      final done = Completer<void>();
      link.connection.messages.listen((m) {
        echoed.add(m);
        if (echoed.length == 3 && !done.isCompleted) done.complete();
      });

      final sends = [
        link.connection.send('a'),
        link.connection.send('b'),
        link.connection.send('c'),
      ];
      await Future.wait(sends);
      await done.future.timeout(timeout);

      expect(echoed, ['a', 'b', 'c']);
      await link.connection.close();
    });

    test('says agent when the far side ends the stream in order', () async {
      final wire = _Wire();
      await _handshakeFrame(wire);
      final far = wire.far();
      final link = await connectLink(
        wire.near,
        _Proof(_Session()),
        timeout: timeout,
      );
      final stream = (await far.accept())!;

      stream.close();

      expect(await link.connection.closed, 'agent');
      expect(await link.connection.messages.toList(), isEmpty);
    });

    test('says failed when the far side breaks the stream', () async {
      final wire = _Wire();
      await _handshakeFrame(wire);
      final far = wire.far();
      final link = await connectLink(
        wire.near,
        _Proof(_Session()),
        timeout: timeout,
      );
      final stream = (await far.accept())!;

      stream.close(CloseReason.broken);

      expect(await link.connection.closed, 'failed');
    });

    test('close() says page, closes the carrier and destroys the session after '
        'the last send', () async {
      final wire = _Wire();
      final session = _Session(
        delay: (call) =>
            call == 0 ? Duration.zero : const Duration(milliseconds: 60),
      );
      await _handshakeFrame(wire);
      unawaited(_echo(wire.far()));
      final link = await connectLink(
        wire.near,
        _Proof(session),
        timeout: timeout,
      );
      session.events.clear();

      final sent = link.connection.send('last');
      await Future<void>.delayed(const Duration(milliseconds: 10));
      await link.connection.close();
      await sent.catchError((Object _) {});

      expect(await link.connection.closed, 'page');
      expect(wire.nearClosed, isTrue);
      expect(session.destroyed, isTrue);
      expect(session.events.last, 'destroyed');
      expect(
        session.events.indexOf('sealed'),
        lessThan(session.events.indexOf('destroyed')),
      );
      await link.connection.close();
    });

    test('a silent far side times out and the carrier closes', () async {
      final wire = _Wire();

      await expectLater(
        connectLink(
          wire.near,
          _Proof(_Session()),
          timeout: const Duration(milliseconds: 50),
        ),
        throwsA(
          isA<AgentRefused>().having(
            (e) => e.reason,
            'reason',
            contains('in time'),
          ),
        ),
      );
      expect(wire.nearClosed, isTrue);
    });

    test('a carrier that ends during the proof is a refusal', () async {
      final wire = _Wire();
      unawaited(wire.toNear.close());

      await expectLater(
        connectLink(wire.near, _Proof(_Session()), timeout: timeout),
        throwsA(
          isA<AgentRefused>().having(
            (e) => e.reason,
            'reason',
            contains('ended the link'),
          ),
        ),
      );
      expect(wire.nearClosed, isTrue);
    });
  });

  group('pairLink', () {
    const pin = '482913';

    test(
      'returns the key the join proved, paired, on an ended connection',
      () async {
        final wire = _Wire(farFrames: 2);
        await _handshakeFrame(wire);
        wire.toNear.add(_bytes([8]));
        final join = _Join((pin, transport) async {
          await transport.send(_bytes([7]));
          expect(await transport.recv(), [8]);
          return 'sha256:learned';
        });

        final link = await pairLink(
          wire.near,
          _PairingProof(join),
          pin,
          timeout: timeout,
        );

        expect(link.peerId, 'sha256:learned');
        expect(link.paired, isTrue);
        expect(join.pins, [pin]);
        expect(wire.sentByNear.last, [7]);
        expect(wire.nearClosed, isTrue);
        expect(await link.connection.closed, 'page');
        expect(await link.connection.messages.toList(), isEmpty);
      },
    );

    test('a wrong-code refusal is words, without the PIN', () async {
      final wire = _Wire();
      await _handshakeFrame(wire);

      try {
        await pairLink(
          wire.near,
          _PairingProof(
            _Join((pin, _) async => throw const PairingRefused('wrong-code')),
          ),
          pin,
          timeout: timeout,
        );
        fail('should refuse');
      } on AgentRefused catch (refused) {
        expect(refused.reason, contains('PIN was wrong'));
        expect(refused.reason, isNot(contains(pin)));
      }
      expect(wire.nearClosed, isTrue);
    });

    test('an unexpected failure names nothing the person typed', () async {
      final wire = _Wire();
      await _handshakeFrame(wire);

      try {
        await pairLink(
          wire.near,
          _PairingProof(
            _Join((pin, _) async => throw StateError('rejected $pin')),
          ),
          pin,
          timeout: timeout,
        );
        fail('should refuse');
      } on AgentRefused catch (refused) {
        expect(refused.reason, isNot(contains(pin)));
      }
    });

    test(
      'every refusal has its own sentence, and none holds a stranger\'s text',
      () {
        final words = {
          for (final r in [
            'wrong-code',
            'expired',
            'exhausted',
            'throttled',
            'denied',
            'disabled',
          ])
            pairingRefusalWords(r),
        };
        expect(words, hasLength(6));
        expect(pairingRefusalWords('<b>x</b>'), isNot(contains('<b>')));
      },
    );

    test('a silent far side times out and the carrier closes', () async {
      final wire = _Wire();

      await expectLater(
        pairLink(
          wire.near,
          _PairingProof(_Join((pin, _) async => 'unused')),
          pin,
          timeout: const Duration(milliseconds: 50),
        ),
        throwsA(
          isA<AgentRefused>().having(
            (e) => e.reason,
            'reason',
            contains('in time'),
          ),
        ),
      );
      expect(wire.nearClosed, isTrue);
    });

    test('the timeout also bounds a join that waits for the agent', () async {
      final wire = _Wire();
      await _handshakeFrame(wire);
      final join = _Join((pin, transport) async {
        final answer = await transport.recv();
        if (answer == null) throw StateError('link ended');
        return 'sha256:late';
      });

      await expectLater(
        pairLink(
          wire.near,
          _PairingProof(join),
          pin,
          timeout: const Duration(milliseconds: 50),
        ),
        throwsA(isA<AgentRefused>()),
      );
      expect(wire.nearClosed, isTrue);
    });
  });
}

class _Join implements PairingJoin {
  _Join(this._run);

  final Future<String> Function(String pin, PairingTransport transport) _run;
  final pins = <String>[];

  @override
  Future<String> join(String pin, PairingTransport transport) {
    pins.add(pin);
    return _run(pin, transport);
  }
}

class _PairingProof implements NoisePairingProof {
  _PairingProof(this.joiner);

  final PairingJoin joiner;

  @override
  Future<Uint8List> hello() async => _bytes([1]);

  @override
  Future<NoisePairingAnswer> answer(Uint8List raw) async => NoisePairingAnswer(
    reply: _bytes([2]),
    peerId: 'sha256:agent',
    join: joiner,
  );
}
