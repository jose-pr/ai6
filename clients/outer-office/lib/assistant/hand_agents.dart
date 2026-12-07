import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../settings/oo_config.dart' show AgentSettings;
import 'agent_connector.dart' show AgentRefused;
import 'agent_sources.dart';

/// An agent a person added by hand: where it is, and the key it must prove.
///
/// An entry connects only after its key is pinned, either named by the person or learned by
/// pairing with a PIN. Finding an address, by hand or on a network, is not trusting it.
@immutable
class HandAgent {
  const HandAgent({
    required this.id,
    required this.label,
    required this.url,
    this.peerId,
  });

  final String id;
  final String label;

  /// The `ws:` or `wss:` address of the agent's link.
  final Uri url;

  /// The key the agent must prove; null until it is pinned or paired.
  final String? peerId;

  bool get pinned => peerId != null;

  HandAgent pinnedTo(String peerId) =>
      HandAgent(id: id, label: label, url: url, peerId: peerId);

  Map<String, Object?> toJson() => {
    'id': id,
    'label': label,
    'url': url.toString(),
    'peer_id': peerId,
  };

  static HandAgent? fromJson(Object? json) {
    if (json is! Map) return null;
    final url = Uri.tryParse(json['url'] as String? ?? '');
    final id = json['id'] as String?;
    final label = json['label'] as String?;
    if (url == null || id == null || label == null) return null;
    return HandAgent(
      id: id,
      label: label,
      url: url,
      peerId: json['peer_id'] as String?,
    );
  }
}

/// One link to an agent, after its key was proved in-band.
class PeerConnection {
  const PeerConnection({
    required this.peerId,
    required this.connection,
    this.paired = false,
  });

  /// The key the agent proved.
  final String peerId;

  /// The ACP lines over the link.
  final AgentConnection connection;

  /// Whether a PIN produced the key just now.
  final bool paired;
}

/// Dials a coqui-agentic-peer link and proves the key in-band. The desktop app runs
/// `ai6ctl`; the web page speaks the link itself over the Noise module it ships; a build with
/// neither says so.
abstract interface class PeerDialer {
  /// Dials [url]. With [expectedPeer] the link must prove that key and no other; with [pin] the
  /// two ends pair and the key learned is returned in [PeerConnection.peerId].
  Future<PeerConnection> dial(Uri url, {String? expectedPeer, String? pin});
}

/// The key a browser proves to the agents it dials: one per signed-in person, kept in this
/// browser. A dialer that has one implements this beside [PeerDialer].
abstract interface class BrowserKey {
  /// The key's ID, which an agent may be told to admit by hand.
  Future<String> peerId();

  /// Deletes the key. The pinned entries stay, and each agent must pair again.
  Future<void> forget();
}

/// The dialer of a build that has no peer link: every dial says so.
class NoPeerDialer implements PeerDialer {
  const NoPeerDialer();

  @override
  Future<PeerConnection> dial(
    Uri url, {
    String? expectedPeer,
    String? pin,
  }) => Future.error(
    const AgentRefused(
      'This build cannot open a peer link to an agent yet. Use an agent your '
      'browser provides, or a relay from Connect an agent.',
    ),
  );
}

/// Where hand-added entries are kept: their addresses and pinned keys, never a PIN.
abstract interface class HandAgentStore {
  Future<List<HandAgent>> load();
  Future<void> save(List<HandAgent> agents);
}

class MemoryHandAgentStore implements HandAgentStore {
  List<HandAgent> _agents = const [];

  @override
  Future<List<HandAgent>> load() async => _agents;

  @override
  Future<void> save(List<HandAgent> agents) async => _agents = agents;
}

/// [HandAgentStore] in the preferences, one list per signed-in person: a second person on the
/// same profile sees none of the first one's agents.
class PreferencesHandAgentStore implements HandAgentStore {
  const PreferencesHandAgentStore(this.person);

  /// The signed-in person's ID.
  final String person;

  static const _legacyKey = 'oo.hand_agents';

  /// Where [person]'s agents are kept.
  static String keyOf(String person) => 'oo.hand_agents.$person';

  /// Drops what [person] kept, and the list older builds kept for everyone.
  static Future<void> clear(String person) async {
    try {
      final preferences = await SharedPreferences.getInstance();
      await preferences.remove(keyOf(person));
      await preferences.remove(_legacyKey);
    } on Object {
      // Nothing was kept.
    }
  }

