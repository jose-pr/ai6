import 'hand_agents.dart';

/// The web page cannot dial a peer link: the wasm binding of the Noise proof is not available
/// yet, so every dial says so.
PeerDialer peerDialer({bool ai6ctlFromPath = false}) => const NoPeerDialer();
