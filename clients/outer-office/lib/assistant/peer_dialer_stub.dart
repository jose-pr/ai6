import 'hand_agents.dart';

/// A build with neither `dart:io` nor the browser's interop has no peer link: every dial says so.
PeerDialer peerDialer({bool ai6ctlFromPath = false, String? person}) =>
    const NoPeerDialer();
