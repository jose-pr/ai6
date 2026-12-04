import 'package:flutter/foundation.dart';

/// A tool token for one conversation, from `POST /v1/user/assistant/mcp-tokens`: what the page
/// hands an agent it speaks to itself, in place of the person's sign-in.
@immutable
class McpGrant {
  const McpGrant({
    required this.id,
    required this.token,
    required this.expiresAt,
    required this.url,
  });

  /// Names the grant for revoking it; it opens nothing.
  final String id;

  /// The bearer the agent presents to [url].
  final String token;

  /// When the gateway stops accepting it, Unix seconds.
  final double expiresAt;

  /// Moneypenny's MCP endpoint.
  final String url;

  factory McpGrant.fromJson(Map<String, dynamic> json) => McpGrant(
    id: json['id'] as String,
    token: json['token'] as String,
    expiresAt: (json['expires_at'] as num).toDouble(),
    url: json['url'] as String,
  );

  /// The `session/new` entry that gives an agent AI6's MCP: an `http` server carrying the token.
  Map<String, Object?> get serverEntry => {
    'type': 'http',
    'name': 'ai6',
    'url': url,
    'headers': [
      {'name': 'Authorization', 'value': 'Bearer $token'},
    ],
  };
}

/// What the page asks of the gateway to give an agent AI6's MCP.
abstract interface class McpTokenApi {
  /// Mints a token bound to [conversation], which must be the person's own.
  Future<McpGrant> mintMcpToken(String conversation);

  /// Withdraws the token [id] at once.
  Future<void> revokeMcpToken(String id);
}
