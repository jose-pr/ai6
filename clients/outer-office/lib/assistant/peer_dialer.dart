import 'hand_agents.dart' show PeerDialer;
import 'peer_dialer_stub.dart'
    if (dart.library.io) 'peer_dialer_io.dart'
    as platform;

/// The dialer of this platform: on the desktop a child `ai6ctl agent dial` or `agent pair`; on the
/// web none, since the Noise proof is not available to the page yet.
PeerDialer platformPeerDialer({bool ai6ctlFromPath = false}) =>
    platform.peerDialer(ai6ctlFromPath: ai6ctlFromPath);
