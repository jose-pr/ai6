import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/routes/browser_link.dart';

void main() {
  test(
    'live views share the proven link and reopen with the last cursor',
    () async {
      final first = _Link();
      final replacement = _Link();
      var dialed = 0;
      final links = BrowserLinks(
        () async => dialed++ == 0 ? first : replacement,
      );
      final opened = await Future.wait([
        links.open(dipTelProtocol, '{"run_id":"run","after":1,"write":false}'),
        links.open(moneypennyProtocol, ''),
      ]);
      expect(dialed, 1);
      expect(opened, everyElement(isNotNull));
      expect(first.requests, [
        [dipTelProtocol, '{"run_id":"run","after":1,"write":false}'],
        [moneypennyProtocol, ''],
      ]);

      first.connected = false;
      expect(
        await links.open(
          dipTelProtocol,
          '{"run_id":"run","after":2,"write":false}',
        ),
        isNotNull,
      );
      expect(dialed, 2);
      expect(replacement.requests.single, [
        dipTelProtocol,
        '{"run_id":"run","after":2,"write":false}',
      ]);
      links.reset();
      await Future<void>.delayed(Duration.zero);
      expect(replacement.connected, isFalse);
    },
  );

  test('an unsupported browser opens the plain channel', () async {
    final links = BrowserLinks(() async => null);
    final plain = _Plain();
    final chat = openLiveText(links, moneypennyProtocol, '', () => plain);
    chat.send('hello');
    expect(await chat.incoming.first, 'plain');
    expect(plain.sent, ['hello']);
    expect(await links.open(dipTelProtocol, 'attach'), isNull);
    await chat.close();
  });

  test('a proven browser sends chat over the link', () async {
    final link = _Link();
    final chat = openLiveText(
      BrowserLinks(() async => link),
      moneypennyProtocol,
      '',
      () => throw StateError('unexpected plain route'),
    );
    chat.send('hello');
    expect(await chat.incoming.first, 'link');
    expect(link.stream.sent, ['hello']);
    await chat.close();
  });

  test('a failed upgrade or proof opens the plain channel', () async {
    var openedPlain = false;
    final chat = openLiveText(
      BrowserLinks(() async => throw StateError('peer key refused')),
      moneypennyProtocol,
      '',
      () {
        openedPlain = true;
        return _Plain();
      },
    );
    expect(await chat.incoming.first, 'plain');
    expect(openedPlain, isTrue);
    await chat.close();
  });

  test('a failed link is not dialed again until its pause is over', () async {
    var clock = DateTime(2026, 12, 2);
    var dialed = 0;
    final recovered = _Link();
    final links = BrowserLinks(
      () async {
        if (dialed++ == 0) throw StateError('the gateway answered 429');
        return recovered;
      },
      retryAfter: const Duration(seconds: 30),
      now: () => clock,
    );
    expect(await links.open(dipTelProtocol, 'a'), isNull);
    expect(await links.open(dipTelProtocol, 'b'), isNull);
    expect(dialed, 1, reason: 'a refusing gateway is not asked on every open');
    clock = clock.add(const Duration(seconds: 31));
    expect(await links.open(dipTelProtocol, 'c'), isNotNull);
    expect(dialed, 2);
    expect(recovered.requests.single, [dipTelProtocol, 'c']);
  });
}

class _Link implements BrowserLink {
  final requests = <List<String>>[];
  final stream = _Stream();

  @override
  bool connected = true;

  @override
  Future<BrowserStream> open(String protocol, Uint8List metadata) async {
    requests.add([protocol, utf8.decode(metadata)]);
    return stream;
  }

  @override
  Future<void> close() async => connected = false;
}

class _Stream implements BrowserStream {
  final sent = <String>[];

  @override
  Stream<Uint8List> get incoming =>
      Stream.value(Uint8List.fromList('link'.codeUnits));

  @override
  void send(Uint8List bytes) => sent.add(utf8.decode(bytes));

  @override
  Future<void> close() async {}
}

class _Plain implements LiveTextChannel {
  final sent = <String>[];

  @override
  Stream<String> get incoming => Stream.value('plain');

  @override
  void send(String frame) => sent.add(frame);

  @override
  Future<void> close() async {}
}
