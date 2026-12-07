import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../settings/oo_config.dart' show AgentSettings;
import 'acp_agent_session.dart';
import 'agent_sources.dart';
import 'hand_agents.dart';
import 'mcp_tokens.dart';
import 'peer_dialer.dart';

/// Why a page will not connect an agent, in words for the person.
class AgentRefused implements Exception {
  const AgentRefused(this.reason);

  final String reason;

  @override
  String toString() => reason;
}

/// The reason an agent whose identity the provider did not verify is refused, or null when it may
/// connect: `[oo.agents] unverified` allows it, and the page reports that as a weakening.
String? unverifiedReason(SourceAgent agent, AgentSettings settings) =>
    agent.verified || settings.unverified
    ? null
    : 'This agent cannot prove who it is, and your deployment does not allow '
          'that (oo.agents.unverified).';

/// What a connected agent was offered of AI6's MCP.
sealed class McpOffer {
  const McpOffer();
}

/// An `http` entry carrying a conversation token went in `session/new`.
final class McpOffered extends McpOffer {
  const McpOffered(this.grant);

  final McpGrant grant;
}

/// Nothing was offered, for [reason].
final class McpWithheld extends McpOffer {
  const McpWithheld(this.reason);

  final String reason;
}

/// What a check of an agent found, with no conversation.
@immutable
class AgentCheck {
  const AgentCheck(this.init);

  final AgentInit init;

  /// Whether AI6's MCP can be offered to this agent.
  bool get takesTools => init.mcpHttp;

  /// Why not, when it cannot.
  String? get reason => init.mcpHttp
      ? null
      : 'This agent does not accept an HTTP MCP server, so AI6\'s tools cannot '
            'be offered to it. It can still answer without them.';

  /// What the page says of it.
  String get summary => takesTools
      ? 'Connected. This agent takes AI6\'s tools (an HTTP MCP server).'
      : 'Connected. $reason';
}

/// An agent connected for one conversation.
class ProviderSession {
  ProviderSession({
    required this.agent,
    required this.acp,
    required this.init,
    required this.session,
    required this.mcp,
    required this.resumed,
  });

  final SourceAgent agent;
  final AcpAgentSession acp;
  final AgentInit init;
  final OpenedSession session;
  final McpOffer mcp;

  /// Whether the session is the one remembered from before, resumed.
  final bool resumed;
}

/// Where a page keeps what it needs to resume with an agent: its id, the conversation, and the
/// session ACP gave.
abstract interface class AgentMemory {
  /// The session remembered for [agentId] in [conversation], or null.
  Future<String?> sessionOf(String agentId, String conversation);

  Future<void> remember(String agentId, String conversation, String sessionId);

  Future<void> forget(String agentId, String conversation);
}

/// [AgentMemory] in the browser's or the desktop's preferences, one table per signed-in person: a
/// second person on the same profile resumes none of the first one's sessions.
class PreferencesAgentMemory implements AgentMemory {
  const PreferencesAgentMemory(this.person);

  /// The signed-in person's ID.
  final String person;

  static const _legacyKey = 'oo.agent_sessions';

  /// Where [person]'s sessions are kept.
  static String keyOf(String person) => 'oo.agent_sessions.$person';

  /// Drops what [person] kept, and the table older builds kept for everyone.
  static Future<void> clear(String person) async {
    try {
      final preferences = await SharedPreferences.getInstance();
      await preferences.remove(keyOf(person));
      await preferences.remove(_legacyKey);
    } on Object {
      // Nothing was kept.
    }
  }

  static String _entry(String agentId, String conversation) =>
      jsonEncode([conversation, agentId]);

  Future<Map<String, String>> _read() async {
    try {
      final held = (await SharedPreferences.getInstance()).getString(
        keyOf(person),
      );
      if (held == null) return {};
      return (jsonDecode(held) as Map).cast<String, String>();
    } on Object {
      return {};
    }
  }

  Future<void> _write(Map<String, String> sessions) async {
    try {
      await (await SharedPreferences.getInstance()).setString(
        keyOf(person),
        jsonEncode(sessions),
      );
    } on Object {
      // Not kept: the next connection opens a new session.
    }
  }

  @override
  Future<String?> sessionOf(String agentId, String conversation) async =>
      (await _read())[_entry(agentId, conversation)];

  @override
  Future<void> remember(
    String agentId,
    String conversation,
    String sessionId,
  ) async =>
      _write({...await _read(), _entry(agentId, conversation): sessionId});

  @override
  Future<void> forget(String agentId, String conversation) async =>
      _write({...await _read()}..remove(_entry(agentId, conversation)));
}

/// [AgentMemory] in memory, for a page with nowhere to keep it.
class MemoryAgentMemory implements AgentMemory {
  final _sessions = <String, String>{};

  static String _entry(String agentId, String conversation) =>
      '$conversation/$agentId';

  @override
  Future<String?> sessionOf(String agentId, String conversation) async =>
      _sessions[_entry(agentId, conversation)];

  @override
  Future<void> remember(
    String agentId,
    String conversation,
    String sessionId,
  ) async => _sessions[_entry(agentId, conversation)] = sessionId;

  @override
  Future<void> forget(String agentId, String conversation) async =>
      _sessions.remove(_entry(agentId, conversation));
}

/// Forgets what this profile kept of [person]'s agents when they sign out: the sessions to
/// resume and the agents added by hand.
Future<void> forgetAgentsOf(String person) => Future.wait([
  PreferencesAgentMemory.clear(person),
  PreferencesHandAgentStore.clear(person),
]);

