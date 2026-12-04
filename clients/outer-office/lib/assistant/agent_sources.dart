import 'dart:async';

import 'package:flutter/foundation.dart';

import 'agent_sources_stub.dart'
    if (dart.library.js_interop) 'agent_sources_web.dart'
    as platform;

/// A provider of agents in the page, as `document.acp.providers` names it. Nothing here names a
/// product: every provider is treated alike.
@immutable
class ProviderInfo {
  const ProviderInfo({required this.uuid, required this.name});

  final String uuid;
  final String name;
}

/// An agent a browser provider offers, as `document.acp.agents()` describes it.
@immutable
class SourceAgent {
  const SourceAgent({
    required this.id,
    required this.label,
    required this.provider,
    required this.source,
    this.peer,
    this.verified = false,
    this.method,
    this.transports = const [],
    this.status = 'unknown',
  });

  /// Opaque, stable, and different for each origin: what a page keeps to find the agent again.
  final String id;

  /// What the person calls it, or what it advertised.
  final String label;

  /// The `uuid` of the provider that offers it.
  final String provider;

  /// `dns-sd`, `manual`, `paired` or `local`.
  final String source;

  /// The key the agent proved, when it has one.
  final String? peer;

  /// Whether the provider verified the agent's identity.
  final bool verified;

  /// How it proved it; null when [verified] is false.
  final String? method;

  /// Transports the provider can try.
  final List<String> transports;

  /// `available`, `unreachable` or `unknown`: a hint, never a promise.
  final String status;
}

/// One connection to an agent: a JSON-RPC message in each string, in order.
abstract interface class AgentConnection {
  /// What the agent sends. It ends, without an error, when the connection ends.
  Stream<String> get messages;

  /// Sends one complete message.
  Future<void> send(String message);

  /// Ends the connection; ending it again does nothing.
  Future<void> close();

  /// Why the connection ended: `page`, `agent`, `navigation`, `revoked` or `failed`.
  Future<String> get closed;
}

/// The agents a browser provider offers to this page, through `document.acp`.
abstract interface class BrowserAgents {
  /// Whether a provider has announced itself.
  bool get present;

  /// The providers announced so far, in the order they registered.
  List<ProviderInfo> get providers;

  /// Whether the browser offers WebMCP (`document.modelContext`). AI6's tools are not registered
  /// there: a registration would offer them to any agent the browser runs, outside the token the
  /// `http` entry gives a connected agent.
  bool get webMcp;

  /// Fires when a provider arrives or an agent is granted or revoked.
  Stream<void> get changes;

  /// What the person already granted this page. It never prompts.
  Future<List<SourceAgent>> agents();

  /// Opens the provider's own window for the person to choose agents. Needs a click.
  Future<List<SourceAgent>> request({
    required String purpose,
    List<String> mcpOrigins = const [],
    List<String> peers = const [],
  });

  /// Connects to [agent]. It never prompts.
  Future<AgentConnection> connect(SourceAgent agent);

  /// Stops listening.
  void dispose();
}

/// The provider registry of this page, or null where there is none to ask: the desktop app, and
/// anywhere the page cannot run script.
BrowserAgents? browserAgents() => platform.browserAgents();

/// The options of `document.acp.request()`, as the contract states them: the page's words, the
/// ACP versions it speaks, the other origins it will name in `mcpServers`, no permission answers,
/// and the agents it already knows. A request needs a click.
Map<String, Object?> acpRequestOptions({
  required String purpose,
  List<String> mcpOrigins = const [],
  List<String> peers = const [],
}) => {
  'purpose': purpose,
  'acpVersions': [1],
  'mcpOrigins': mcpOrigins,
  'permissions': false,
  'peers': peers,
};

/// `scheme://authority` of [url], for any scheme: `Uri.origin` takes only http and https.
String originOf(Uri url) => '${url.scheme}://${url.authority}';
