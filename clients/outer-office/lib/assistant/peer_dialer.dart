import 'hand_agents.dart' show PeerDialer;
import 'peer_dialer_stub.dart'
    if (dart.library.io) 'peer_dialer_io.dart'
    if (dart.library.js_interop) 'peer_dialer_web.dart'
    as platform;

/// The dialer of this platform: on the desktop a child `ai6ctl agent dial` or `agent pair`; on the
/// web the page itself, over the pinned Noise module, with one key per signed-in [person].
PeerDialer platformPeerDialer({bool ai6ctlFromPath = false, String? person}) =>
    platform.peerDialer(ai6ctlFromPath: ai6ctlFromPath, person: person);