/// Connects the agents a browser provider offers, speaking ACP to them itself.
class AgentConnector {
  AgentConnector({
    this.browser,
    required this.tokens,
    required this.settings,
    AgentMemory? memory,
  }) : memory = memory ?? MemoryAgentMemory();

  /// The provider registry of this page; null where there is none (the desktop app), where only
  /// [openWith] connects.
  final BrowserAgents? browser;
  final McpTokenApi tokens;
  final AgentSettings settings;
  final AgentMemory memory;

  /// Connects, asks `initialize` and closes: what the agent accepts, with no conversation and no
  /// token.
  Future<AgentCheck> check(SourceAgent agent) async {
    if (unverifiedReason(agent, settings) case final reason?) {
      throw AgentRefused(reason);
    }
    return inspect(await _browserConnect(agent));
  }

  /// Asks `initialize` of an open [connection], then closes it.
  static Future<AgentCheck> inspect(AgentConnection connection) async {
    final acp = AcpAgentSession(connection);
    try {
      return AgentCheck(await acp.initialize());
    } finally {
      await acp.close();
    }
  }

  Future<AgentConnection> _browserConnect(SourceAgent agent) async {
    final registry = browser;
    if (registry == null) {
      throw const AgentRefused('This page has no browser provider to ask.');
    }
    return registry.connect(agent);
  }

  /// Connects [agent] through the browser's provider for [conversation]; see [openWith].
  Future<ProviderSession> open(
    SourceAgent agent, {
    required String conversation,
  }) =>
      openWith(agent, () => _browserConnect(agent), conversation: conversation);

  /// Connects [agent], by [connect], for [conversation]: `initialize`, then `session/new` (or `session/resume`
  /// of the remembered session) with AI6's MCP as one `http` entry carrying a token bound to
  /// [conversation], only when the agent says it takes HTTP servers; otherwise the agent still
  /// answers, with the reason in [ProviderSession.mcp].
  Future<ProviderSession> openWith(
    SourceAgent agent,
    Future<AgentConnection> Function() connect, {
    required String conversation,
  }) async {
    if (unverifiedReason(agent, settings) case final reason?) {
      throw AgentRefused(reason);
    }
    final acp = AcpAgentSession(await connect());
    McpGrant? minted;
    try {
      final init = await acp.initialize();
      final McpOffer offer;
      if (init.mcpHttp) {
        minted = await tokens.mintMcpToken(conversation);
        offer = McpOffered(minted);
      } else {
        offer = const McpWithheld(
          'The agent does not accept an HTTP MCP server, so AI6\'s tools are '
          'not offered to it.',
        );
      }
      final servers = [if (minted != null) minted.serverEntry];
      final remembered = await memory.sessionOf(agent.id, conversation);
      OpenedSession? opened;
      var resumed = false;
      if (remembered != null) {
        try {
          opened = await acp.resume(remembered, init, mcpServers: servers);
          resumed = true;
        } on AcpFailure {
          // The agent no longer has it: a new session, as the contract says.
          await memory.forget(agent.id, conversation);
        }
      }
      opened ??= await acp.newSession(mcpServers: servers);
      await memory.remember(agent.id, conversation, opened.sessionId);
      return ProviderSession(
        agent: agent,
        acp: acp,
        init: init,
        session: opened,
        mcp: offer,
        resumed: resumed,
      );
    } on Object {
      if (minted != null) {
        unawaited(tokens.revokeMcpToken(minted.id).catchError((Object _) {}));
      }
      await acp.close();
      rethrow;
    }
  }

  /// Withdraws the token a session was given and ends the connection.
  Future<void> end(ProviderSession session) async {
    if (session.mcp case McpOffered(:final grant)) {
      try {
        await tokens.revokeMcpToken(grant.id);
      } on Object {
        // It lapses on its own, soon.
      }
    }
    await session.acp.close();
  }
}

/// Everything the **Your agents** page needs to find and try agents other than relays.
class AgentSources {
  AgentSources({
    required this.browser,
    required this.connector,
    required this.hand,
    required this.settings,
    required this.web,
  });

  /// The agents a browser provider offers; null where the page has no such registry.
  final BrowserAgents? browser;

  /// Connects the agents of a provider and the pinned ones added by hand into a conversation.
  final AgentConnector? connector;

  /// The agents added by hand.
  final HandAgents hand;
  final AgentSettings settings;

  /// Whether this is the web page.
  final bool web;

  /// The page's sources on this platform: a provider registry on the web, a way to add agents by
  /// hand everywhere. What is remembered is kept per signed-in [person]; with none it is kept in
  /// memory only.
  factory AgentSources.platform({
    required McpTokenApi tokens,
    required AgentSettings settings,
    String? person,
    PeerDialer? dialer,
  }) {
    final browser = browserAgents();
    final peers =
        dialer ??
        platformPeerDialer(
          ai6ctlFromPath: settings.ai6ctlFromPath,
          person: person,
        );
    return AgentSources(
      browser: browser,
      connector: AgentConnector(
        browser: browser,
        tokens: tokens,
        settings: settings,
        memory: person == null ? null : PreferencesAgentMemory(person),
      ),
      hand: HandAgents(
        dialer: peers,
        settings: settings,
        web: kIsWeb,
        store: person == null ? null : PreferencesHandAgentStore(person),
        key: kIsWeb && person != null && peers is BrowserKey
            ? peers as BrowserKey
            : null,
      ),
      settings: settings,
      web: kIsWeb,
    );
  }

  void dispose() => browser?.dispose();
}
