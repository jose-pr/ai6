import 'dart:js_interop';

// The binding of the pinned `@boriken/coqui-peer-noise` module, which the page loads through
// `window.ooLoadBrowserNoise` (`web/flutter_bootstrap.js`). Types only: nothing here decides.

/// Loads the module; the loader is on the page only when `tool/build_browser_link.dart` staged it.
@JS('ooLoadBrowserNoise')
external JSPromise<NoiseModule> loadNoiseModule();

@JS()
extension type NoiseModule(JSObject _) implements JSObject {
  external JSPromise<JSBoolean> supported();
  external JSPromise<NoiseIdentity> generateIdentity();
  external JSPromise<NoiseIdentity> loadOrCreateIdentity(JSString name);
  external JSPromise<NoiseInitiator> createInitiator(
    NoiseIdentity identity,
    JSString peer,
  );
  external JSPromise<NoisePairingInitiator> createPairingInitiator(
    NoiseIdentity identity,
  );
}

@JS()
extension type NoiseIdentity(JSObject _) implements JSObject {
  external JSString get peerId;
}

@JS()
extension type NoiseInitiator(JSObject _) implements JSObject {
  external JSPromise<JSUint8Array> hello();
  external JSPromise<NoiseAnswered> answer(JSUint8Array received);
}

@JS()
extension type NoiseAnswered(JSObject _) implements JSObject {
  external JSUint8Array get reply;
  external JSString get peerId;
  external NoiseSession get session;
}

@JS()
extension type NoiseSession(JSObject _) implements JSObject {
  external JSPromise<JSUint8Array> seal(JSUint8Array message);
  external JSPromise<JSUint8Array?> open(JSUint8Array record);
  external void destroy();
}

@JS()
extension type NoisePairingInitiator(JSObject _) implements JSObject {
  external JSPromise<JSUint8Array> hello();
  external JSPromise<NoisePairingAnswered> answer(JSUint8Array received);
}

@JS()
extension type NoisePairingAnswered(JSObject _) implements JSObject {
  external JSUint8Array get reply;
  external JSString get peerId;
  external NoisePairing get pairing;
}

@JS()
extension type NoisePairing(JSObject _) implements JSObject {
  /// Joins with the PIN a person typed. A failure may carry a `refusal` property.
  external JSPromise<NoiseJoined> join(JSString pin, JSObject transport);
}

@JS()
extension type NoiseJoined(JSObject _) implements JSObject {
  external JSString get peerId;
}
