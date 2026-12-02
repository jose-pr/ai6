import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:http/http.dart' as http;

import 'browser_link_stub.dart'
    if (dart.library.js_interop) 'browser_link_web.dart'
    as platform;

const dipTelProtocol = 'diptel/1';
const moneypennyProtocol = 'moneypenny/1';

abstract interface class BrowserStream {
  Stream<Uint8List> get incoming;
  void send(Uint8List bytes);
  Future<void> close();
}

abstract interface class BrowserLink {
  bool get connected;
  Future<BrowserStream> open(String protocol, Uint8List metadata);
  Future<void> close();
}

/// A board shares one link across views. Each reconnect opens the application's stream again
/// with the latest cursor or conversation, which the view owns.
///
/// A link that cannot be opened (the gateway refuses to pair, to upgrade or to accept the proof,
/// is busy, or answers too slowly) is no reason to leave a view without data: `open` answers
/// null, which every caller takes as "use the plain route", and the link is not tried again
/// for [retryAfter], so a gateway holding its limits is not asked on every reconnect.
class BrowserLinks {
  BrowserLinks(
    this._dial, {
    this.retryAfter = const Duration(seconds: 30),
    DateTime Function()? now,
  }) : _now = now ?? DateTime.now;

  factory BrowserLinks.forBoard(
    Uri origin,
    http.Client client,
    String? Function() token,
    Duration Function() connectTimeout,
  ) => BrowserLinks(
    () => platform.dial(origin, client, token(), connectTimeout()),
  );

  final Future<BrowserLink?> Function() _dial;
  final Duration retryAfter;
  final DateTime Function() _now;
  Future<BrowserLink?>? _pending;
  DateTime? _failedUntil;

  Future<BrowserStream?> open(String protocol, String metadata) async {
    final failedUntil = _failedUntil;
    if (failedUntil != null) {
      if (_now().isBefore(failedUntil)) return null;
      _failedUntil = null;
    }
    final pending = _pending ??= _dial();
    BrowserLink? link;
    try {
      link = await pending;
    } on Object {
      if (identical(_pending, pending)) {
        _pending = null;
        _failedUntil = _now().add(retryAfter);
        return null;
      }
      rethrow;
    }
    if (!identical(_pending, pending)) {
      throw StateError('The sign-in changed while the link was opening.');
    }
    if (link == null) return null;
    if (!link.connected) {
      _pending = null;
      unawaited(link.close());
      return open(protocol, metadata);
    }
    return link.open(protocol, Uint8List.fromList(utf8.encode(metadata)));
  }

  void reset() {
    final prior = _pending;
    _pending = null;
    _failedUntil = null;
    if (prior != null) {
      unawaited(
        prior
            .then<void>((link) async => await link?.close())
            .catchError((Object _) {}),
      );
    }
  }
}

/// The text protocols share the same adapter, keeping their own hello and reconnect behavior.
abstract interface class LiveTextChannel {
  Stream<String> get incoming;
  void send(String frame);
  Future<void> close();
}

LiveTextChannel openLiveText(
  BrowserLinks links,
  String protocol,
  String metadata,
  LiveTextChannel Function() plain,
) => _DeferredText(
  links
      .open(protocol, metadata)
      .then((stream) => stream == null ? plain() : _LinkText(stream)),
);

class _LinkText implements LiveTextChannel {
  _LinkText(this._stream);
  final BrowserStream _stream;

  @override
  Stream<String> get incoming => _stream.incoming.map(utf8.decode);

  @override
  void send(String frame) =>
      _stream.send(Uint8List.fromList(utf8.encode(frame)));

  @override
  Future<void> close() => _stream.close();
}

class _DeferredText implements LiveTextChannel {
  _DeferredText(this._opening) {
    // A dial can fail before the view subscribes. The incoming stream reports that error.
    unawaited(_opening.then<void>((_) {}, onError: (Object _) {}));
  }
  final Future<LiveTextChannel> _opening;
  bool _closed = false;

  @override
  Stream<String> get incoming async* {
    final channel = await _opening;
    if (!_closed) yield* channel.incoming;
  }

  @override
  void send(String frame) {
    unawaited(
      _opening
          .then<void>((channel) {
            if (!_closed) channel.send(frame);
          })
          .catchError((Object _) {}),
    );
  }

  @override
  Future<void> close() async {
    _closed = true;
    try {
      await (await _opening).close();
    } on Object {
      // The pending connection already reported its error to the reader.
    }
  }
}