  @override
  Future<List<HandAgent>> load() async {
    try {
      final held = (await SharedPreferences.getInstance()).getString(
        keyOf(person),
      );
      if (held == null) return const [];
      return [
        for (final one in jsonDecode(held) as List<dynamic>)
          ?HandAgent.fromJson(one),
      ];
    } on Object {
      return const [];
    }
  }

  @override
  Future<void> save(List<HandAgent> agents) async {
    try {
      await (await SharedPreferences.getInstance()).setString(
        keyOf(person),
        jsonEncode([for (final agent in agents) agent.toJson()]),
      );
    } on Object {
      // Not kept: the person adds it again.
    }
  }
}

/// The agents added by hand: add, pair, connect, remove.
class HandAgents {
  HandAgents({
    required this.dialer,
    required this.settings,
    required this.web,
    HandAgentStore? store,
    this.key,
  }) : store = store ?? MemoryHandAgentStore();

  final PeerDialer dialer;
  final AgentSettings settings;

  /// Whether this is the web page, whose `connect-src` is its own origin.
  final bool web;
  final HandAgentStore store;

  /// This browser's key, on the web with a signed-in person; null elsewhere.
  final BrowserKey? key;

  /// Why the page cannot dial [url] at all, or null. A web page dials only the origins the
  /// deployment lists in `[oo.agents] origins`; the desktop app dials what the person gives it.
  String? unreachable(Uri url) {
    if (url.scheme != 'ws' && url.scheme != 'wss') {
      return 'An agent\'s link address starts with wss:// (or ws://).';
    }
    if (url.host.isEmpty) return 'The address names no host.';
    if (web && !settings.allowsOrigin(url)) {
      return settings.origins.isEmpty
          ? 'This page may not dial agents: your deployment lists no origin for '
                'it (oo.agents.origins). Use an agent your browser provides, or '
                'the desktop app.'
          : 'This page may not dial ${originOf(url)}: your deployment does not '
                'list it (oo.agents.origins).';
    }
    return null;
  }

  Future<List<HandAgent>> list() => store.load();

  /// Adds an entry. [peerId] pins it at once; without one the entry waits for [pair], and cannot
  /// connect until then: an address alone is not trusted.
  Future<HandAgent> add({
    required String label,
    required String url,
    String? peerId,
  }) async {
    final address = Uri.tryParse(url.trim());
    if (address == null) throw const AgentRefused('That is not an address.');
    if (unreachable(address) case final reason?) throw AgentRefused(reason);
    final key = peerId?.trim();
    final held = await store.load();
    final entry = HandAgent(
      id: 'hand-${held.length + 1}-${address.host}',
      label: label.trim().isEmpty ? address.host : label.trim(),
      url: address,
      peerId: key == null || key.isEmpty ? null : key,
    );
    await store.save([...held, entry]);
    return entry;
  }

  /// Pairs [entry] with its PIN and pins the key the agent proves. The PIN is not kept.
  Future<HandAgent> pair(HandAgent entry, String pin) async {
    if (pin.trim().isEmpty) {
      throw const AgentRefused('Give the PIN to pair with.');
    }
    if (unreachable(entry.url) case final reason?) throw AgentRefused(reason);
    final link = await dialer.dial(entry.url, pin: pin.trim());
    await link.connection.close();
    final pinned = entry.pinnedTo(link.peerId);
    await store.save([
      for (final one in await store.load())
        if (one.id == entry.id) pinned else one,
    ]);
    return pinned;
  }

  /// Connects [entry]: only when its key is pinned, to that key and no other.
  Future<AgentConnection> connect(HandAgent entry) async {
    final key = entry.peerId;
    if (key == null) {
      throw const AgentRefused(
        'This agent\'s key is not pinned yet. Pair it with its PIN, or give '
        'its peer ID, before connecting.',
      );
    }
    if (unreachable(entry.url) case final reason?) throw AgentRefused(reason);
    final link = await dialer.dial(entry.url, expectedPeer: key);
    if (link.peerId != key) {
      await link.connection.close();
      throw const AgentRefused(
        'The agent proved a different key from the one pinned, so it was '
        'refused.',
      );
    }
    return link.connection;
  }

  Future<void> remove(HandAgent entry) async => store.save([
    for (final one in await store.load())
      if (one.id != entry.id) one,
  ]);
}
