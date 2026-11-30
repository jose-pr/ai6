import 'package:flutter/widgets.dart';

/// What the Quartermaster pages need of the app, so they hold no other dependency on it and can
/// move to their own package whole.
abstract class QuartermasterApi {
  /// Whether the person may list the records of [kind] (`loadouts`, `mcps`, `overlays` or
  /// `operations`).
  bool canRead(String kind);

  /// Whether the person may add, edit and remove records of [kind].
  bool canManage(String kind);

  /// The records of [kind].
  Future<List<QmRecord>> records(String kind);

  /// Opens the editor of record [key] of [kind], or a new one; true when something was saved.
  Future<bool> edit(BuildContext context, String kind, String? key);

  /// Asks, then removes record [key]; true when it was removed.
  Future<bool> remove(BuildContext context, String kind, QmRecord record);

  /// What MCP server [name] gives an Agent: the gateway asks a Station to start it and list its
  /// tools. Throws [QmRefused] with the gateway's own words when it is refused or fails.
  Future<McpTools> listTools(String name);

  /// Each Station's fetched overlays, as it reported them at check-in.
  Future<List<OverlayStore>> overlayStores();
}

/// The gateway or the roster said no.
class QmRefused implements Exception {
  const QmRefused(this.message);

  final String message;

  @override
  String toString() => message;
}

/// One roster record: its key and its definition as the gateway holds it.
@immutable
class QmRecord {
  const QmRecord({
    required this.key,
    required this.definition,
    this.revision = '0',
  });

  final String key;
  final Map<String, dynamic> definition;
  final String revision;

  /// The strings of the list the definition holds under [name]; none when it holds none.
  List<String> list(String name) => switch (definition[name]) {
    final List<dynamic> items => [for (final item in items) '$item'],
    _ => const [],
  };

  /// The text the definition holds under [name], when it is text.
  String? text(String name) => switch (definition[name]) {
    final String text when text.isNotEmpty => text,
    _ => null,
  };
}

/// One tool an MCP server lists. Its words are the server's own: untrusted text.
@immutable
class McpTool {
  const McpTool({required this.name, this.description, this.inputSchema});

  final String name;
  final String? description;
  final Object? inputSchema;

  factory McpTool.fromJson(Map<String, dynamic> json) => McpTool(
    name: '${json['name']}',
    description: json['description'] as String?,
    inputSchema: json['input_schema'],
  );
}

/// What listing an MCP server's tools found.
@immutable
class McpTools {
  const McpTools({
    required this.server,
    required this.tools,
    this.station,
    this.serverName,
    this.serverVersion,
    this.error,
  });

  final String server;
  final String? station;
  final String? serverName;
  final String? serverVersion;
  final List<McpTool> tools;

  /// Why the server could not be listed, in its own or the Station's words.
  final String? error;

  factory McpTools.fromJson(Map<String, dynamic> json) {
    final info = json['server_info'] as Map<String, dynamic>?;
    return McpTools(
      server: '${json['server']}',
      station: json['station_id'] as String?,
      serverName: info?['name'] as String?,
      serverVersion: info?['version'] as String?,
      tools: [
        for (final tool in (json['tools'] as List<dynamic>?) ?? const [])
          McpTool.fromJson(tool as Map<String, dynamic>),
      ],
      error: json['error'] as String?,
    );
  }
}

/// One overlay a Station fetched, at its tree digest.
@immutable
class FetchedOverlay {
  const FetchedOverlay({
    required this.name,
    required this.digest,
    this.commit,
    this.skills = const [],
    this.hasBin = false,
    this.hasPython = false,
  });

  final String name;
  final String digest;
  final String? commit;
  final List<String> skills;
  final bool hasBin;
  final bool hasPython;

  factory FetchedOverlay.fromJson(Map<String, dynamic> json) => FetchedOverlay(
    name: '${json['name']}',
    digest: '${json['digest']}',
    commit: json['commit'] as String?,
    skills: [
      for (final skill in (json['skills'] as List<dynamic>?) ?? const [])
        '$skill',
    ],
    hasBin: json['has_bin'] as bool? ?? false,
    hasPython: json['has_python'] as bool? ?? false,
  );
}

/// The overlays one Station reported.
@immutable
class OverlayStore {
  const OverlayStore({required this.station, required this.overlays});

  final String station;
  final List<FetchedOverlay> overlays;

  factory OverlayStore.fromJson(Map<String, dynamic> json) => OverlayStore(
    station: '${json['station']}',
    overlays: [
      for (final overlay in (json['overlays'] as List<dynamic>?) ?? const [])
        FetchedOverlay.fromJson(overlay as Map<String, dynamic>),
    ],
  );
}

/// What the preview shows.
extension McpToolsDemo on McpTools {
  /// A server's tools, as the preview lists them.
  static McpTools of(String server) => McpTools(
    server: server,
    station: 'station-a',
    serverName: server,
    serverVersion: '1.0',
    tools: const [
      McpTool(
        name: 'read_file',
        description: 'Reads one file of the workspace.',
        inputSchema: {
          'type': 'object',
          'properties': {
            'path': {'type': 'string'},
          },
        },
      ),
    ],
  );
}

/// The overlays the preview's Stations fetched.
const demoOverlayStores = [
  OverlayStore(
    station: 'station-a',
    overlays: [
      FetchedOverlay(
        name: 'engineering',
        digest: 'sha256:0123abcd',
        commit: 'a1b2c3d',
        skills: ['plans', 'records'],
        hasBin: true,
      ),
    ],
  ),
];
