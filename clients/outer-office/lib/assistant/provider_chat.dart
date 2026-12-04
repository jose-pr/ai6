import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';

import 'agent_connector.dart';
import 'agent_sources.dart';

/// An agent a conversation may run on that is not a relay: one a browser provider offers, or a
/// pinned one added by hand. A conversation on it is fixed to it, and its connection lasts as long
/// as the page does.
@immutable
class ProviderChoice {
  const ProviderChoice({
    required this.id,
    required this.label,
    required this.byHand,
  });

  /// The agent's id: the provider's, or the hand-added entry's.
  final String id;
  final String label;

  /// Whether the person added it by hand, and the app dials it over a peer link.
  final bool byHand;
}

/// What a person's page asks of the sources to start, run and end a conversation on a provider's
/// agent.
class ProviderChats {
  ProviderChats(this.sources);

  final AgentSources sources;

  /// The agents a conversation may start on: those the provider already lets this page use and
  /// whose identity may be taken, and the hand-added ones whose key is pinned. It never prompts.
  Future<List<ProviderChoice>> choices() async {
    final found = <ProviderChoice>[];
    try {
      for (final agent in await sources.browser?.agents() ?? const []) {
        if (unverifiedReason(agent, sources.settings) != null) continue;
        found.add(
          ProviderChoice(id: agent.id, label: agent.label, byHand: false),
        );
      }
    } on Object {
      // The provider went away: its agents are not offered.
    }
    for (final entry in await sources.hand.list()) {
      if (!entry.pinned || sources.hand.unreachable(entry.url) != null) {
        continue;
      }
      found.add(ProviderChoice(id: entry.id, label: entry.label, byHand: true));
    }
    return found;
  }

  /// Connects the agent [id] for [conversation]: its ACP session, with AI6's MCP given as one
  /// `http` entry under a token bound to that conversation when the agent takes one.
  Future<ProviderSession> open(
    String id, {
    required String conversation,
  }) async {
    final connector = sources.connector;
    if (connector == null) {
      throw const AgentRefused('This page cannot connect an agent.');
    }
    for (final entry in await sources.hand.list()) {
      if (entry.id != id) continue;
      return connector.openWith(
        SourceAgent(
          id: entry.id,
          label: entry.label,
          provider: 'hand',
          source: 'manual',
          peer: entry.peerId,
          // The bridge proves the pinned key before any line reaches the page.
          verified: true,
        ),
        () => sources.hand.connect(entry),
        conversation: conversation,
      );
    }
    final browser = sources.browser;
    if (browser != null) {
      for (final agent in await browser.agents()) {
        if (agent.id == id) {
          return connector.open(agent, conversation: conversation);
        }
      }
    }
    throw const AgentRefused('That agent is no longer offered to this page.');
  }

  /// Withdraws the conversation's token and ends the connection.
  Future<void> end(ProviderSession session) async {
    final connector = sources.connector;
    if (connector != null) await connector.end(session);
  }

  /// Stops listening for the provider.
  void dispose() => sources.dispose();
}

/// How long a tool request waits for the person on a conversation with a provider's agent before
/// it is refused. The gateway enforces its own limit on a relay's requests; here the page does.
const providerPermissionTtl = Duration(minutes: 5);

/// The text blocks at the head of a conversation's first prompt: ACP gives a page no system
/// prompt, so who she is, how her tools behave and where the person is travel as words.
List<String> providerContext(Map<String, Object?>? route) => [
  'You are answering for Moneypenny, the assistant of AI6, on behalf of the person who is '
      'using AI6. AI6\'s tools are the MCP server named "ai6" when it is listed for this '
      'session; her skills are its MCP prompts and resources. A change made through those '
      'tools is only a proposal: the person confirms it in AI6.',
  if (route != null && route.isNotEmpty)
    'The person is looking at this page of AI6: ${jsonEncode(route)}.',
];
